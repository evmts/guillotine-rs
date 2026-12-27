use guillotine_rs::guillotine_mini::types::{
    address_from_bytes, address_to_bytes, bytes_from_slice, bytes_to_slice, i64_to_u64_gas,
    u256_from_be_bytes, u256_to_be_bytes,
};
use guillotine_rs::GuillotineMiniEvm;
use proptest::prelude::*;
use revm::{
    context::{
        result::{ExecutionResult, HaltReason},
        TxEnv,
    },
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, Bytes, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, ExecuteEvm, MainBuilder, MainContext,
};

fn run_binary_opcode(opcode: u8, top: [u8; 32], second: [u8; 32]) -> Vec<u8> {
    // Stack is LIFO: push `second` first, then `top`, so `top` is pop[0] and `second` is pop[1].
    let mut code = Vec::with_capacity(74);
    code.push(0x7f);
    code.extend_from_slice(&second);
    code.push(0x7f);
    code.extend_from_slice(&top);
    code.extend_from_slice(&[opcode, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3]);

    run_word_program(SpecId::CANCUN, code)
}

fn run_word_program(spec: SpecId, code: Vec<u8>) -> Vec<u8> {
    let address = address!("1000000000000000000000000000000000000000");
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        address,
        AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from(code))),
    );
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = spec)
        .modify_block_chained(|b| b.basefee = 0)
        .with_db(db.clone());
    let tx = TxEnv::builder()
        .kind(TxKind::Call(address))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let reference = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = spec)
        .modify_block_chained(|b| b.basefee = 0)
        .with_db(db)
        .build_mainnet()
        .transact(tx.clone())
        .unwrap()
        .result;
    let result = GuillotineMiniEvm::try_new(ctx)
        .unwrap()
        .transact(tx)
        .unwrap()
        .result;
    assert!(result.is_success(), "{result:?}");
    assert!(reference.is_success());
    assert_eq!(result.output(), reference.output());
    result.output().unwrap().to_vec()
}

// The accounting API includes the 21,000-gas transaction charge on both sides.
fn stack_result(code: Vec<u8>) -> ExecutionResult {
    let contract = address!("1000000000000000000000000000000000000000");
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        contract,
        AccountInfo::default().with_code(Bytecode::new_legacy(code.into())),
    );
    let context = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|block| block.basefee = 0)
            .with_db(db.clone())
    };
    let tx = TxEnv::builder()
        .kind(TxKind::Call(contract))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let reference = context()
        .build_mainnet()
        .transact(tx.clone())
        .unwrap()
        .result;
    let actual = GuillotineMiniEvm::try_new(context())
        .unwrap()
        .transact_with_accounting(tx)
        .unwrap()
        .result;
    assert_eq!(actual, reference);
    actual
}

// A reversed sequence of MSTOREs drains the stack to memory bottom first.
// Check the full returned byte string independently of REVM and both engines' gas.
fn check_stack_trace(mut words: Vec<[u8; 32]>, actions: &[(u8, bool)]) {
    let mut code = Vec::new();
    let mut gas = 21_000;
    for word in &words {
        code.push(0x7f);
        code.extend(word);
        gas += 3;
    }
    for &(op, undo) in actions {
        code.push(op);
        gas += 3;
        let top = words.len() - 1;
        let depth = usize::from(op & 15) + 1;
        if op < 0x90 {
            if undo {
                code.push(0x50); // POP the duplicate
                gas += 2;
            } else {
                words.push(words[words.len() - depth]);
            }
        } else if undo {
            code.push(op); // SWAP is its own inverse
            gas += 3;
        } else {
            words.swap(top, top - depth);
        }
    }
    let size = u16::try_from(words.len() * 32).unwrap();
    for i in (0..words.len()).rev() {
        code.push(0x61);
        code.extend(u16::try_from(32 * i).unwrap().to_be_bytes());
        code.push(0x52);
    }
    code.push(0x61);
    code.extend(size.to_be_bytes());
    code.extend([0x5f, 0xf3]);
    let count = u64::from(size) / 32;
    // PUSH2 + MSTORE per word, linear and quadratic expansion, PUSH2 + PUSH0.
    gas += 9 * count + count * count / 512 + 5;
    let result = stack_result(code);
    assert!(result.is_success());
    assert_eq!(result.gas_used(), gas);
    assert_eq!(result.output().unwrap().as_ref(), words.as_flattened());
}

#[test]
fn stack_depth_and_capacity_boundaries() {
    for op in 0x80u8..=0x9f {
        let dup = op < 0x90;
        let required = (op & 15) + if dup { 1 } else { 2 };
        for undo in [false, true] {
            check_stack_trace((1..=required).map(|n| [n; 32]).collect(), &[(op, undo)]);
        }
        for height in [usize::from(required) - 1, 1023, 1024] {
            let mut code = vec![0x5f; height];
            code.extend([op, 0x00]);
            let result = stack_result(code);
            if height < usize::from(required) || (dup && height == 1024) {
                // REVM 30 reports both insufficient depth and excess height as StackOverflow.
                assert_eq!(
                    result,
                    ExecutionResult::Halt {
                        reason: HaltReason::StackOverflow,
                        gas_used: 100_000,
                    },
                    "op={op:#x}, height={height}"
                );
            } else {
                assert!(result.is_success());
                assert_eq!(result.gas_used(), 21_000 + 2 * height as u64 + 3);
            }
        }
    }
}

proptest! {
    #[test]
    fn stack_program_matches_every_word_and_gas(
        words in prop::collection::vec(any::<[u8; 32]>(), 17..=32),
        actions in prop::collection::vec((0x80u8..=0x9f, any::<bool>()), 1..=40),
    ) {
        // Even SWAP16 is legal initially, and no action lowers the height.
        check_stack_trace(words, &actions);
    }
}

proptest! {
    #[test]
    fn code_copy_matches_padded_window(
        offset in prop_oneof![
            3 => (0u64..96).prop_map(U256::from),
            1 => (0u32..32).prop_map(|n| U256::from(u32::MAX - n)),
            1 => any::<[u8; 32]>().prop_map(U256::from_be_bytes),
        ],
        len in 0u8..=32, position in 0u8..=32,
        initial in any::<[u8;32]>(),
    ) {
        let dest = position.min(32 - len);
        let mut code = vec![0x7f];
        code.extend_from_slice(&initial);
        code.extend_from_slice(&[0x5f, 0x52, 0x60, len, 0x7f]);
        code.extend_from_slice(&offset.to_be_bytes::<32>());
        code.extend_from_slice(&[0x60, dest, 0x39, 0x60, 32, 0x5f, 0xf3]);
        let mut expected = initial;
        for i in 0..len {
            let value = offset.checked_add(U256::from(i))
                .and_then(|n| usize::try_from(n).ok())
                .and_then(|n| code.get(n)).copied().unwrap_or_default();
            expected[usize::from(dest + i)] = value;
        }
        prop_assert_eq!(run_word_program(SpecId::CANCUN, code), expected);
    }

    #[test]
    fn callcode_checks_the_full_word_without_moving_funds(
        balance in any::<[u8; 32]>(), requested in any::<[u8; 32]>(), exact in any::<bool>(),
    ) {
        let parent = address!("1000000000000000000000000000000000000000");
        let balance = U256::from_be_bytes(balance);
        let amount = if exact { balance } else { U256::from_be_bytes(requested) };
        // CALLCODE to an empty account, then return the status and SELFBALANCE.
        let mut code = vec![0x5f, 0x5f, 0x5f, 0x5f, 0x7f];
        code.extend_from_slice(&amount.to_be_bytes::<32>());
        code.extend_from_slice(&[
            0x61, 0x12, 0x34, 0x61, 0x27, 0x10, 0xf2, 0x5f, 0x52,
            0x47, 0x60, 0x20, 0x52, 0x60, 0x40, 0x5f, 0xf3,
        ]);
        let mut db = InMemoryDB::default();
        db.insert_account_info(parent, AccountInfo::from_balance(balance)
            .with_code(Bytecode::new_raw(Bytes::from(code))));
        let ctx = Context::mainnet().modify_cfg_chained(|c| c.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.basefee = 0).with_db(db);
        let tx = TxEnv::builder().kind(TxKind::Call(parent)).gas_limit(100_000).build().unwrap();
        let outcome = GuillotineMiniEvm::try_new(ctx).unwrap().transact(tx).unwrap();
        prop_assert!(outcome.result.is_success());
        let data = outcome.result.output().unwrap();
        prop_assert_eq!(data.len(),64);
        prop_assert_eq!(U256::from_be_slice(&data[..32]), U256::from(u64::from(amount <= balance)));
        prop_assert_eq!(U256::from_be_slice(&data[32..]), balance);
        prop_assert!(outcome.state.is_empty());
    }

    #[test]
    fn clz_ignores_all_bits_below_the_first_one(
        bytes in any::<[u8;32]>(), zeros in 0usize..=256
    ) {
        // Set the high bit before shifting so every leading count is reachable.
        let value = (U256::from_be_bytes(bytes) | (U256::from(1) << 255usize)) >> zeros;
        let mut code = vec![0x7f];
        code.extend_from_slice(&value.to_be_bytes::<32>());
        code.extend_from_slice(&[0x1e, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3]);
        let actual = run_word_program(SpecId::OSAKA, code);
        prop_assert_eq!(U256::from_be_slice(&actual), U256::from(zeros));
    }

    #[test]
    fn blockhash_matches_revm_and_the_history_window(
        current in 257..=u64::MAX,
        distance in 0u64..=300,
        wide in any::<bool>(),
        stored in any::<[u8;32]>(),
    ) {
        let low = current.saturating_sub(distance);
        let query = U256::from_limbs([low, u64::from(wide), 0, 0]);
        let address = address!("1000000000000000000000000000000000000000");
        let mut code = vec![0x7f]; // PUSH32
        code.extend_from_slice(&query.to_be_bytes::<32>());
        code.extend_from_slice(&[0x40, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3]);
        let mut db = InMemoryDB::default();
        db.insert_account_info(address, AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from(code))));
        // A premature cast aliases the low 64 bits to a real database entry.
        db.cache.block_hashes.insert(U256::from(low), stored.into());
        let ctx = || Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| {
                b.number = U256::from(current);
                b.basefee = 0;
            })
            .with_db(db.clone());
        let tx = TxEnv::builder().kind(TxKind::Call(address)).gas_limit(100_000).build().unwrap();
        let actual = GuillotineMiniEvm::try_new(ctx()).unwrap().transact(tx.clone()).unwrap().result;
        let reference = ctx().build_mainnet().transact(tx).unwrap().result;
        let expected = if !wide && (current - 256..current).contains(&low) { stored } else { [0;32] };
        prop_assert!(actual.is_success() && reference.is_success());
        prop_assert_eq!(actual.output(), reference.output());
        prop_assert_eq!(actual.output().unwrap().as_ref(), expected.as_slice());
    }

    #[test]
    fn call_value_matches_checked_word_arithmetic(
        sender in any::<[u8;32]>(), recipient in any::<[u8;32]>(), amount in any::<[u8;32]>(),
        same in any::<bool>(),
    ) {
        let from = address!("1000000000000000000000000000000000000000");
        let to = if same { from } else { address!("2000000000000000000000000000000000000000") };
        let sender = U256::from_be_bytes(sender);
        let recipient = U256::from_be_bytes(recipient);
        let amount = U256::from_be_bytes(amount);
        let mut db = InMemoryDB::default();
        db.insert_account_info(to, AccountInfo::from_balance(recipient));
        db.insert_account_info(from, AccountInfo::from_balance(sender));
        let ctx = Context::mainnet().with_db(db);
        let tx = TxEnv::builder().caller(from).kind(TxKind::Call(to)).value(amount)
            .gas_limit(100_000).build().unwrap();
        let outcome = GuillotineMiniEvm::try_new(ctx).unwrap().transact(tx).unwrap();
        let debit = sender.checked_sub(amount);
        let credit = recipient.checked_add(amount);
        let accepted = debit.is_some() && (same || credit.is_some());
        prop_assert_eq!(outcome.result.is_success(), accepted);
        if !accepted || same || amount.is_zero() {
            prop_assert!(outcome.state.is_empty());
        } else {
            prop_assert_eq!(outcome.state.len(), 2);
            prop_assert_eq!(outcome.state[&from].info.balance, debit.unwrap());
            prop_assert_eq!(outcome.state[&to].info.balance, credit.unwrap());
        }
    }

    #[test]
    fn origin_uses_the_current_sender_after_reset(
        first in any::<[u8; 20]>(),
        intervening in prop::collection::vec(any::<[u8; 20]>(), 1..8),
        spec in prop::sample::select(vec![SpecId::FRONTIER, SpecId::ISTANBUL, SpecId::BERLIN, SpecId::CANCUN, SpecId::OSAKA])
    ) {
        let target = address!("1000000000000000000000000000000000000000");
        // ORIGIN, MSTORE(0), RETURN(0, 32). PUSH1 also works before Shanghai.
        let code = Bytes::from_static(&[0x32, 0x60, 0, 0x52, 0x60, 32, 0x60, 0, 0xf3]);
        let mut db = InMemoryDB::default();
        db.insert_account_info(target, AccountInfo::default().with_code(Bytecode::new_raw(code)));
        let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = spec).with_db(db);
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();

        // Revisit the initial sender after a generated history on the same handle.
        for bytes in std::iter::once(first).chain(intervening).chain([first]) {
            let tx = TxEnv::builder()
                .caller(address_from_bytes(&bytes))
                .kind(TxKind::Call(target))
                .gas_limit(100_000)
                .build()
                .unwrap();
            let result = evm.transact(tx).unwrap().result;
            prop_assert!(result.is_success());
            let mut expected = [0u8; 32];
            expected[12..].copy_from_slice(&bytes);
            prop_assert_eq!(result.output().unwrap().as_ref(), expected.as_slice());
        }
    }

    #[test]
    fn binary_havoc(index in 0usize..8, a in any::<[u8; 32]>(), b in any::<[u8; 32]>()) {
        run_binary_opcode([2, 4, 6, 16, 17, 22, 23, 27][index], a, b);
    }

    #[test]
    fn address_round_trip(bytes in any::<[u8; 20]>()) {
        prop_assert_eq!(address_to_bytes(&address_from_bytes(&bytes)), bytes);
    }

    #[test]
    fn word_round_trip(bytes in any::<[u8; 32]>()) {
        prop_assert_eq!(u256_to_be_bytes(&u256_from_be_bytes(&bytes)), bytes);
    }

    #[test]
    fn bytes_slice_round_trip(data in prop::collection::vec(any::<u8>(), 0..256)) {
        let converted = bytes_from_slice(&data);
        prop_assert_eq!(bytes_to_slice(&converted), data.as_slice());
    }

    #[test]
    fn i64_gas_clamps_negatives_to_zero(gas in any::<i64>()) {
        let expected = if gas < 0 { 0 } else { gas as u64 };
        prop_assert_eq!(i64_to_u64_gas(gas), expected);
    }

    #[test]
    fn evm_add_wraps_modulo_2_to_256(a in any::<[u8; 32]>(), b in any::<[u8; 32]>()) {
        let output = run_binary_opcode(0x01, a, b);
        let expected = U256::from_be_bytes(a).wrapping_add(U256::from_be_bytes(b)).to_be_bytes::<32>();
        prop_assert_eq!(output.as_slice(), expected.as_slice());
    }

    #[test]
    fn evm_sub_wraps_modulo_2_to_256(a in any::<[u8; 32]>(), b in any::<[u8; 32]>()) {
        let output = run_binary_opcode(0x03, a, b);
        let expected = U256::from_be_bytes(a).wrapping_sub(U256::from_be_bytes(b)).to_be_bytes::<32>();
        prop_assert_eq!(output.as_slice(), expected.as_slice());
    }

    #[test]
    fn evm_xor_matches_bitwise_xor(a in any::<[u8; 32]>(), b in any::<[u8; 32]>()) {
        let output = run_binary_opcode(0x18, a, b);
        let expected = (U256::from_be_bytes(a) ^ U256::from_be_bytes(b)).to_be_bytes::<32>();
        prop_assert_eq!(output.as_slice(), expected.as_slice());
    }
}

proptest! {
    #[test]
    fn create_commits_runtime_and_conserves_endowment(
        nonce in 0..u64::MAX, value in any::<u64>(), fund in any::<u64>(),
        byte in 0u8..0xef, revert in any::<bool>()
    ) {
        let caller = address!("9811223344556677889900112233445566778899");
        let target = caller.create(nonce);
        let mut db = InMemoryDB::default();
        db.insert_account_info(caller,AccountInfo {nonce,balance: U256::from(u64::MAX),..Default::default()});
        db.insert_account_info(target,AccountInfo::from_balance(U256::from(fund)));
        let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN).with_db(db);
        let data = vec![0x60,byte,0x5f,0x53,0x60,1,0x5f,if revert {0xfd} else {0xf3}];
        let tx = TxEnv::builder().caller(caller).kind(TxKind::Create).nonce(nonce).value(U256::from(value)).gas_limit(100_000).gas_price(0).data(data.into()).build().unwrap();
        let got = GuillotineMiniEvm::try_new(ctx).unwrap().transact(tx).unwrap();
        prop_assert_eq!(got.result.is_success(),!revert);
        prop_assert_eq!(got.result.output().unwrap().as_ref(), &[byte]);
        prop_assert_eq!(got.state[&caller].info.nonce, nonce+1);
        if revert {
            prop_assert!(!got.state.contains_key(&target));
            prop_assert_eq!(got.state[&caller].info.balance, U256::from(u64::MAX));
        } else {
            let child = &got.state[&target];
            prop_assert!(child.is_created());
            prop_assert_eq!(child.info.code.as_ref().unwrap().original_byte_slice(), &[byte]);
            prop_assert_eq!(child.info.balance, U256::from(fund)+U256::from(value));
            prop_assert_eq!(got.state[&caller].info.balance, U256::from(u64::MAX-value));
        }
    }
}

proptest! {
    #[test]
    fn dynamic_fee_transfers_conserve_value_after_base_fee_burn(
        base in 0u64..1000, cap in 0u64..1000, tip in 0u64..1000,
        value in any::<u32>(), nonce in 0..u64::MAX, revert in any::<bool>(),
        data in proptest::collection::vec(any::<u8>(), 0..65), prague in any::<bool>()
    ) {
        let sender=address!("2000000000000000000000000000000000000000");
        let recipient=address!("3000000000000000000000000000000000000000");
        let miner=address!("4000000000000000000000000000000000000000");
        let mut db=InMemoryDB::default();
        let start=U256::from(u64::MAX);
        db.insert_account_info(sender,AccountInfo{balance:start,nonce,..Default::default()});
        let code=if revert {Bytes::from_static(&[0x5f,0x5f,0xfd])} else {Bytes::from_static(&[0])};
        db.insert_account_info(recipient,AccountInfo::default().with_code(Bytecode::new_legacy(code)));
        let make=||Context::mainnet().modify_cfg_chained(|cfg|cfg.spec=if prague {SpecId::PRAGUE} else {SpecId::CANCUN})
          .modify_block_chained(|b|{b.basefee=base;b.beneficiary=miner;}).with_db(db.clone());
        let tx=TxEnv::builder().caller(sender).nonce(nonce).kind(TxKind::Call(recipient))
            .gas_limit(100_000).gas_price(u128::from(base+cap)).gas_priority_fee(Some(u128::from(tip.min(base+cap))))
            .value(U256::from(value)).data(data.into()).build().unwrap();
        let expected=make().build_mainnet().transact(tx.clone()).unwrap();
        let got=GuillotineMiniEvm::new(make()).transact_with_accounting(tx).unwrap();
        prop_assert_eq!(&got.result,&expected.result);
        let gas=U256::from(got.result.gas_used());
        let remaining=got.state[&sender].info.balance;
        let reward=got.state[&miner].info.balance;
        let transfer=got.state.get(&recipient).map(|a|a.info.balance).unwrap_or_default();
        prop_assert_eq!(remaining,expected.state[&sender].info.balance);
        prop_assert_eq!(got.state[&sender].info.nonce,nonce+1);
        prop_assert_eq!(reward,gas*U256::from(tip.min(cap)));
        prop_assert_eq!(transfer,if revert {U256::ZERO} else {U256::from(value)});
        prop_assert_eq!(remaining+transfer+reward+gas*U256::from(base),start);
    }
}

proptest! {
    #[test]
    fn blob_burn_is_independent_of_reimbursement_and_tip(
        count in 1usize..=6, price in 1u64..=1024, headroom in 0u64..1024,
        base in 1u64..1000, tip in 0u64..=100, value in any::<u32>(),
        revert in any::<bool>(), prague in any::<bool>(),
        data in proptest::collection::vec(any::<u8>(), 0..129)
    ) {
        use revm::primitives::{eip4844::GAS_PER_BLOB, B256};
        let sender = address!("2000000000000000000000000000000000000000");
        let target = address!("3000000000000000000000000000000000000000");
        let miner = address!("4000000000000000000000000000000000000000");
        let start = U256::from(u64::MAX);
        let mut db = InMemoryDB::default();
        db.insert_account_info(sender, AccountInfo {balance:start, ..Default::default()});
        let code = if revert { Bytes::from_static(&[0x5f,0x5f,0xfd]) } else { Bytes::from_static(&[0]) };
        db.insert_account_info(target, AccountInfo::default().with_code(Bytecode::new_legacy(code)));
        let make = || Context::mainnet()
            .modify_cfg_chained(|cfg| {
                cfg.spec = if prague { SpecId::PRAGUE } else { SpecId::CANCUN };
                cfg.max_blobs_per_tx = Some(6);
            })
            .modify_block_chained(|b| {
                b.basefee = base;
                b.beneficiary = miner;
                b.blob_excess_gas_and_price.as_mut().unwrap().blob_gasprice = u128::from(price);
            }).with_db(db.clone());
        let tx = TxEnv::builder().caller(sender).kind(TxKind::Call(target))
            .gas_limit(100_000).gas_price(u128::from(base+100)).gas_priority_fee(Some(u128::from(tip)))
            .value(U256::from(value)).data(data.into())
            .blob_hashes(vec![B256::repeat_byte(1); count]).max_fee_per_blob_gas(u128::from(price+headroom))
            .build().unwrap();
        let expected = make().build_mainnet().transact(tx.clone()).unwrap();
        let got = GuillotineMiniEvm::new(make()).transact_with_accounting(tx).unwrap();
        prop_assert_eq!(&got.result, &expected.result);
        let gas = U256::from(got.result.gas_used());
        let remaining = got.state[&sender].info.balance;
        let reward = got.state[&miner].info.balance;
        let transfer = got.state.get(&target).map(|a|a.info.balance).unwrap_or_default();
        let blob_burn = U256::from(count as u64 * GAS_PER_BLOB * price);
        prop_assert_eq!(remaining, expected.state[&sender].info.balance);
        prop_assert_eq!(got.state[&sender].info.nonce, 1);
        prop_assert_eq!(reward, gas * U256::from(tip));
        prop_assert_eq!(transfer, if revert { U256::ZERO } else { U256::from(value) });
        prop_assert_eq!(remaining + transfer + reward + gas * U256::from(base) + blob_burn, start);
    }
}

proptest! {
    #[test]
    fn classified_halts_burn_full_limit_and_revert_value(
        limit in 30_000u64..1_000_000, price in 1u64..1_000,
        value in any::<u32>(), depth in 0usize..16, k in 0u8..8,
        data in proptest::collection::vec(any::<u8>(),0..65)
    ) {
        let sender = address!("2000000000000000000000000000000000000000");
        let recipient = address!("3000000000000000000000000000000000000000");
        let mut db = InMemoryDB::default();
        let start = U256::from(u64::MAX);
        db.insert_account_info(sender, AccountInfo{balance:start,..Default::default()});
        let code = match k {
            0 => vec![0xfe],
            1 => vec![0x5f, 0x19, 0x56],
            2 => vec![0x5f, 0x57],
            3 => vec![0x5f; 1025],
            6 => vec![0x60, depth as u8, 0x50, 0x0c],
            7 => vec![0x60, depth as u8, 0x1e], // CLZ before Osaka
            _ => {
                let mut bytes = vec![0x5f;depth];
                bytes.push((if k==4 {0x80} else {0x90}) + depth as u8);
                bytes
            }
        };
        db.insert_account_info(recipient,AccountInfo::default().with_code(Bytecode::new_legacy(code.into())));
        let make = || Context::mainnet().modify_cfg_chained(|cfg| cfg.spec=SpecId::PRAGUE)
            .modify_block_chained(|b| b.basefee=0).with_db(db.clone());
        let tx = TxEnv::builder().caller(sender).kind(TxKind::Call(recipient))
            .gas_limit(limit).gas_price(u128::from(price)).value(U256::from(value))
            .data(data.into()).build().unwrap();
        let expected = make().build_mainnet().transact(tx.clone()).unwrap();
        let got = GuillotineMiniEvm::new(make()).transact_with_accounting(tx).unwrap();
        prop_assert!(got.result.is_halt());
        prop_assert_eq!(&got.result,&expected.result);
        prop_assert_eq!(got.result.gas_used(),limit);
        prop_assert!(!got.state.contains_key(&recipient));
        prop_assert_eq!(got.state[&sender].info.balance,start-U256::from(price*limit));
    }
}

proptest! {
    #[test]
    fn paid_designated_sender_matches_revm(
        nonce in 0..u64::MAX, value in any::<u32>(), tip in 0u64..1024,
        target in any::<[u8;20]>(), revert in any::<bool>(), detached in any::<bool>(),
        owner_mines in any::<bool>(), input in proptest::collection::vec(any::<u8>(), 0..65)
    ) {
        let owner=address!("2000000000000000000000000000000000000000");
        let to=address!("3000000000000000000000000000000000000000");
        let miner=if owner_mines {owner} else {address!("4000000000000000000000000000000000000000")};
        let mut db=InMemoryDB::default();
        let marker=Bytecode::new_eip7702(target.into());
        let mut info=AccountInfo{balance:U256::from(u64::MAX),nonce,..Default::default()}.with_code(marker.clone());
        if detached {
            db.cache.contracts.insert(info.code_hash,info.code.take().unwrap());
        }
        db.insert_account_info(owner,info);
        let code=if revert {Bytes::from_static(&[0x5f,0x5f,0xfd])} else {Bytes::from_static(&[0])};
        db.insert_account_info(to,AccountInfo::default().with_code(Bytecode::new_legacy(code)));
        let make=||Context::mainnet().modify_cfg_chained(|cfg|cfg.spec=SpecId::PRAGUE)
          .modify_block_chained(|b|{b.basefee=7;b.beneficiary=miner;}).with_db(db.clone());
        let tx=TxEnv::builder().caller(owner).nonce(nonce).kind(TxKind::Call(to))
            .gas_limit(100_000).gas_price(u128::from(7+tip)).gas_priority_fee(Some(u128::from(tip)))
            .value(U256::from(value)).data(input.into()).build().unwrap();
        let expected=make().build_mainnet().transact(tx.clone()).unwrap();
        let got=GuillotineMiniEvm::new(make()).transact_with_accounting(tx).unwrap();
        prop_assert_eq!(&got.result,&expected.result);
        for addr in [owner,miner,to] {
            let touched=|r:&revm::context::result::ResultAndState|r.state.get(&addr).filter(|a|a.is_touched())
                .map(|a|(a.info.balance,a.info.nonce,a.info.code_hash));
            prop_assert_eq!(touched(&got),touched(&expected));
        }
        prop_assert_eq!(got.state[&owner].info.code_hash,marker.hash_slow());
        prop_assert_eq!(got.state[&owner].info.nonce,nonce+1);
    }
}
