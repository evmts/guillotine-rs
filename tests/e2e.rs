//! Exercise the public adapter and linked crypto from a downstream Cargo target.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, Address, Bytes, TxKind},
    state::{AccountInfo, Bytecode},
    Context, MainContext,
};

const CONTRACT: Address = address!("1000000000000000000000000000000000000000");

#[test]
fn keccak_opcode_hashes_calldata() {
    // Copy calldata to memory, hash it, and return the 32-byte digest.
    let code = Bytes::from_static(&[
        0x36, 0x5f, 0x5f, 0x37, 0x36, 0x5f, 0x20, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3,
    ]);
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        CONTRACT,
        AccountInfo::default().with_code(Bytecode::new_raw(code)),
    );
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db);
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .data(Bytes::from_static(b"abc"))
        .build()
        .unwrap();
    let result = evm.transact(tx).unwrap().result;
    assert!(result.is_success(), "{result:?}");
    let expected =
        revm::primitives::b256!("4e03657aea45a94fc7d47ba826c8d667c0d1e6e33a64a036ec44f58fa12d6c45");
    assert_eq!(result.output().unwrap().as_ref(), expected.as_slice());
}

#[test]
fn prague_bls_g1_adds_two_identity_points() {
    // EIP-2537 encodes the point at infinity as 128 zero bytes.
    let g1_add = address!("000000000000000000000000000000000000000b");
    let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = SpecId::PRAGUE);
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    let tx = TxEnv::builder()
        .kind(TxKind::Call(g1_add))
        .gas_limit(100_000)
        .data(Bytes::from(vec![0; 256]))
        .build()
        .unwrap();
    let result = evm.transact(tx).unwrap().result;
    assert!(result.is_success(), "{result:?}");
    assert_eq!(result.output().unwrap().as_ref(), &[0; 128]);
}

#[test]
fn cancun_kzg_verifies_a_mainnet_proof() {
    // c-kzg-4844 test vector verify_kzg_proof_case_correct_proof_4_4.
    let data = revm::primitives::hex!(
        "01e798154708fe7789429634053cbf9f99b619f9f084048927333fce637f549b"
        "73eda753299d7d483339d80809a1d80553bda402fffe5bfeffffffff00000000"
        "1522a4a7f34e1ea350ae07c29c96c7e79655aa926122e95fe69fcbd932ca49e9"
        "8f59a8d2a1a625a17f3fea0fe5eb8c896db3764f3185481bc22f91b4aaffcca25f26936857bc3a7c2539ea8ec3a952b7"
        "a62ad71d14c5719385c0686f1871430475bf3a00f0aa3f7b8dd99a9abc2160744faf0070725e00b60ad9a026a15b1a8c"
    );
    let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN);
    let tx = TxEnv::builder()
        .kind(TxKind::Call(address!(
            "000000000000000000000000000000000000000a"
        )))
        .data(Bytes::copy_from_slice(&data))
        .gas_limit(100_000)
        .build()
        .unwrap();

    let result = GuillotineMiniEvm::try_new(ctx)
        .unwrap()
        .transact(tx)
        .unwrap()
        .result;
    assert!(result.is_success(), "{result:?}");
    assert_eq!(
        result.output().unwrap().as_ref(),
        &revm::primitives::hex!(
            "0000000000000000000000000000000000000000000000000000000000001000"
            "73eda753299d7d483339d80809a1d80553bda402fffe5bfeffffffff00000001"
        )
    );
}

#[test]
fn storage_clear_reports_original_value_and_preserves_account_info() {
    use revm::{database_interface::DatabaseCommit, primitives::U256};

    // Clear slot zero and leave slot one untouched.
    let code = Bytecode::new_raw(Bytes::from_static(&[0x5f, 0x5f, 0x55, 0x00]));
    let mut db = InMemoryDB::default();
    let mut info = AccountInfo::default().with_code(code);
    info.balance = U256::from(100);
    db.insert_account_info(CONTRACT, info);
    db.insert_account_storage(CONTRACT, U256::ZERO, U256::from(42))
        .unwrap();
    db.insert_account_storage(CONTRACT, U256::from(1), U256::from(9))
        .unwrap();

    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db);
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let outcome = evm.transact(tx.clone()).unwrap();
    assert!(outcome.result.is_success());
    let account = &outcome.state[&CONTRACT];
    assert_eq!(account.info.balance, U256::from(100));
    assert_eq!(account.storage.len(), 1);
    let slot = &account.storage[&U256::ZERO];
    assert_eq!(slot.original_value, U256::from(42));
    assert_eq!(slot.present_value, U256::ZERO);

    evm.ctx.journaled_state.database.commit(outcome.state);
    let repeated = evm.transact(tx).unwrap();
    assert!(repeated.result.is_success());
    assert!(repeated.state.is_empty());
}

#[test]
fn slot_twenty_read_and_increment_matches_revm() {
    use revm::{primitives::U256, ExecuteEvm, MainBuilder};

    // value = SLOAD(20); SSTORE(20, value + 1); return value.
    let code = Bytecode::new_raw(Bytes::from_static(&[
        0x60, 0x14, 0x54, 0x80, 0x60, 0x01, 0x01, 0x60, 0x14, 0x55, 0x5f, 0x52, 0x60, 0x20, 0x5f,
        0xf3,
    ]));
    let slot = U256::from(20);
    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    db.insert_account_storage(CONTRACT, slot, U256::from(0x2a))
        .unwrap();
    let ctx = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|block| block.basefee = 0)
            .with_db(db.clone())
    };
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();

    let expected = ctx().build_mainnet().transact(tx.clone()).unwrap();
    let actual = GuillotineMiniEvm::try_new(ctx())
        .unwrap()
        .transact(tx)
        .unwrap();

    assert!(expected.result.is_success(), "{:?}", expected.result);
    assert!(actual.result.is_success(), "{:?}", actual.result);
    assert_eq!(actual.result.output(), expected.result.output());
    assert_eq!(
        actual.result.output().unwrap().as_ref(),
        U256::from(0x2a).to_be_bytes::<32>()
    );
    // The adapter reports execution gas without the 21,000 intrinsic charge.
    assert_eq!(
        actual.result.gas_used() + 21_000,
        expected.result.gas_used()
    );
    let revm_slot = &expected.state[&CONTRACT].storage[&slot];
    let slot_change = &actual.state[&CONTRACT].storage[&slot];
    assert_eq!(slot_change.original_value, revm_slot.original_value);
    assert_eq!(slot_change.present_value, revm_slot.present_value);
    assert_eq!(slot_change.present_value, U256::from(0x2b));
}

#[test]
fn ordinary_nested_read_matches_revm() {
    use revm::{primitives::U256, ExecuteEvm, MainBuilder};

    let callee = address!("2000000000000000000000000000000000000000");
    // Callee: return SLOAD(0).
    let callee_code = Bytecode::new_raw(Bytes::from_static(&[
        0x5f, 0x54, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3,
    ]));
    // Caller: STATICCALL(gas, callee, 0, 0, 0, 32); return memory[0..32].
    let mut caller_code = vec![0x60, 0x20, 0x5f, 0x5f, 0x5f, 0x73];
    caller_code.extend_from_slice(callee.as_slice());
    caller_code.extend_from_slice(&[0x5a, 0xfa, 0x50, 0x60, 0x20, 0x5f, 0xf3]);
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        CONTRACT,
        AccountInfo::default().with_code(Bytecode::new_raw(caller_code.into())),
    );
    db.insert_account_info(callee, AccountInfo::default().with_code(callee_code));
    db.insert_account_storage(callee, U256::ZERO, U256::from(0x2a))
        .unwrap();
    let ctx = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|block| block.basefee = 0)
            .with_db(db.clone())
    };
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();

    let expected = ctx().build_mainnet().transact(tx.clone()).unwrap();
    let actual = GuillotineMiniEvm::try_new(ctx())
        .unwrap()
        .transact(tx)
        .unwrap();

    assert!(expected.result.is_success(), "{:?}", expected.result);
    assert!(actual.result.is_success(), "{:?}", actual.result);
    assert_eq!(
        expected.result.output().unwrap().as_ref(),
        U256::from(0x2a).to_be_bytes::<32>()
    );
    assert_eq!(actual.result.output(), expected.result.output());
    // The adapter reports execution gas without the 21,000 intrinsic charge.
    assert_eq!(
        actual.result.gas_used() + 21_000,
        expected.result.gas_used()
    );
    // A read changes no storage.
    assert!(actual.state.is_empty(), "{:?}", actual.state);
}

#[test]
fn log_payload_larger_than_four_kib_is_returned_in_full() {
    // LOG0 over 4097 bytes of newly expanded zero-filled memory.
    let code = Bytecode::new_raw(Bytes::from_static(&[0x61, 0x10, 0x01, 0x5f, 0xa0, 0x00]));
    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db);
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let result = GuillotineMiniEvm::try_new(ctx)
        .unwrap()
        .transact(tx)
        .unwrap()
        .result;
    assert!(result.is_success());
    assert_eq!(result.logs()[0].data.data.as_ref(), &[0; 4097]);
}

#[test]
fn access_list_prewarms_storage_slot_and_resets_between_calls() {
    use revm::{
        context_interface::transaction::{AccessList, AccessListItem},
        primitives::{B256, U256},
        ExecuteEvm, MainBuilder,
    };

    // SLOAD(slot 0x14), store in memory, RETURN 32 bytes.
    let code = Bytecode::new_raw(Bytes::from_static(&[
        0x60, 0x14, 0x54, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3,
    ]));
    let slot = U256::from(0x14);
    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    db.insert_account_storage(CONTRACT, slot, U256::from(0x77))
        .unwrap();

    let ctx = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|block| block.basefee = 0)
            .with_db(db.clone())
    };
    let cold_tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();
    let warm_tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .gas_price(0)
        .access_list(AccessList(vec![AccessListItem {
            address: CONTRACT,
            storage_keys: vec![B256::from(slot.to_be_bytes::<32>())],
        }]))
        .build()
        .unwrap();

    let mut evm = GuillotineMiniEvm::try_new(ctx()).unwrap();
    let warm = evm.transact(warm_tx.clone()).unwrap().result;
    let cold_after_warm = evm.transact(cold_tx.clone()).unwrap().result;

    let revm_warm = ctx().build_mainnet().transact(warm_tx).unwrap().result;
    let revm_cold = ctx().build_mainnet().transact(cold_tx).unwrap().result;

    assert!(warm.is_success(), "{warm:?}");
    assert!(cold_after_warm.is_success(), "{cold_after_warm:?}");
    assert_eq!(warm.output(), revm_warm.output());
    assert_eq!(cold_after_warm.output(), revm_cold.output());
    // EIP-2929: pre-warming the slot turns a 2100-gas cold SLOAD into a 100-gas warm SLOAD.
    assert_eq!(cold_after_warm.gas_used() - warm.gas_used(), 2_000);
    // REVM adds 21,000 base + 2,400 address + 1,900 storage key intrinsic gas on the warm tx.
    assert_eq!(
        warm.gas_used() + 21_000 + 2_400 + 1_900,
        revm_warm.gas_used()
    );
    // Second call on the same adapter must NOT inherit the first call's access list.
    assert_eq!(cold_after_warm.gas_used() + 21_000, revm_cold.gas_used());
}

#[test]
fn access_list_prewarms_call_target_address_matching_revm() {
    use revm::{
        context_interface::transaction::{AccessList, AccessListItem},
        ExecuteEvm, MainBuilder,
    };

    let callee = address!("2000000000000000000000000000000000000000");
    // Callee: STOP
    let callee_code = Bytecode::new_raw(Bytes::from_static(&[0x00]));
    // Caller: STATICCALL(gas, callee, 0, 0, 0, 0); POP; STOP
    let mut caller_code = vec![0x5f, 0x5f, 0x5f, 0x5f, 0x73];
    caller_code.extend_from_slice(callee.as_slice());
    caller_code.extend_from_slice(&[0x5a, 0xfa, 0x50, 0x00]);

    let mut db = InMemoryDB::default();
    db.insert_account_info(
        CONTRACT,
        AccountInfo::default().with_code(Bytecode::new_raw(caller_code.into())),
    );
    db.insert_account_info(callee, AccountInfo::default().with_code(callee_code));

    let ctx = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|block| block.basefee = 0)
            .with_db(db.clone())
    };
    let cold_tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();
    let warm_tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .gas_price(0)
        .access_list(AccessList(vec![AccessListItem {
            address: callee,
            storage_keys: vec![],
        }]))
        .build()
        .unwrap();

    let mut evm = GuillotineMiniEvm::try_new(ctx()).unwrap();
    let warm = evm.transact(warm_tx.clone()).unwrap().result;
    let cold = evm.transact(cold_tx.clone()).unwrap().result;
    let revm_warm = ctx().build_mainnet().transact(warm_tx).unwrap().result;

    assert!(warm.is_success(), "{warm:?}");
    assert!(cold.is_success(), "{cold:?}");
    // Pre-warming the callee address saves 2500 gas (2600 cold -> 100 warm).
    assert_eq!(cold.gas_used() - warm.gas_used(), 2_500);
    assert_eq!(warm.gas_used() + 21_000 + 2_400, revm_warm.gas_used());
}

#[test]
fn gasprice_matches_revm_across_transactions() {
    use revm::{primitives::U256, ExecuteEvm, MainBuilder};

    // GASPRICE, PUSH0, MSTORE, PUSH1 32, PUSH0, RETURN.
    let code = Bytecode::new_raw(Bytes::from_static(&[
        0x3a, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3,
    ]));
    let sender = address!("a94f5374fce5edbc8e2a8697c15331677e6ebf0b");
    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    db.insert_account_info(
        sender,
        AccountInfo {
            balance: U256::from(1u128 << 120),
            ..Default::default()
        },
    );
    let ctx = |basefee| {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|block| block.basefee = basefee)
            .with_db(db.clone())
    };
    let mut evm = GuillotineMiniEvm::try_new(ctx(7)).unwrap();

    for (basefee, price, tip, expected) in [
        (7, 1u128 << 70, None, 1u128 << 70), // legacy, wider than u64
        (7, 100, Some(2), 9),                // base fee plus tip
        (7, 8, Some(2), 8),                  // capped by max fee
        (0, 0, None, 0),                     // no price left from a previous call
    ] {
        let tx = TxEnv::builder()
            .caller(sender)
            .kind(TxKind::Call(CONTRACT))
            .gas_limit(100_000)
            .gas_price(price)
            .gas_priority_fee(tip)
            .build()
            .unwrap();
        let reference = ctx(basefee)
            .build_mainnet()
            .transact(tx.clone())
            .unwrap()
            .result;
        evm.ctx.block.basefee = basefee;
        let actual = evm.transact(tx).unwrap().result;
        assert!(reference.is_success(), "{reference:?}");
        assert!(actual.is_success(), "{actual:?}");
        assert_eq!(actual.output(), reference.output());
        assert_eq!(
            U256::from_be_slice(actual.output().unwrap()),
            U256::from(expected)
        );
    }
}

#[test]
fn eip4844_blob_hashes_match_revm_and_reset_between_calls() {
    use revm::{primitives::b256, ExecuteEvm, MainBuilder};

    // Return 96 bytes: BLOBHASH(0) || BLOBHASH(1) || BLOBHASH(2)
    let code = Bytecode::new_raw(Bytes::from_static(&[
        0x5f, 0x49, 0x5f, 0x52, // BLOBHASH(0) -> mem[0..32]
        0x60, 0x01, 0x49, 0x60, 0x20, 0x52, // BLOBHASH(1) -> mem[32..64]
        0x60, 0x02, 0x49, 0x60, 0x40, 0x52, // BLOBHASH(2) -> mem[64..96] (OOB -> 0)
        0x60, 0x60, 0x5f, 0xf3, // RETURN(0, 96)
    ]));
    let hash0 = b256!("01000000000000000000000000000000000000000000000000000000000000aa");
    let hash1 = b256!("01000000000000000000000000000000000000000000000000000000000000bb");
    let sender = address!("a94f5374fce5edbc8e2a8697c15331677e6ebf0b");

    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    db.insert_account_info(
        sender,
        AccountInfo {
            balance: revm::primitives::U256::from(1_000_000_000_000_000_000_u128),
            ..Default::default()
        },
    );

    for spec in [SpecId::CANCUN, SpecId::PRAGUE] {
        let ctx = || {
            Context::mainnet()
                .modify_cfg_chained(|cfg| cfg.spec = spec)
                .modify_block_chained(|block| block.basefee = 0)
                .with_db(db.clone())
        };
        let tx_with_blobs = TxEnv::builder()
            .caller(sender)
            .kind(TxKind::Call(CONTRACT))
            .gas_limit(100_000)
            .gas_price(0)
            .max_fee_per_blob_gas(1_000_000_000)
            .blob_hashes(vec![hash0, hash1])
            .build()
            .unwrap();
        let tx_without_blobs = TxEnv::builder()
            .caller(sender)
            .kind(TxKind::Call(CONTRACT))
            .gas_limit(100_000)
            .gas_price(0)
            .build()
            .unwrap();

        let revm_out = ctx()
            .build_mainnet()
            .transact(tx_with_blobs.clone())
            .unwrap()
            .result;
        let mut evm = GuillotineMiniEvm::try_new(ctx()).unwrap();
        let actual = evm.transact(tx_with_blobs).unwrap().result;
        assert!(actual.is_success(), "{actual:?}");
        assert_eq!(actual.output(), revm_out.output());

        let out = actual.output().unwrap();
        assert_eq!(&out[0..32], hash0.as_slice());
        assert_eq!(&out[32..64], hash1.as_slice());
        assert_eq!(&out[64..96], &[0u8; 32]);

        // Subsequent call without blob hashes must see all zeros (reset isolation).
        let after_reset = evm.transact(tx_without_blobs).unwrap().result;
        assert!(after_reset.is_success(), "{after_reset:?}");
        assert_eq!(after_reset.output().unwrap().as_ref(), &[0u8; 96]);
    }
}

#[test]
fn blobhash_opcode_reverts_before_cancun() {
    // PUSH1 0, BLOBHASH, STOP — invalid opcode on Shanghai.
    let code = Bytecode::new_raw(Bytes::from_static(&[0x60, 0x00, 0x49, 0x00]));
    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::SHANGHAI)
        .with_db(db);
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let result = GuillotineMiniEvm::try_new(ctx)
        .unwrap()
        .transact(tx)
        .unwrap()
        .result;
    assert!(!result.is_success(), "BLOBHASH must fail on Shanghai");
}

#[test]
fn gas_limit_above_i64_max_returns_ffi_error() {
    use guillotine_rs::EvmAdapterError;

    let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN);
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit((i64::MAX as u64) + 1)
        .build()
        .unwrap();
    let err = evm.transact(tx).unwrap_err();
    assert_eq!(
        err,
        EvmAdapterError::Ffi("gas limit exceeds the native range")
    );
}

#[test]
fn all_supported_hardforks_construct_cleanly() {
    let specs = [
        SpecId::FRONTIER,
        SpecId::FRONTIER_THAWING,
        SpecId::HOMESTEAD,
        SpecId::DAO_FORK,
        SpecId::TANGERINE,
        SpecId::SPURIOUS_DRAGON,
        SpecId::BYZANTIUM,
        SpecId::CONSTANTINOPLE,
        SpecId::PETERSBURG,
        SpecId::ISTANBUL,
        SpecId::MUIR_GLACIER,
        SpecId::BERLIN,
        SpecId::LONDON,
        SpecId::ARROW_GLACIER,
        SpecId::GRAY_GLACIER,
        SpecId::MERGE,
        SpecId::SHANGHAI,
        SpecId::CANCUN,
        SpecId::PRAGUE,
        SpecId::OSAKA,
    ];
    for spec in specs {
        let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = spec);
        let evm = GuillotineMiniEvm::try_new(ctx);
        assert!(evm.is_ok(), "failed to construct for spec {spec:?}");
    }
}

use guillotine_rs::EvmAdapterError;
use revm::{
    database_interface::{DBErrorMarker, Database},
    primitives::{B256, U256},
};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
struct TestDbError(&'static str);

impl fmt::Display for TestDbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for TestDbError {}
impl DBErrorMarker for TestDbError {}

#[derive(Clone, Copy)]
enum FailMode {
    None,
    Basic(Address),
    CodeByHash,
    BlockHash,
    Storage(Address, U256),
}

struct FaultyDb {
    inner: InMemoryDB,
    fail: FailMode,
    reads: Vec<u64>,
}

impl Database for FaultyDb {
    type Error = TestDbError;

    fn basic(&mut self, address: Address) -> Result<Option<AccountInfo>, Self::Error> {
        if let FailMode::Basic(target) = self.fail {
            if address == target {
                return Err(TestDbError("basic failed"));
            }
        }
        Ok(self.inner.basic(address).unwrap())
    }

    fn code_by_hash(&mut self, code_hash: B256) -> Result<Bytecode, Self::Error> {
        if matches!(self.fail, FailMode::CodeByHash) {
            return Err(TestDbError("code_by_hash failed"));
        }
        Ok(self.inner.code_by_hash(code_hash).unwrap())
    }

    fn storage(&mut self, address: Address, index: U256) -> Result<U256, Self::Error> {
        if let FailMode::Storage(target, slot) = self.fail {
            if address == target && index == slot {
                return Err(TestDbError("storage failed"));
            }
        }
        Ok(self.inner.storage(address, index).unwrap())
    }

    fn block_hash(&mut self, number: u64) -> Result<B256, Self::Error> {
        self.reads.push(number);
        if matches!(self.fail, FailMode::BlockHash) {
            return Err(TestDbError("block_hash failed"));
        }
        Ok(self.inner.block_hash(number).unwrap())
    }
}

#[test]
fn database_errors_propagate_from_basic_code_and_loaders() {
    let callee = address!("2000000000000000000000000000000000000000");
    // Caller: STATICCALL(gas, callee, 0, 0, 0, 0); POP; SLOAD(5); STOP
    let mut caller_code = vec![0x5f, 0x5f, 0x5f, 0x5f, 0x73];
    caller_code.extend_from_slice(callee.as_slice());
    caller_code.extend_from_slice(&[0x5a, 0xfa, 0x50, 0x60, 0x05, 0x54, 0x50, 0x00]);
    let caller_bytes = Bytes::from(caller_code);
    let caller_hash = revm::primitives::keccak256(&caller_bytes);

    let mut base = InMemoryDB::default();
    base.insert_account_info(
        CONTRACT,
        AccountInfo {
            code_hash: caller_hash,
            code: None, // forces code_by_hash lookup
            ..Default::default()
        },
    );
    base.cache
        .contracts
        .insert(caller_hash, Bytecode::new_raw(caller_bytes));
    base.insert_account_info(
        callee,
        AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from_static(&[0x00]))),
    );

    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();

    // 1. Top-level basic() error
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(FaultyDb {
            reads: Vec::new(),
            inner: base.clone(),
            fail: FailMode::Basic(CONTRACT),
        });
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    assert_eq!(
        evm.transact(tx.clone()).unwrap_err(),
        EvmAdapterError::Db(TestDbError("basic failed"))
    );

    // 2. Top-level code_by_hash() error
    evm.ctx.journaled_state.database.fail = FailMode::CodeByHash;
    assert_eq!(
        evm.transact(tx.clone()).unwrap_err(),
        EvmAdapterError::Db(TestDbError("code_by_hash failed"))
    );

    // 3. Nested account loader error (basic() on callee during STATICCALL)
    evm.ctx.journaled_state.database.fail = FailMode::Basic(callee);
    assert_eq!(
        evm.transact(tx.clone()).unwrap_err(),
        EvmAdapterError::Db(TestDbError("basic failed"))
    );

    // 4. Lazy storage loader error (storage() on slot 5 during SLOAD)
    evm.ctx.journaled_state.database.fail = FailMode::Storage(CONTRACT, U256::from(5));
    assert_eq!(
        evm.transact(tx.clone()).unwrap_err(),
        EvmAdapterError::Db(TestDbError("storage failed"))
    );

    // Reading an external account before any CALL must propagate DB errors too.
    for opcode in [0x31, 0x3b, 0x3c] {
        let mut code = if opcode == 0x3c {
            vec![0x60, 1, 0x5f, 0x5f] // copy one byte to offset zero
        } else {
            vec![]
        };
        code.push(0x73); // PUSH20
        code.extend_from_slice(callee.as_slice());
        code.extend_from_slice(&[opcode, 0x00]);
        let mut db = base.clone();
        db.insert_account_info(
            CONTRACT,
            AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from(code))),
        );
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .with_db(FaultyDb {
                reads: Vec::new(),
                inner: db,
                fail: FailMode::Basic(callee),
            });
        let mut probe = GuillotineMiniEvm::try_new(ctx).unwrap();
        assert_eq!(
            probe.transact(tx.clone()).unwrap_err(),
            EvmAdapterError::Db(TestDbError("basic failed")),
            "opcode {opcode:#x}"
        );
        probe.ctx.journaled_state.database.fail = FailMode::None;
        assert!(probe.transact(tx.clone()).unwrap().result.is_success());
    }

    // 5. Adapter recovers cleanly once database errors clear
    evm.ctx.journaled_state.database.fail = FailMode::None;
    let recovered = evm.transact(tx).unwrap();
    assert!(recovered.result.is_success());
}

#[test]
fn lazy_code_by_hash_resolves_top_level_and_nested_calls() {
    use revm::primitives::U256;

    let callee = address!("2000000000000000000000000000000000000000");
    // Callee: return 0x99
    let callee_bytes = Bytes::from_static(&[0x60, 0x99, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3]);
    let callee_hash = revm::primitives::keccak256(&callee_bytes);

    // Caller: STATICCALL(gas, callee, 0, 0, 0, 32); RETURN(0, 32)
    let mut caller_vec = vec![0x60, 0x20, 0x5f, 0x5f, 0x5f, 0x73];
    caller_vec.extend_from_slice(callee.as_slice());
    caller_vec.extend_from_slice(&[0x5a, 0xfa, 0x50, 0x60, 0x20, 0x5f, 0xf3]);
    let caller_bytes = Bytes::from(caller_vec);
    let caller_hash = revm::primitives::keccak256(&caller_bytes);

    let mut db = InMemoryDB::default();
    db.insert_account_info(
        CONTRACT,
        AccountInfo {
            code_hash: caller_hash,
            code: None,
            ..Default::default()
        },
    );
    db.insert_account_info(
        callee,
        AccountInfo {
            code_hash: callee_hash,
            code: None,
            ..Default::default()
        },
    );
    db.cache
        .contracts
        .insert(caller_hash, Bytecode::new_raw(caller_bytes));
    db.cache
        .contracts
        .insert(callee_hash, Bytecode::new_raw(callee_bytes));

    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db);
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let result = GuillotineMiniEvm::try_new(ctx)
        .unwrap()
        .transact(tx)
        .unwrap()
        .result;
    assert!(result.is_success(), "{result:?}");
    assert_eq!(
        result.output().unwrap().as_ref(),
        U256::from(0x99).to_be_bytes::<32>()
    );
}

#[test]
fn revert_preserves_payload_and_discards_storage_writes() {
    use revm::context_interface::result::ExecutionResult;

    // SSTORE(0, 1); MSTORE(0, 0xdeadbeef); REVERT(28, 4)
    let code = Bytecode::new_raw(Bytes::from_static(&[
        0x60, 0x01, 0x5f, 0x55, // SSTORE(0, 1)
        0x63, 0xde, 0xad, 0xbe, 0xef, 0x5f, 0x52, // MSTORE(0, 0xdeadbeef)
        0x60, 0x04, 0x60, 0x1c, 0xfd, // REVERT(28, 4)
    ]));
    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db);
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();

    let outcome = GuillotineMiniEvm::try_new(ctx)
        .unwrap()
        .transact(tx)
        .unwrap();
    match outcome.result {
        ExecutionResult::Revert { output, gas_used } => {
            assert!(gas_used > 0);
            assert_eq!(output.as_ref(), &[0xde, 0xad, 0xbe, 0xef]);
        }
        other => panic!("expected Revert, got {other:?}"),
    }
    assert!(
        outcome.state.is_empty(),
        "reverted call must not report storage writes: {:?}",
        outcome.state
    );
}

#[test]
fn eoa_call_succeeds_with_empty_output_and_zero_execution_gas() {
    let eoa = address!("3000000000000000000000000000000000000000");
    let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN);
    let tx = TxEnv::builder()
        .kind(TxKind::Call(eoa))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let outcome = GuillotineMiniEvm::try_new(ctx)
        .unwrap()
        .transact(tx)
        .unwrap();
    assert!(outcome.result.is_success());
    assert!(outcome.result.output().unwrap().is_empty());
    assert_eq!(outcome.result.gas_used(), 0);
    assert!(outcome.state.is_empty());
}

#[test]
fn log_with_four_topics_and_payload_preserves_all_fields() {
    use revm::primitives::U256;

    // MSTORE(0, 0x11223344); LOG4(offset=28, size=4, t1=1, t2=2, t3=3, t4=4); STOP
    let code = Bytecode::new_raw(Bytes::from_static(&[
        0x63, 0x11, 0x22, 0x33, 0x44, 0x5f, 0x52, // MSTORE(0, 0x11223344)
        0x60, 0x04, // topic4 = 4
        0x60, 0x03, // topic3 = 3
        0x60, 0x02, // topic2 = 2
        0x60, 0x01, // topic1 = 1
        0x60, 0x04, // size = 4
        0x60, 0x1c, // offset = 28
        0xa4, // LOG4
        0x00, // STOP
    ]));
    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db);
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let result = GuillotineMiniEvm::try_new(ctx)
        .unwrap()
        .transact(tx)
        .unwrap()
        .result;
    assert!(result.is_success(), "{result:?}");
    let logs = result.logs();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].address, CONTRACT);
    assert_eq!(logs[0].data.topics().len(), 4);
    for (idx, topic) in logs[0].data.topics().iter().enumerate() {
        assert_eq!(
            topic.as_slice(),
            U256::from((idx + 1) as u64).to_be_bytes::<32>().as_slice()
        );
    }
    assert_eq!(logs[0].data.data.as_ref(), &[0x11, 0x22, 0x33, 0x44]);
}

#[test]
fn transient_storage_is_isolated_across_transactions() {
    use revm::primitives::U256;

    // val = TLOAD(0); TSTORE(0, 0x42); new_val = TLOAD(0);
    // MSTORE(0, val); MSTORE(32, new_val); RETURN(0, 64)
    let code = Bytecode::new_raw(Bytes::from_static(&[
        0x5f, 0x5c, 0x5f, 0x52, // MSTORE(0, TLOAD(0))
        0x60, 0x42, 0x5f, 0x5d, // TSTORE(0, 0x42)
        0x5f, 0x5c, 0x60, 0x20, 0x52, // MSTORE(32, TLOAD(0))
        0x60, 0x40, 0x5f, 0xf3, // RETURN(0, 64)
    ]));
    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db);
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();

    for _ in 0..2 {
        let res = evm.transact(tx.clone()).unwrap().result;
        assert!(res.is_success(), "{res:?}");
        let out = res.output().unwrap();
        assert_eq!(&out[0..32], &[0u8; 32], "TLOAD must start zero on every tx");
        assert_eq!(
            &out[32..64],
            U256::from(0x42).to_be_bytes::<32>().as_slice(),
            "TSTORE must be visible within the same tx"
        );
    }
}

#[test]
fn ffi_set_access_list_storage_keys_handles_null_empty_and_packed_pairs() {
    use guillotine_rs::guillotine_mini::ffi;
    use std::ptr;

    unsafe {
        assert!(!ffi::evm_set_access_list_storage_keys(
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            0
        ));

        let handle = ffi::evm_create(b"Cancun".as_ptr(), 6, 0);
        assert!(!handle.is_null());

        let addr = CONTRACT.0 .0;
        let mut slot = [0u8; 32];
        slot[31] = 0x14;
        assert!(ffi::evm_set_access_list_addresses(handle, addr.as_ptr(), 1));
        assert!(ffi::evm_set_access_list_storage_keys(
            handle,
            addr.as_ptr(),
            slot.as_ptr(),
            1
        ));
        assert!(ffi::evm_set_access_list_storage_keys(
            handle,
            ptr::null(),
            ptr::null(),
            0
        ));
        assert!(ffi::evm_set_access_list_addresses(handle, ptr::null(), 0));
        ffi::evm_destroy(handle);
    }
}

const FIRST_SENDER: Address = address!("a94f5374fce5edbc8e2a8697c15331677e6ebf0b");
const SECOND_SENDER: Address = address!("3000000000000000000000000000000000000000");

/// Replay `(sender, output, execution gas)` cases on one adapter, each against a fresh REVM.
fn assert_sender_calls_match_revm(
    spec: SpecId,
    target: Address,
    code: &[u8],
    cases: impl IntoIterator<Item = (Address, Vec<u8>, u64)>,
) {
    use revm::{primitives::U256, ExecuteEvm, MainBuilder};

    let mut db = InMemoryDB::default();
    db.insert_account_info(
        target,
        AccountInfo::default().with_code(Bytecode::new_raw(Bytes::copy_from_slice(code))),
    );
    for (sender, balance) in [(FIRST_SENDER, 11_u64), (SECOND_SENDER, 22)] {
        let info = AccountInfo {
            balance: U256::from(balance),
            ..Default::default()
        };
        db.insert_account_info(sender, info);
    }
    let ctx = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .modify_block_chained(|block| block.basefee = 0)
            .with_db(db.clone())
    };
    let mut evm = GuillotineMiniEvm::try_new(ctx()).unwrap();

    for (sender, output, gas) in cases {
        let tx = TxEnv::builder()
            .caller(sender)
            .kind(TxKind::Call(target))
            .gas_limit(100_000)
            .gas_price(0)
            .build()
            .unwrap();
        let reference = ctx().build_mainnet().transact(tx.clone()).unwrap().result;
        let actual = evm.transact(tx).unwrap().result;
        assert!(reference.is_success(), "{spec:?} {sender}: {reference:?}");
        assert!(actual.is_success(), "{spec:?} {sender}: {actual:?}");
        assert_eq!(actual.output(), reference.output(), "{spec:?} {sender}");
        assert_eq!(actual.output().unwrap().as_ref(), output.as_slice());
        assert_eq!(actual.gas_used(), gas, "{spec:?} {sender}");
        // The adapter reports execution gas. REVM adds 21,000 intrinsic gas.
        assert_eq!(actual.gas_used() + 21_000, reference.gas_used());
    }
}

#[test]
fn origin_tracks_sender_across_transactions() {
    // Return ORIGIN and CALLER as two words. PUSH1 0 keeps the code valid before Shanghai.
    const CODE: &[u8] = &[
        0x32, 0x60, 0x00, 0x52, 0x33, 0x60, 0x20, 0x52, 0x60, 0x40, 0x60, 0x00, 0xf3,
    ];
    for spec in [
        SpecId::FRONTIER,
        SpecId::ISTANBUL,
        SpecId::BERLIN,
        SpecId::CANCUN,
        SpecId::OSAKA,
    ] {
        let cases = [FIRST_SENDER, SECOND_SENDER, Address::ZERO, FIRST_SENDER]
            .map(|sender| (sender, sender.into_word().as_slice().repeat(2), 28_u64));
        assert_sender_calls_match_revm(spec, CONTRACT, CODE, cases);
    }
}

#[test]
fn sender_balance_gas_matches_revm_before_and_after_berlin() {
    use revm::primitives::U256;

    // CALLER, BALANCE, then return the balance word. Everything except BALANCE costs 17 gas.
    const CODE: &[u8] = &[0x33, 0x31, 0x60, 0x00, 0x52, 0x60, 0x20, 0x60, 0x00, 0xf3];
    for (spec, balance_gas) in [
        (SpecId::ISTANBUL, 700_u64), // EIP-1884 flat cost
        (SpecId::BERLIN, 100),       // EIP-2929 warm sender
        (SpecId::CANCUN, 100),
    ] {
        let cases = [
            (FIRST_SENDER, 11_u64),
            (SECOND_SENDER, 22),
            (Address::ZERO, 0),
            (FIRST_SENDER, 11),
        ]
        .map(|(sender, balance)| {
            let output = U256::from(balance).to_be_bytes::<32>().to_vec();
            (sender, output, 17 + balance_gas)
        });
        assert_sender_calls_match_revm(spec, CONTRACT, CODE, cases);
    }
}

#[test]
fn zero_address_is_warm_for_sender_or_destination_in_berlin() {
    // PUSH1 0, BALANCE, then return the balance word. Everything except BALANCE costs 18 gas.
    const CODE: &[u8] = &[
        0x60, 0x00, 0x31, 0x60, 0x00, 0x52, 0x60, 0x20, 0x60, 0x00, 0xf3,
    ];
    // Use Berlin: from Shanghai, EIP-3651 also warms the default zero coinbase.
    let cases = [
        (FIRST_SENDER, vec![0; 32], 18 + 2_600),
        (Address::ZERO, vec![0; 32], 18 + 100),
        (SECOND_SENDER, vec![0; 32], 18 + 2_600),
    ];
    assert_sender_calls_match_revm(SpecId::BERLIN, CONTRACT, CODE, cases);
    assert_sender_calls_match_revm(
        SpecId::BERLIN,
        Address::ZERO,
        CODE,
        [(FIRST_SENDER, vec![0; 32], 18 + 100)],
    );
}

// Exercise the native start/continue protocol without extending the Rust adapter API.
mod async_frames {
    use guillotine_rs::guillotine_mini::ffi::{self, EvmHandle};

    // AsyncRequest in vendor/guillotine-mini/root_c.zig.
    #[repr(C)]
    struct Request {
        kind: u8,
        address: [u8; 20],
        slot: [u8; 32],
        json_len: u32,
        json_data: [u8; 16_384],
    }

    unsafe extern "C" {
        fn evm_call_ffi(handle: *mut EvmHandle, out: *mut Request) -> bool;
        fn evm_enable_storage_injector(handle: *mut EvmHandle) -> bool;
        fn evm_continue_ffi(
            handle: *mut EvmHandle,
            kind: u8,
            data: *const u8,
            len: usize,
            out: *mut Request,
        ) -> bool;
    }

    struct Instance(*mut EvmHandle);
    impl Drop for Instance {
        fn drop(&mut self) {
            // SAFETY: this instance owns the only handle, and execution has ended.
            unsafe { ffi::evm_destroy(self.0) }
        }
    }

    #[test]
    fn top_level_value_applies_once_and_rolls_back_on_failure() {
        const COMMIT: u8 = 5;
        let spec = b"Cancun";
        for asynchronous in [false, true] {
            for exit in [0xf3, 0xfd, 0xfe] {
                // SAFETY: the fork name lives for the entire call.
                let handle = unsafe { ffi::evm_create(spec.as_ptr(), spec.len(), 0) };
                assert!(!handle.is_null());
                let _instance = Instance(handle);
                let from = [0x11; 20];
                let to = [0x55; 20];
                let word = |n| {
                    let mut bytes = [0u8; 32];
                    bytes[31] = n;
                    bytes
                };
                // SAFETY: the instance owns the live handle, addresses and words
                // have the ABI widths, and request/output remain writable throughout.
                unsafe {
                    assert!(ffi::evm_set_balance(
                        handle,
                        from.as_ptr(),
                        word(20).as_ptr()
                    ));
                    assert!(ffi::evm_set_balance(
                        handle,
                        to.as_ptr(),
                        word(100).as_ptr()
                    ));
                    if asynchronous {
                        assert!(evm_enable_storage_injector(handle));
                    }
                    // Read the recipient and sender again on the same handle, without reset.
                    let success = exit == 0xf3;
                    for (target, value, opcode, expected) in [
                        (to, 7, exit, 107),
                        (to, 0, 0xf3, if success { 107 } else { 100 }),
                        (from, 0, 0xf3, if success { 13 } else { 20 }),
                    ] {
                        let code = [0x47, 0x60, 0, 0x52, 0x60, 32, 0x60, 0, opcode];
                        assert!(ffi::evm_set_bytecode(handle, code.as_ptr(), code.len()));
                        assert!(ffi::evm_set_execution_context(
                            handle,
                            100_000,
                            from.as_ptr(),
                            target.as_ptr(),
                            word(value).as_ptr(),
                            [].as_ptr(),
                            0
                        ));
                        if asynchronous {
                            let mut request = Request {
                                kind: 255,
                                address: [0; 20],
                                slot: [0; 32],
                                json_len: 0,
                                json_data: [0; 16_384],
                            };
                            let ok = evm_call_ffi(handle, &mut request);
                            if opcode == 0xfe {
                                assert!(!ok);
                                assert!(!ffi::evm_has_result(handle));
                                continue;
                            }
                            assert!(ok);
                            assert_eq!(request.kind, COMMIT);
                            assert!(!ffi::evm_has_result(handle));
                            assert!(evm_continue_ffi(
                                handle,
                                COMMIT,
                                [].as_ptr(),
                                0,
                                &mut request
                            ));
                            assert_eq!(request.kind, 0);
                        } else {
                            assert_eq!(ffi::evm_execute(handle), opcode == 0xf3);
                            assert!(ffi::evm_has_result(handle));
                        }
                        assert_eq!(ffi::evm_is_success(handle), opcode == 0xf3);
                        if opcode != 0xfe {
                            let mut output = [0; 32];
                            assert_eq!(ffi::evm_get_output(handle, output.as_mut_ptr(), 32), 32);
                            assert_eq!(output, word(expected));
                        }
                    }
                }
            }
        }
    }

    fn check_completion(inject: bool, exit: u8) {
        const COMMIT: u8 = 5;
        let spec = b"Cancun";
        // SAFETY: the fork name lives for the entire call.
        let handle = unsafe { ffi::evm_create(spec.as_ptr(), spec.len(), 0) };
        assert!(!handle.is_null());
        let _instance = Instance(handle);
        // ORIGIN, MSTORE(0), RETURN or REVERT with one word.
        let word_program = [0x32, 0x60, 0, 0x52, 0x60, 32, 0x60, 0, exit];
        let (program, len, gas): (&[u8], usize, i64) = match exit {
            0 => (&[0], 0, 0), // STOP produces no output and spends no gas.
            _ => (&word_program, 32, 17),
        };
        for sender in [0x11, 0xaa, 0] {
            let mut request = Request {
                kind: u8::MAX,
                address: [0; 20],
                slot: [0; 32],
                json_len: 0,
                json_data: [0; 16_384],
            };
            let from = [sender; 20];
            let to = [0x55; 20];
            let value = [0; 32];
            let mut output = [0; 32];
            // SAFETY: the owned handle is live, inputs have the ABI widths, and both
            // output buffers remain allocated until the last synchronous FFI call returns.
            unsafe {
                ffi::evm_reset(handle);
                if inject {
                    assert!(evm_enable_storage_injector(handle));
                }
                assert!(ffi::evm_set_bytecode(
                    handle,
                    program.as_ptr(),
                    program.len()
                ));
                assert!(ffi::evm_set_execution_context(
                    handle,
                    100_000,
                    from.as_ptr(),
                    to.as_ptr(),
                    value.as_ptr(),
                    [].as_ptr(),
                    0,
                ));
                assert!(evm_call_ffi(handle, &mut request));
                if inject {
                    assert_eq!(request.kind, COMMIT);
                    assert!(!ffi::evm_has_result(handle));
                    assert!(evm_continue_ffi(
                        handle,
                        COMMIT,
                        [].as_ptr(),
                        0,
                        &mut request
                    ));
                }
                assert_eq!(request.kind, 0);
                assert!(ffi::evm_has_result(handle));
                assert_eq!(ffi::evm_is_success(handle), exit != 0xfd);
                assert_eq!(ffi::evm_get_output_len(handle), len);
                assert_eq!(
                    ffi::evm_get_output(handle, output.as_mut_ptr(), output.len()),
                    len
                );
                assert_eq!(ffi::evm_get_gas_used(handle), gas);
                assert_eq!(ffi::evm_get_gas_remaining(handle), 100_000 - gas);
            }
            let mut expected = [0; 32];
            expected[12..].copy_from_slice(&from);
            assert_eq!(output[..len], expected[..len]);
        }
    }

    #[test]
    fn stop_preserves_all_remaining_gas() {
        check_completion(false, 0);
        check_completion(true, 0);
    }

    #[test]
    fn immediate_return() {
        check_completion(false, 0xf3);
    }

    #[test]
    fn immediate_revert() {
        check_completion(false, 0xfd);
    }

    #[test]
    fn return_after_commit() {
        check_completion(true, 0xf3);
    }

    #[test]
    fn revert_after_commit() {
        check_completion(true, 0xfd);
    }
}

#[test]
fn third_party_balance_is_cold_then_warm_without_a_call() {
    use revm::primitives::U256;

    // BALANCE(SECOND_SENDER); POP; BALANCE(SECOND_SENDER); return the second word.
    let mut code = vec![0x73];
    code.extend_from_slice(SECOND_SENDER.as_slice());
    code.extend_from_slice(&[0x31, 0x50, 0x73]);
    code.extend_from_slice(SECOND_SENDER.as_slice());
    code.extend_from_slice(&[0x31, 0x60, 0x00, 0x52, 0x60, 0x20, 0x60, 0x00, 0xf3]);

    // Everything except the two BALANCE reads costs 23 gas.
    for (spec, first, second) in [
        (SpecId::ISTANBUL, 700_u64, 700_u64), // EIP-1884 flat cost
        (SpecId::BERLIN, 2_600, 100),         // EIP-2929 cold, then warm
        (SpecId::CANCUN, 2_600, 100),
    ] {
        let output = U256::from(22).to_be_bytes::<32>().to_vec();
        let cases = [(FIRST_SENDER, output, 23 + first + second)];
        assert_sender_calls_match_revm(spec, CONTRACT, &code, cases);
    }
}

#[test]
fn blockhash_distinguishes_database_errors_from_out_of_window_zero() {
    const FIXTURE: B256 = B256::new([0xab; 32]);
    const BLOCK: u64 = 1_000;

    // return BLOCKHASH(calldata[0..32])
    let code = Bytes::from_static(&[0x5f, 0x35, 0x40, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3]);
    let mut inner = InMemoryDB::default();
    inner.insert_account_info(
        CONTRACT,
        AccountInfo::default().with_code(Bytecode::new_raw(code)),
    );
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .modify_block_chained(|block| block.number = U256::from(BLOCK))
        .with_db(FaultyDb {
            inner,
            fail: FailMode::BlockHash,
            reads: Vec::new(),
        });
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    let query = |height: U256| {
        TxEnv::builder()
            .kind(TxKind::Call(CONTRACT))
            .gas_limit(100_000)
            .data(Bytes::copy_from_slice(&height.to_be_bytes::<32>()))
            .build()
            .unwrap()
    };

    // Both window edges: a fault surfaces, then clearing it recovers the same EVM.
    for height in [BLOCK - 256, BLOCK - 1] {
        evm.ctx.journaled_state.database.fail = FailMode::BlockHash;
        assert_eq!(
            evm.transact(query(U256::from(height))).unwrap_err(),
            EvmAdapterError::Db(TestDbError("block_hash failed")),
            "height {height}"
        );
        let reads = std::mem::take(&mut evm.ctx.journaled_state.database.reads);
        assert_eq!(reads, [height], "one failed read");

        evm.ctx.journaled_state.database.fail = FailMode::None;
        evm.ctx
            .journaled_state
            .database
            .inner
            .cache
            .block_hashes
            .insert(U256::from(height), FIXTURE);
        let result = evm.transact(query(U256::from(height))).unwrap().result;
        assert!(result.is_success(), "{result:?}");
        assert_eq!(result.output().unwrap().as_ref(), FIXTURE.as_slice());
        let reads = std::mem::take(&mut evm.ctx.journaled_state.database.reads);
        assert_eq!(reads, [height], "one successful read after reset");
    }

    // Invalid heights return zero without touching the still-faulty database.
    evm.ctx.journaled_state.database.fail = FailMode::BlockHash;
    for height in [
        U256::ZERO,
        U256::from(BLOCK - 257),
        U256::from(BLOCK),
        U256::from(BLOCK + 1),
        U256::from(u64::MAX),
        // Truncates to an in-window height if cast to u64.
        (U256::from(1) << 64) + U256::from(BLOCK - 1),
        U256::MAX,
    ] {
        let result = evm.transact(query(height)).unwrap().result;
        assert!(result.is_success(), "height {height}: {result:?}");
        assert_eq!(result.output().unwrap().as_ref(), B256::ZERO.as_slice());
        assert!(
            evm.ctx.journaled_state.database.reads.is_empty(),
            "height {height} read the database"
        );
    }
}

/// (fork, SLOAD gas, EXP gas per exponent byte)
const LEGACY_GAS: [(SpecId, u64, u64); 7] = [
    (SpecId::FRONTIER, 50, 10),
    (SpecId::HOMESTEAD, 50, 10),
    (SpecId::TANGERINE, 200, 10),
    (SpecId::SPURIOUS_DRAGON, 200, 50),
    (SpecId::BYZANTIUM, 200, 50),
    (SpecId::PETERSBURG, 200, 50),
    (SpecId::ISTANBUL, 800, 50),
];

#[test]
fn fork_gas_sload_tracks_the_tangerine_and_istanbul_changes() {
    for (spec, sload, _) in LEGACY_GAS {
        // PUSH1 0, SLOAD, STOP
        assert_sender_calls_match_revm(
            spec,
            CONTRACT,
            &[0x60, 0, 0x54, 0],
            [(FIRST_SENDER, vec![], 3 + sload)],
        );
    }
}

#[test]
fn fork_gas_exp_tracks_the_spurious_dragon_change() {
    for (spec, _, per_byte) in LEGACY_GAS {
        for (hi, lo, bytes) in [(0, 0, 0), (0, 1, 1), (0, 255, 1), (1, 0, 2)] {
            // Two pushes cost 6. EXP costs 10 plus a charge for significant bytes.
            let code = [0x61, hi, lo, 0x60, 2, 0x0a, 0];
            assert_sender_calls_match_revm(
                spec,
                CONTRACT,
                &code,
                [(FIRST_SENDER, vec![], 16 + per_byte * bytes)],
            );
        }
    }
}

#[test]
fn osaka_clz_covers_every_output_and_five_gas_cost() {
    for zeros in 0..=256usize {
        let dense = U256::MAX >> zeros;
        let sparse = (U256::from(1) << 255usize) >> zeros;
        for value in [dense, sparse] {
            // PUSH32, CLZ, PUSH0, MSTORE, PUSH1 32, PUSH0, RETURN.
            let mut code = vec![0x7f];
            code.extend_from_slice(&value.to_be_bytes::<32>());
            code.extend_from_slice(&[0x1e, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3]);
            let output = U256::from(zeros).to_be_bytes::<32>().to_vec();
            let gas = 3 + 5 + 2 + 6 + 3 + 2;
            assert_sender_calls_match_revm(
                SpecId::OSAKA,
                CONTRACT,
                &code,
                [(FIRST_SENDER, output, gas)],
            );
        }
    }
}

#[test]
fn clz_is_unavailable_before_osaka() {
    use revm::{ExecuteEvm, MainBuilder};
    let mut db = InMemoryDB::default();
    let code = Bytecode::new_raw(Bytes::from_static(&[0x60, 1, 0x1e, 0x00]));
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(code));
    let ctx = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::PRAGUE)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db.clone())
    };
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let reference = ctx().build_mainnet().transact(tx.clone()).unwrap().result;
    let actual = GuillotineMiniEvm::try_new(ctx())
        .unwrap()
        .transact(tx)
        .unwrap()
        .result;
    assert!(reference.is_halt());
    assert_eq!(actual, reference);
}

/// Compare execution cost and the refund before settlement. These short examples
/// stay below the pre-London refund cap when intrinsic gas is included.
fn check_legacy_storage(spec: SpecId, initial: u8, writes: &[u8], cost: u64, refund: u64) {
    use revm::{context::result::ExecutionResult, ExecuteEvm, MainBuilder};
    let mut db = InMemoryDB::default();
    let code: Vec<u8> = writes
        .iter()
        .flat_map(|&value| [0x60, value, 0x60, 0, 0x55])
        .chain([0])
        .collect();
    db.insert_account_info(
        CONTRACT,
        AccountInfo::default().with_code(Bytecode::new_raw(code.into())),
    );
    db.insert_account_storage(CONTRACT, U256::ZERO, U256::from(initial))
        .unwrap();
    let ctx = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db.clone())
    };
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let reference = ctx().build_mainnet().transact(tx.clone()).unwrap().result;
    let actual = GuillotineMiniEvm::try_new(ctx())
        .unwrap()
        .transact(tx)
        .unwrap()
        .result;
    let total = cost + 6 * writes.len() as u64;
    for (engine, result, gas) in [
        ("REVM", reference, total + 21_000 - refund),
        ("mini", actual, total),
    ] {
        let ExecutionResult::Success {
            gas_used,
            gas_refunded,
            ..
        } = result
        else {
            panic!("{engine} {spec:?}: {result:?}")
        };
        assert_eq!(
            (gas_used, gas_refunded),
            (gas, refund),
            "{engine} {spec:?} {initial} -> {writes:?}"
        );
    }
}

#[test]
fn fork_gas_istanbul_sstore_unchanged_and_dirty() {
    for initial in [0, 1] {
        check_legacy_storage(SpecId::ISTANBUL, initial, &[initial], 800, 0);
    }
    check_legacy_storage(SpecId::ISTANBUL, 0, &[1, 2], 20_800, 0);
    check_legacy_storage(SpecId::ISTANBUL, 1, &[2, 3], 5_800, 0);
}

#[test]
fn fork_gas_istanbul_restore() {
    check_legacy_storage(SpecId::ISTANBUL, 1, &[0, 1], 5_800, 4_200);
    check_legacy_storage(SpecId::ISTANBUL, 0, &[1, 0], 20_800, 19_200);
}

#[test]
fn fork_gas_berlin_restore() {
    check_legacy_storage(SpecId::BERLIN, 1, &[0, 1], 5_100, 2_800);
    check_legacy_storage(SpecId::BERLIN, 0, &[1, 0], 22_200, 19_900);
}

/// The adapter reports execution gas before refunds. Compare against the
/// same transaction in REVM with the intrinsic cost and refund removed.
fn check_beneficiary(spec: SpecId, sent: u64, initial: Option<u64>) {
    use revm::{context::result::ExecutionResult, ExecuteEvm, MainBuilder};
    let mut db = InMemoryDB::default();
    let mut code = vec![0x73];
    code.extend_from_slice(SECOND_SENDER.as_slice());
    code.push(0xff);
    db.insert_account_info(
        CONTRACT,
        AccountInfo::from_balance(U256::from(sent)).with_code(Bytecode::new_raw(code.into())),
    );
    if let Some(balance) = initial {
        db.insert_account_info(
            SECOND_SENDER,
            AccountInfo::from_balance(U256::from(balance)),
        );
    }
    let context = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .modify_block_chained(|block| block.basefee = 0)
            .with_db(db.clone())
    };
    let tx = TxEnv::builder()
        .caller(FIRST_SENDER)
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();
    let expected = context().build_mainnet().transact(tx.clone()).unwrap();
    let mut tx = tx;
    tx.gas_limit -= 21_000;
    let actual = GuillotineMiniEvm::try_new(context())
        .unwrap()
        .transact(tx)
        .unwrap();
    let case = format!("{spec:?}, sent={sent}, initial={initial:?}");
    let ExecutionResult::Success {
        gas_used,
        gas_refunded,
        ..
    } = expected.result
    else {
        panic!("{case}: reference execution failed");
    };
    assert!(actual.result.is_success(), "{case}");
    let before = U256::from(initial.unwrap_or_default());
    let balance = |state: &revm::state::EvmState| {
        state.get(&SECOND_SENDER).map_or(before, |a| a.info.balance)
    };
    assert_eq!(
        balance(&expected.state),
        before + U256::from(sent),
        "{case}"
    );
    assert_eq!(balance(&actual.state), balance(&expected.state), "{case}");
    assert_eq!(
        actual.result.gas_used(),
        gas_used + gas_refunded - 21_000,
        "{case}"
    );
}

#[test]
fn selfdestruct_transfers_to_an_existing_balance() {
    for spec in [
        SpecId::FRONTIER,
        SpecId::TANGERINE,
        SpecId::SPURIOUS_DRAGON,
        SpecId::BERLIN,
        SpecId::LONDON,
        SpecId::SHANGHAI,
        SpecId::CANCUN,
        SpecId::PRAGUE,
    ] {
        for sent in [0, 7] {
            check_beneficiary(spec, sent, Some(11));
        }
    }
}

#[test]
fn selfdestruct_new_account_cost_starts_with_tangerine() {
    for sent in [7, 0] {
        for initial in [None, Some(0)] {
            check_beneficiary(SpecId::HOMESTEAD, sent, initial);
            check_beneficiary(SpecId::TANGERINE, sent, initial);
        }
    }
}

#[test]
fn selfdestruct_empty_beneficiary_cost_requires_value_from_spurious_dragon() {
    for spec in [SpecId::SPURIOUS_DRAGON, SpecId::BERLIN, SpecId::CANCUN] {
        for sent in [0, 7] {
            for initial in [None, Some(0)] {
                check_beneficiary(spec, sent, initial);
            }
        }
    }
}

/// A balance of zero alone cannot tell a database to remove code and storage.
fn check_deletion(spec: SpecId, initial: u64, beneficiary: Address) {
    use revm::{Database, DatabaseCommit, ExecuteEvm, MainBuilder};
    let mut db = InMemoryDB::default();
    let mut code = vec![0x73];
    code.extend_from_slice(beneficiary.as_slice());
    code.push(0xff);
    db.insert_account_info(
        CONTRACT,
        AccountInfo {
            nonce: 3,
            balance: U256::from(initial),
            ..Default::default()
        }
        .with_code(Bytecode::new_raw(code.into())),
    );
    let slot = U256::from(9001);
    db.insert_account_storage(CONTRACT, slot, U256::from(42))
        .unwrap();
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = spec)
        .modify_block_chained(|b| b.basefee = 0)
        .with_db(db.clone());
    let tx = TxEnv::builder()
        .caller(FIRST_SENDER)
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();
    let expected = ctx.clone().build_mainnet().transact(tx.clone()).unwrap();
    let mut adapter = GuillotineMiniEvm::try_new(ctx).unwrap();
    let actual = adapter.transact(tx).unwrap();
    let case = format!("{spec:?}, balance={initial}, beneficiary={beneficiary}");
    assert!(
        expected.result.is_success() && actual.result.is_success(),
        "{case}"
    );
    assert_eq!(
        expected.state[&CONTRACT].is_selfdestructed(),
        spec < SpecId::CANCUN
    );
    let actual_db = &mut adapter.ctx.journaled_state.database;
    actual_db.commit(actual.state);
    db.commit(expected.state);
    assert_eq!(
        actual_db.basic(CONTRACT).unwrap(),
        db.basic(CONTRACT).unwrap(),
        "{case}"
    );
    assert_eq!(
        actual_db.storage(CONTRACT, slot).unwrap(),
        db.storage(CONTRACT, slot).unwrap(),
        "{case}"
    );
}

#[test]
fn deletion_after_commit_even_if_the_balance_was_zero() {
    for spec in [
        SpecId::FRONTIER,
        SpecId::SPURIOUS_DRAGON,
        SpecId::BERLIN,
        SpecId::LONDON,
        SpecId::SHANGHAI,
    ] {
        check_deletion(spec, 0, SECOND_SENDER);
    }
}

#[test]
fn deletion_after_commit_when_paying_another_account() {
    for spec in [SpecId::HOMESTEAD, SpecId::TANGERINE, SpecId::SHANGHAI] {
        check_deletion(spec, 7, SECOND_SENDER);
    }
}

#[test]
fn deletion_after_commit_when_paying_self() {
    check_deletion(SpecId::SHANGHAI, 7, CONTRACT);
}

#[test]
fn deletion_after_commit_spares_preexisting_contracts_from_cancun() {
    for spec in [SpecId::CANCUN, SpecId::PRAGUE] {
        for initial in [0, 7] {
            for beneficiary in [CONTRACT, SECOND_SENDER] {
                check_deletion(spec, initial, beneficiary);
            }
        }
    }
}

mod completion_reason {
    use super::*;
    use revm::{
        context::result::{ExecutionResult, SuccessReason},
        ExecuteEvm, MainBuilder,
    };

    fn compare(addr: Address, code: &[u8], reason: SuccessReason) {
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            addr,
            AccountInfo::default().with_code(Bytecode::new_raw(Bytes::copy_from_slice(code))),
        );
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .with_db(db);
        let tx = TxEnv::builder()
            .caller(FIRST_SENDER)
            .kind(TxKind::Call(addr))
            .gas_limit(100_000)
            .build()
            .unwrap();
        let expected = ctx.clone().build_mainnet().transact(tx.clone()).unwrap();
        let actual = GuillotineMiniEvm::try_new(ctx)
            .unwrap()
            .transact(tx)
            .unwrap();
        let ExecutionResult::Success {
            reason: reference,
            output,
            ..
        } = expected.result
        else {
            panic!("reference failed")
        };
        assert_eq!(reference, reason);
        let ExecutionResult::Success {
            reason: observed,
            output: bytes,
            ..
        } = actual.result
        else {
            panic!("adapter failed")
        };
        assert_eq!(bytes.data(), output.data());
        assert_eq!(observed, reference, "program {code:02x?}");
    }

    #[test]
    fn explicit_stop() {
        compare(CONTRACT, &[0x00], SuccessReason::Stop);
    }
    #[test]
    fn empty_code() {
        compare(CONTRACT, &[], SuccessReason::Stop);
    }
    #[test]
    fn falls_off_end() {
        compare(CONTRACT, &[0x60, 0xf3], SuccessReason::Stop);
    }
    #[test]
    fn incomplete_push() {
        compare(CONTRACT, &[0x7f, 0xff], SuccessReason::Stop);
    }
    #[test]
    fn dead_return() {
        compare(CONTRACT, &[0x00, 0xf3], SuccessReason::Stop);
    }
    #[test]
    fn jump_over_stop() {
        compare(
            CONTRACT,
            &[0x60, 4, 0x56, 0x00, 0x5b, 0x5f, 0x5f, 0xf3],
            SuccessReason::Return,
        );
    }
    #[test]
    fn empty_return() {
        compare(CONTRACT, &[0x5f, 0x5f, 0xf3], SuccessReason::Return);
    }
    #[test]
    fn return_before_stop() {
        compare(CONTRACT, &[0x60, 1, 0x5f, 0xf3, 0], SuccessReason::Return);
    }
    #[test]
    fn destruct_to_caller() {
        compare(CONTRACT, &[0x33, 0xff], SuccessReason::SelfDestruct);
    }
    #[test]
    fn destruct_to_self() {
        compare(CONTRACT, &[0x30, 0xff, 0], SuccessReason::SelfDestruct);
    }
    #[test]
    fn identity_precompile() {
        compare(
            address!("0000000000000000000000000000000000000004"),
            &[],
            SuccessReason::Return,
        );
    }
}

mod padded_reads {
    use super::*;
    use revm::{primitives::U256, ExecuteEvm, MainBuilder};

    const INPUT: &[u8] = b"xyz";
    const LOAD: u8 = 0x35;
    const DATA: u8 = 0x37;
    const CODE: u8 = 0x39;

    fn check(op: u8, src: U256, dst: U256, len: u8) {
        let mut code = Vec::new();
        let mut expected = [0u8; 32];
        if op == LOAD {
            code.push(0x7f);
            code.extend_from_slice(&src.to_be_bytes::<32>());
            code.extend_from_slice(&[LOAD, 0x5f, 0x52]);
        } else {
            // Dirty memory makes zero filling observable even with no source bytes.
            expected.fill(0xa5);
            code.push(0x7f);
            code.extend_from_slice(&expected);
            code.extend_from_slice(&[0x5f, 0x52, 0x60, len, 0x7f]);
            code.extend_from_slice(&src.to_be_bytes::<32>());
            code.push(0x7f);
            code.extend_from_slice(&dst.to_be_bytes::<32>());
            code.push(op);
        }
        code.extend_from_slice(&[0x60, 32, 0x5f, 0xf3]);
        let source = if op == CODE { &code[..] } else { INPUT };
        for i in 0..usize::from(len) {
            expected[dst.to::<usize>() + i] = usize::try_from(src)
                .ok()
                .and_then(|n| n.checked_add(i))
                .and_then(|n| source.get(n))
                .copied()
                .unwrap_or(0);
        }
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            CONTRACT,
            AccountInfo::default().with_code(Bytecode::new_raw(code.into())),
        );
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .with_db(db);
        let tx = TxEnv::builder()
            .caller(FIRST_SENDER)
            .kind(TxKind::Call(CONTRACT))
            .gas_limit(100_000)
            .data(Bytes::from_static(INPUT))
            .build()
            .unwrap();
        let reference = ctx
            .clone()
            .build_mainnet()
            .transact(tx.clone())
            .unwrap()
            .result;
        let actual = GuillotineMiniEvm::try_new(ctx)
            .unwrap()
            .transact(tx)
            .unwrap()
            .result;
        assert!(reference.is_success(), "{reference:?}");
        assert_eq!(reference.output().unwrap().as_ref(), expected);
        assert!(actual.is_success(), "{actual:?}");
        assert_eq!(actual.output(), reference.output());
        assert_eq!(
            actual.gas_used() + 21_000 + 16 * INPUT.len() as u64,
            reference.gas_used()
        );
    }

    #[test]
    fn load_final_input_byte() {
        check(LOAD, U256::from(2), U256::ZERO, 32);
    }
    #[test]
    fn load_at_last_u32() {
        check(LOAD, U256::from(u32::MAX), U256::ZERO, 32);
    }
    #[test]
    fn load_crossing_word_boundary() {
        check(LOAD, U256::from(u32::MAX - 30), U256::ZERO, 32);
    }
    #[test]
    fn load_maximal_offset() {
        check(LOAD, U256::MAX, U256::ZERO, 32);
    }
    #[test]
    fn calldata_ends_mid_copy() {
        check(DATA, U256::from(1), U256::from(5), 7);
    }
    #[test]
    fn code_ends_mid_copy() {
        check(CODE, U256::from(107), U256::from(5), 7);
    }
    #[test]
    fn calldata_copy_crosses_last_u32() {
        check(DATA, U256::from(u32::MAX - 1), U256::from(2), 4);
    }
    #[test]
    fn code_copy_crosses_last_u32() {
        check(CODE, U256::from(u32::MAX), U256::from(1), 4);
    }
    #[test]
    fn calldata_copy_full_word_offset() {
        check(DATA, U256::MAX, U256::ZERO, 32);
    }
    #[test]
    fn code_copy_full_word_offset() {
        check(CODE, U256::MAX, U256::ZERO, 32);
    }
    #[test]
    fn empty_calldata_ignores_destination() {
        check(DATA, U256::ZERO, U256::MAX, 0);
    }
    #[test]
    fn empty_code_ignores_source() {
        check(CODE, U256::MAX, U256::ZERO, 0);
    }
    #[test]
    fn empty_calldata_no_expansion_cost() {
        check(DATA, U256::ZERO, U256::from(96), 0);
    }
    #[test]
    fn empty_code_no_expansion_cost() {
        check(CODE, U256::ZERO, U256::from(96), 0);
    }
}

mod creation_transaction {
    use super::*;
    use revm::{
        context::result::{ExecutionResult, Output, ResultAndState},
        database_interface::DatabaseCommit,
        primitives::U256,
        ExecuteEvm, MainBuilder,
    };

    const OWNER: Address = address!("9811223344556677889900112233445566778899");
    // Deploy a contract that returns the word 42.
    const INIT: &[u8] = &[
        0x67, 0x60, 42, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3, 0x5f, 0x52, 0x60, 8, 0x60, 24, 0xf3,
    ];

    fn database(nonce: u64) -> InMemoryDB {
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            OWNER,
            AccountInfo {
                nonce,
                balance: U256::from(100),
                ..Default::default()
            },
        );
        db
    }

    fn transaction(init: &[u8], nonce: u64) -> TxEnv {
        TxEnv::builder()
            .caller(OWNER)
            .kind(TxKind::Create)
            .nonce(nonce)
            .gas_limit(1_000_000)
            .gas_price(0)
            .value(U256::from(7))
            .data(Bytes::copy_from_slice(init))
            .build()
            .unwrap()
    }

    fn compare(db: InMemoryDB, tx: TxEnv) -> ResultAndState {
        let make = || {
            Context::mainnet()
                .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
                .modify_block_chained(|block| block.basefee = 0)
                .with_db(db.clone())
        };
        let reference = make().build_mainnet().transact(tx.clone()).unwrap();
        let got = GuillotineMiniEvm::try_new(make())
            .unwrap()
            .transact(tx.clone())
            .unwrap();
        assert_eq!(got.result.is_success(), reference.result.is_success());
        assert_eq!(got.result.output(), reference.result.output());
        assert_eq!(got.result.logs(), reference.result.logs());
        if let ExecutionResult::Success { output, reason, .. } = &reference.result {
            let ExecutionResult::Success {
                output: actual,
                reason: why,
                ..
            } = &got.result
            else {
                unreachable!()
            };
            assert_eq!((actual, why), (output, reason));
            let intrinsic = 53_000
                + tx.data
                    .iter()
                    .map(|b| if *b == 0 { 4 } else { 16 })
                    .sum::<u64>()
                + 2 * (tx.data.len() as u64).div_ceil(32);
            assert_eq!(
                got.result.gas_used(),
                reference.result.gas_used() - intrinsic
            );
        }
        for address in [OWNER, OWNER.create(tx.nonce)] {
            let metadata = |out: &ResultAndState| {
                // REVM also returns read-only cache entries on revert.
                // Compare only writes a database commit will apply.
                out.state.get(&address).filter(|a| a.is_touched()).map(|a| {
                    (
                        a.info.nonce,
                        a.info.balance,
                        a.info.code_hash,
                        a.is_created(),
                        a.is_selfdestructed(),
                    )
                })
            };
            assert_eq!(metadata(&got), metadata(&reference), "{address}");
        }
        assert!(!got.state.contains_key(&Address::ZERO));
        got
    }

    #[test]
    fn commits_runtime_and_calls_it_on_the_same_handle() {
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .with_db(database(0));
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        let deployment = evm.transact(transaction(INIT, 0)).unwrap();
        let address = OWNER.create(0);
        let ExecutionResult::Success {
            output: Output::Create(runtime, Some(created)),
            ..
        } = &deployment.result
        else {
            panic!("missing deployment: {:?}", deployment.result)
        };
        assert_eq!(*created, address);
        assert_eq!(runtime.as_ref(), &INIT[1..9]);
        evm.ctx.journaled_state.database.commit(deployment.state);
        let call = TxEnv::builder()
            .caller(OWNER)
            .kind(TxKind::Call(address))
            .gas_limit(100_000)
            .gas_price(0)
            .nonce(1)
            .build()
            .unwrap();
        let result = evm.transact(call).unwrap().result;
        assert_eq!(
            U256::from_be_slice(result.output().unwrap()),
            U256::from(42)
        );
    }

    #[test]
    fn nonce_boundaries_derive_the_same_address_and_charge_code_deposit() {
        for nonce in [0, 1, 127, 128, 255, 256, 65535, 65536, u64::MAX - 1] {
            compare(database(nonce), transaction(INIT, nonce));
        }
    }

    #[test]
    fn empty_init_still_creates_an_account() {
        compare(database(0), transaction(&[], 0));
    }

    #[test]
    fn constructor_sees_no_calldata_and_logs_from_the_new_address() {
        // Log the size of the constructor's calldata, then return the current address.
        compare(
            database(0),
            transaction(
                &[
                    0x36, 0x5f, 0x52, 0x60, 32, 0x5f, 0xa0, 0x30, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3,
                ],
                0,
            ),
        );
    }

    #[test]
    fn constructor_storage_belongs_to_the_new_address() {
        let got = compare(database(1), transaction(&[0x60, 42, 0x5f, 0x55, 0], 1));
        let slot = &got.state[&OWNER.create(1)].storage[&U256::ZERO];
        assert_eq!(slot.present_value, U256::from(42));
        assert!(slot.original_value.is_zero());
    }

    #[test]
    fn deployment_preserves_prefunding_and_adds_the_endowment_once() {
        let mut db = database(1);
        db.insert_account_info(OWNER.create(1), AccountInfo::from_balance(U256::from(12)));
        let got = compare(db, transaction(INIT, 1));
        assert_eq!(got.state[&OWNER.create(1)].info.balance, U256::from(19));
    }

    #[test]
    fn reverted_constructor_keeps_only_the_sender_nonce_and_revert_data() {
        let got = compare(
            database(0),
            transaction(
                &[
                    0x60, 42, 0x5f, 0x55, 0x5f, 0x5f, 0xa0, 0x60, 7, 0x5f, 0x53, 0x60, 1, 0x5f,
                    0xfd,
                ],
                0,
            ),
        );
        assert_eq!(got.result.output().unwrap().as_ref(), &[7]);
        assert!(got.result.logs().is_empty());
        assert_eq!(got.state.len(), 1);
    }

    #[test]
    fn collision_does_not_replace_an_existing_account() {
        let mut db = database(0);
        db.insert_account_info(
            OWNER.create(0),
            AccountInfo {
                nonce: 1,
                ..Default::default()
            },
        );
        let got = GuillotineMiniEvm::try_new(Context::mainnet().with_db(db))
            .unwrap()
            .transact(transaction(INIT, 0))
            .unwrap();
        assert!(!got.result.is_success());
        assert_eq!(got.state.len(), 1);
        assert_eq!(got.state[&OWNER].info.nonce, 1);
        assert_eq!(got.state[&OWNER].info.balance, U256::from(100));
    }

    #[test]
    fn rejects_reserved_runtime_and_keeps_the_sender_nonce() {
        let got = GuillotineMiniEvm::try_new(Context::mainnet().with_db(database(0)))
            .unwrap()
            .transact(transaction(
                &[0x60, 0xef, 0x5f, 0x53, 0x60, 1, 0x5f, 0xf3],
                0,
            ))
            .unwrap();
        assert!(!got.result.is_success());
        assert_eq!(got.state.len(), 1);
        assert_eq!(got.state[&OWNER].info.nonce, 1);
    }

    #[test]
    fn invalid_prestate_never_deploys_and_does_not_poison_a_retry() {
        let mut evm = GuillotineMiniEvm::try_new(Context::mainnet().with_db(database(0))).unwrap();
        let mut unfunded = transaction(INIT, 0);
        unfunded.value = U256::from(101);
        assert!(evm.transact(unfunded).is_err());
        assert!(evm.transact(transaction(INIT, 1)).is_err());
        assert!(evm
            .transact(transaction(INIT, 0))
            .unwrap()
            .result
            .is_success());
    }

    fn execute(spec: SpecId, nonce: u64, init: &[u8]) -> ResultAndState {
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .with_db(database(nonce));
        GuillotineMiniEvm::try_new(ctx)
            .unwrap()
            .transact(transaction(init, nonce))
            .unwrap()
    }

    #[test]
    fn sender_nonce_overflow_is_rejected() {
        let ctx = Context::mainnet().with_db(database(u64::MAX));
        let mut tx = transaction(INIT, 0);
        tx.nonce = u64::MAX;
        assert!(GuillotineMiniEvm::try_new(ctx)
            .unwrap()
            .transact(tx)
            .is_err());
    }

    #[test]
    fn disabled_nonce_check_still_derives_from_database() {
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.disable_nonce_check = true)
            .with_db(database(7));
        let got = GuillotineMiniEvm::try_new(ctx)
            .unwrap()
            .transact(transaction(INIT, 0))
            .unwrap();
        assert!(got.state[&OWNER.create(7)].is_created());
        assert_eq!(got.state[&OWNER].info.nonce, 8);
    }

    #[test]
    fn repeated_deployments_spend_a_nonce_per_commit() {
        let ctx = Context::mainnet().with_db(database(0));
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        for n in 0..3 {
            let got = evm.transact(transaction(INIT, n)).unwrap();
            assert_eq!(got.state[&OWNER].info.nonce, n + 1);
            assert_eq!(
                got.state[&OWNER].info.balance,
                U256::from(100 - 7 * (n + 1))
            );
            assert!(got.state[&OWNER.create(n)].is_created());
            evm.ctx.journaled_state.database.commit(got.state);
        }
    }

    #[test]
    fn created_contract_nonce_tracks_spurious_dragon() {
        for (spec, nonce) in [(SpecId::TANGERINE, 0), (SpecId::SPURIOUS_DRAGON, 1)] {
            let got = execute(spec, 0, &[0]);
            assert!(got.state[&OWNER.create(0)].is_created());
            assert_eq!(got.state[&OWNER.create(0)].info.nonce, nonce);
        }
    }

    #[test]
    fn pre_london_deposit_accepts_legacy_prefix() {
        let got = execute(
            SpecId::BERLIN,
            0,
            &[0x60, 0xef, 0x60, 0, 0x53, 0x60, 1, 0x60, 0, 0xf3],
        );
        assert_eq!(got.result.output().unwrap().as_ref(), &[0xef]);
        assert!(got.state[&OWNER.create(0)].is_created());
    }

    #[test]
    fn insufficient_code_deposit_discards_the_transfer() {
        let mut tx = transaction(INIT, 0);
        tx.gas_limit = 100;
        let got = GuillotineMiniEvm::try_new(Context::mainnet().with_db(database(0)))
            .unwrap()
            .transact(tx)
            .unwrap();
        assert!(!got.result.is_success());
        assert_eq!(got.result.gas_used(), 100);
        assert_eq!(got.state.len(), 1);
        assert_eq!(got.state[&OWNER].info.balance, U256::from(100));
    }

    #[test]
    fn shanghai_checks_exact_init_size_before_execution() {
        let mut evm = GuillotineMiniEvm::try_new(
            Context::mainnet()
                .modify_cfg_chained(|cfg| cfg.spec = SpecId::SHANGHAI)
                .with_db(database(0)),
        )
        .unwrap();
        assert!(evm.transact(transaction(&vec![0; 49153], 0)).is_err());
        assert!(evm
            .transact(transaction(&vec![0; 49152], 0))
            .unwrap()
            .result
            .is_success());
        assert!(execute(SpecId::MERGE, 0, &vec![0; 49153])
            .result
            .is_success());
    }

    #[test]
    fn constructor_can_create_a_child() {
        let got = execute(SpecId::CANCUN, 3, &[0x5f, 0x5f, 0x5f, 0xf0, 0x50, 0]);
        let parent = OWNER.create(3);
        assert_eq!(got.state[&parent].info.nonce, 2);
        assert!(got.state[&parent.create(1)].is_created());
    }

    #[test]
    fn constructor_selfdestruct_pays_back_the_sender_without_a_deposit() {
        let got = execute(SpecId::CANCUN, 0, &[0x33, 0xff]);
        assert!(got.result.is_success());
        assert_eq!(got.state[&OWNER].info.balance, U256::from(100));
        assert_eq!(got.state[&OWNER].info.nonce, 1);
        assert!(!got.state.contains_key(&OWNER.create(0)));
    }

    #[test]
    fn reset_after_revert_clears_output_and_only_retains_committed_nonce() {
        let ctx = Context::mainnet().with_db(database(0));
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        let failed = evm
            .transact(transaction(&[0x60, 1, 0x5f, 0xfd], 0))
            .unwrap();
        assert!(!failed.result.is_success());
        evm.ctx.journaled_state.database.commit(failed.state);
        let retry = evm.transact(transaction(INIT, 1)).unwrap();
        assert_eq!(retry.result.output().unwrap().as_ref(), &INIT[1..9]);
        assert!(retry.state[&OWNER.create(1)].is_created());
    }
}

mod transaction_accounting {
    use super::*;
    use revm::{
        context::result::{ExecutionResult, ResultAndState},
        database_interface::DatabaseCommit,
        primitives::U256,
        ExecuteEvm, MainBuilder,
    };
    const OWNER: Address = address!("7811223344556677889900112233445566778899");
    const MINER: Address = address!("7777777777777777777777777777777777777777");

    fn database(code: &[u8]) -> InMemoryDB {
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            OWNER,
            AccountInfo {
                balance: U256::from(10_000_000),
                nonce: 3,
                ..Default::default()
            },
        );
        db.insert_account_info(
            CONTRACT,
            AccountInfo {
                balance: U256::from(21),
                ..Default::default()
            }
            .with_code(Bytecode::new_legacy(Bytes::copy_from_slice(code))),
        );
        db
    }
    fn call() -> TxEnv {
        TxEnv::builder()
            .caller(OWNER)
            .kind(TxKind::Call(CONTRACT))
            .gas_limit(100_000)
            .gas_price(11)
            .nonce(3)
            .value(U256::from(44))
            .build()
            .unwrap()
    }
    fn compare(db: InMemoryDB, tx: TxEnv, spec: SpecId, miner: Address) -> ResultAndState {
        let destination = match tx.kind {
            TxKind::Call(addr) => addr,
            TxKind::Create => OWNER.create(3),
        };
        let make = || {
            Context::mainnet()
                .modify_cfg_chained(|cfg| cfg.spec = spec)
                .modify_block_chained(|b| {
                    b.basefee = if spec >= SpecId::LONDON { 7 } else { 0 };
                    b.beneficiary = miner;
                })
                .with_db(db.clone())
        };
        let expected = make().build_mainnet().transact(tx.clone()).unwrap();
        let actual = GuillotineMiniEvm::try_new(make())
            .unwrap()
            .transact_with_accounting(tx)
            .unwrap();
        assert_eq!(actual.result, expected.result);
        for addr in [OWNER, miner, CONTRACT, OWNER.create(3), destination] {
            let snapshot = |r: &ResultAndState| {
                r.state.get(&addr).filter(|a| a.is_touched()).map(|a| {
                    (
                        a.info.nonce,
                        a.info.balance,
                        a.info.code_hash,
                        a.is_created(),
                        a.is_selfdestructed(),
                    )
                })
            };
            assert_eq!(snapshot(&actual), snapshot(&expected), "{addr}");
        }
        actual
    }

    #[test]
    fn zero_value_touch_keeps_existing_destination() {
        let tx = TxEnv {
            value: U256::ZERO,
            ..call()
        };
        let got = compare(database(&[0]), tx, SpecId::PRAGUE, MINER);
        assert!(got.state[&CONTRACT].is_touched());
        assert_eq!(got.state[&CONTRACT].info.balance, U256::from(21));
    }

    #[test]
    fn zero_value_touch_does_not_survive_revert() {
        let tx = TxEnv {
            value: U256::ZERO,
            ..call()
        };
        let got = compare(database(&[0x5f, 0x5f, 0xfd]), tx, SpecId::PRAGUE, MINER);
        assert!(!got.state.contains_key(&CONTRACT));
    }

    #[test]
    fn zero_value_touch_preserves_prepaid_self_call() {
        let tx = TxEnv {
            value: U256::ZERO,
            kind: TxKind::Call(OWNER),
            ..call()
        };
        compare(database(&[0]), tx, SpecId::PRAGUE, MINER);
    }

    mod identity_calls {
        use super::*;

        fn check(input: &[u8], budget: u64, stored: bool) -> ExecutionResult {
            let mut db = database(&[]);
            let target = Address::with_last_byte(4);
            if stored {
                db.insert_account_info(
                    target,
                    AccountInfo {
                        balance: U256::from(13),
                        nonce: 1,
                        ..Default::default()
                    }
                    .with_code(Bytecode::new_legacy(Bytes::from_static(&[0xfe]))),
                );
            }
            let mut tx = call();
            tx.kind = TxKind::Call(target);
            tx.data = Bytes::copy_from_slice(input);
            tx.gas_limit =
                revm::handler::validation::validate_initial_tx_gas(&tx, SpecId::CANCUN, false)
                    .unwrap()
                    .initial_gas
                    + budget;
            compare(db, tx, SpecId::CANCUN, MINER).result
        }

        #[test]
        fn generated_payloads_at_charge_boundary() {
            // Also run in the standalone archive consumer with only REVM and this crate.
            for len in 0usize..=512 {
                let input: Vec<_> = (0..len).map(|i| (i * 73 + len) as u8).collect();
                let cost = 15 + 3 * len.div_ceil(32) as u64;
                for stored in [false, true] {
                    let budget = cost - 1 + ((len as u64 + u64::from(stored)) % 3);
                    let result = check(&input, budget, stored);
                    if budget < cost {
                        assert!(result.is_halt());
                    } else {
                        assert_eq!(result.output().unwrap().as_ref(), input);
                    }
                }
            }
        }

        #[test]
        fn insufficient_budget_rolls_back_value() {
            for len in [0usize, 1, 31, 32, 33, 64, 65] {
                let cost = 15 + 3 * len.div_ceil(32) as u64;
                for budget in [0, cost - 1] {
                    assert!(check(&vec![0xa5; len], budget, false).is_halt());
                }
            }
        }

        #[test]
        fn boundary_preserves_output_and_fees() {
            for len in [0usize, 1, 31, 32, 33, 64, 65] {
                let cost = 15 + 3 * len.div_ceil(32) as u64;
                for budget in [cost, cost + 1] {
                    assert_eq!(
                        check(&vec![0xa5; len], budget, false)
                            .output()
                            .unwrap()
                            .as_ref(),
                        vec![0xa5; len]
                    );
                }
            }
        }

        #[test]
        fn native_call_takes_precedence_over_stored_code() {
            assert_eq!(
                check(&[0xa5; 33], 21, true).output().unwrap().as_ref(),
                [0xa5; 33]
            );
            assert!(check(&[0xa5; 33], 20, true).is_halt());
        }
    }

    mod delegated_destination {
        use super::*;
        use revm::context::result::EVMError;
        use revm::context_interface::transaction::{AccessList, AccessListItem};

        const SOURCE: Address = address!("5656565656565656565656565656565656565656");

        fn fixture(target: Address) -> InMemoryDB {
            let mut db = database(&[]);
            db.insert_account_info(
                CONTRACT,
                AccountInfo::from_balance(U256::from(21)).with_code(Bytecode::new_eip7702(target)),
            );
            db
        }

        fn delegated(code: &[u8]) -> InMemoryDB {
            let mut db = fixture(SOURCE);
            db.insert_account_info(
                SOURCE,
                AccountInfo::from_balance(U256::from(900))
                    .with_code(Bytecode::new_legacy(Bytes::copy_from_slice(code))),
            );
            db
        }

        fn word(init: &[u8]) -> Vec<u8> {
            let mut code = init.to_vec();
            code.extend_from_slice(&[0x5f, 0x52, 0x60, 32, 0x5f, 0xf3]);
            code
        }

        fn run(code: &[u8]) -> ResultAndState {
            compare(delegated(code), call(), SpecId::PRAGUE, MINER)
        }

        fn output(got: &ResultAndState) -> U256 {
            U256::from_be_slice(got.result.output().unwrap())
        }

        fn balance_program() -> Vec<u8> {
            let mut code = vec![0x73];
            code.extend_from_slice(SOURCE.as_slice());
            code.push(0x31);
            word(&code)
        }

        #[test]
        fn address_is_destination() {
            assert_eq!(
                output(&run(&word(&[0x30]))),
                U256::from_be_slice(CONTRACT.as_slice())
            );
        }

        #[test]
        fn caller_remains_sender() {
            assert_eq!(
                output(&run(&word(&[0x33]))),
                U256::from_be_slice(OWNER.as_slice())
            );
        }

        #[test]
        fn value_only_moves_to_destination() {
            let got = run(&word(&[0x47]));
            assert_eq!(output(&got), U256::from(65));
            assert!(!got.state.contains_key(&SOURCE));
        }

        #[test]
        fn store_and_log_belong_to_destination() {
            let got = run(&[0x60, 42, 0x5f, 0x55, 0x5f, 0x5f, 0xa0, 0]);
            assert_eq!(
                got.state[&CONTRACT].storage[&U256::ZERO].present_value,
                U256::from(42)
            );
            assert_eq!(got.result.logs()[0].address, CONTRACT);
            assert!(!got.state.contains_key(&SOURCE));
        }

        #[test]
        fn load_uses_destination_storage() {
            let mut db = delegated(&word(&[0x60, 42, 0x54]));
            db.insert_account_storage(CONTRACT, U256::from(42), U256::from(37))
                .unwrap();
            db.insert_account_storage(SOURCE, U256::from(42), U256::from(99))
                .unwrap();
            assert_eq!(
                output(&compare(db, call(), SpecId::PRAGUE, MINER)),
                U256::from(37)
            );
        }

        #[test]
        fn running_and_stored_code_are_distinct() {
            let code = word(&[0x38, 0x30, 0x3b, 0x01]);
            assert_eq!(output(&run(&code)), U256::from(code.len() + 23));
        }

        #[test]
        fn source_is_warm_without_access_list_fee() {
            assert_eq!(output(&run(&balance_program())), U256::from(900));
        }

        #[test]
        fn explicit_access_list_still_pays_once() {
            let tx = TxEnv {
                tx_type: 1,
                access_list: AccessList(vec![AccessListItem {
                    address: SOURCE,
                    storage_keys: vec![],
                }]),
                ..call()
            };
            let got = compare(delegated(&balance_program()), tx, SpecId::PRAGUE, MINER);
            assert_eq!(
                got.result.gas_used(),
                run(&balance_program()).result.gas_used() + 2400
            );
        }

        #[test]
        fn delegated_revert_discards_transfer_and_store() {
            let got = run(&[
                0x60, 42, 0x5f, 0x55, 0x60, 7, 0x5f, 0x53, 0x60, 1, 0x5f, 0xfd,
            ]);
            assert!(
                matches!(got.result, ExecutionResult::Revert{output,..} if output.as_ref()==[7])
            );
            assert!(!got.state.contains_key(&CONTRACT));
        }

        #[test]
        fn absent_source_executes_empty_code() {
            let got = compare(fixture(SOURCE), call(), SpecId::PRAGUE, MINER);
            assert!(got.result.is_success());
        }

        #[test]
        fn precompile_source_does_not_dispatch_precompile() {
            let mut tx = call();
            tx.data = Bytes::from_static(&[1, 2, 3]);
            let got = compare(
                fixture(Address::with_last_byte(4)),
                tx,
                SpecId::PRAGUE,
                MINER,
            );
            assert!(got.result.output().unwrap().is_empty());
        }

        #[test]
        fn second_marker_is_not_followed() {
            let mut db = fixture(SOURCE);
            db.insert_account_info(
                SOURCE,
                AccountInfo::default().with_code(Bytecode::new_eip7702(MINER)),
            );
            db.insert_account_info(
                MINER,
                AccountInfo::default().with_code(Bytecode::new_legacy(Bytes::from_static(&[0]))),
            );
            assert!(compare(db, call(), SpecId::PRAGUE, MINER).result.is_halt());
        }

        #[test]
        fn database_failure_then_retry_on_same_handle() {
            let ctx = Context::mainnet()
                .modify_cfg_chained(|c| c.spec = SpecId::PRAGUE)
                .with_db(FaultyDb {
                    inner: delegated(&word(&[0x34])),
                    fail: FailMode::Basic(SOURCE),
                    reads: vec![],
                });
            let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
            assert_eq!(
                evm.transact_with_accounting(call()).unwrap_err(),
                EVMError::Database(TestDbError("basic failed"))
            );
            evm.ctx.journaled_state.database.fail = FailMode::None;
            assert_eq!(
                output(&evm.transact_with_accounting(call()).unwrap()),
                U256::from(44)
            );
        }

        #[test]
        fn source_hash_read_failure() {
            let mut inner = delegated(&word(&[0x34]));
            inner.cache.accounts.get_mut(&SOURCE).unwrap().info.code = None;
            let ctx = Context::mainnet()
                .modify_cfg_chained(|c| c.spec = SpecId::PRAGUE)
                .with_db(FaultyDb {
                    inner,
                    fail: FailMode::CodeByHash,
                    reads: vec![],
                });
            let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
            assert_eq!(
                evm.transact_with_accounting(call()).unwrap_err(),
                EVMError::Database(TestDbError("code_by_hash failed"))
            );
        }

        #[test]
        fn execution_only_resets_warm_source_after_marker_removed() {
            let code = balance_program();
            let ctx = Context::mainnet()
                .modify_cfg_chained(|c| c.spec = SpecId::PRAGUE)
                .with_db(delegated(&code));
            let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
            let warm = evm.transact(call()).unwrap();
            evm.ctx.journaled_state.database.insert_account_info(
                CONTRACT,
                AccountInfo::default().with_code(Bytecode::new_legacy(code.into())),
            );
            let cold = evm.transact(call()).unwrap();
            assert_eq!(output(&warm), output(&cold));
            assert_eq!(cold.result.gas_used(), warm.result.gas_used() + 2500);
        }

        #[test]
        fn access_and_code_location_matrix() {
            for spec in [SpecId::PRAGUE, SpecId::OSAKA] {
                for mask in 0..4 {
                    for count in 0..=2 {
                        for value in [0u64, 1, 255, 65536] {
                            let mut db = delegated(&balance_program());
                            for (bit, addr) in [(1, CONTRACT), (2, SOURCE)] {
                                if mask & bit != 0 {
                                    db.cache.accounts.get_mut(&addr).unwrap().info.code = None;
                                }
                            }
                            let mut tx = call();
                            tx.value = U256::from(value);
                            tx.tx_type = 1;
                            tx.access_list = AccessList(vec![
                                AccessListItem {
                                    address: SOURCE,
                                    storage_keys: vec![B256::ZERO]
                                };
                                count
                            ]);
                            let got = compare(db, tx, spec, MINER);
                            assert_eq!(output(&got), U256::from(900));
                        }
                    }
                }
            }
        }

        #[test]
        fn zero_value_commit_keeps_marker_and_storage() {
            let mut db = delegated(&[0x60, 42, 0x5f, 0x55, 0]);
            let tx = TxEnv {
                value: U256::ZERO,
                ..call()
            };
            let got = compare(db.clone(), tx, SpecId::PRAGUE, MINER);
            db.commit(got.state);
            assert_eq!(
                db.basic(CONTRACT).unwrap().unwrap().code,
                Some(Bytecode::new_eip7702(SOURCE))
            );
            assert_eq!(db.storage(CONTRACT, U256::ZERO).unwrap(), U256::from(42));
            assert_eq!(db.storage(SOURCE, U256::ZERO).unwrap(), U256::ZERO);
        }

        #[test]
        fn zero_value_revert_does_not_restore_marker_as_touch() {
            let tx = TxEnv {
                value: U256::ZERO,
                ..call()
            };
            let got = compare(delegated(&[0x5f, 0x5f, 0xfd]), tx, SpecId::PRAGUE, MINER);
            assert!(!got.state.contains_key(&CONTRACT));
        }

        #[test]
        fn zero_value_missing_destination_stays_absent_on_commit() {
            let mut db = database(&[]);
            db.cache.accounts.remove(&CONTRACT);
            let tx = TxEnv {
                value: U256::ZERO,
                ..call()
            };
            let ctx = Context::mainnet()
                .modify_cfg_chained(|c| c.spec = SpecId::PRAGUE)
                .with_db(db.clone());
            let got = GuillotineMiniEvm::try_new(ctx)
                .unwrap()
                .transact_with_accounting(tx)
                .unwrap();
            assert!(got.result.is_success());
            db.commit(got.state);
            assert!(db.basic(CONTRACT).unwrap().is_none());
        }

        #[test]
        fn legacy_marker_bytes_are_not_reinterpreted() {
            let code = Bytecode::new_eip7702(SOURCE);
            let db = database(code.original_byte_slice());
            assert!(compare(db, call(), SpecId::PRAGUE, MINER).result.is_halt());
        }
    }

    mod sender_validation {
        use super::*;
        use revm::context::result::{EVMError, InvalidTransaction};

        fn setup(code: Bytecode, detached: bool, fail: FailMode) -> FaultyDb {
            let mut inner = database(&[0]);
            let mut info = inner.basic(OWNER).unwrap().unwrap().with_code(code);
            if detached {
                inner
                    .cache
                    .contracts
                    .insert(info.code_hash, info.code.take().unwrap());
            }
            inner.insert_account_info(OWNER, info);
            FaultyDb {
                inner,
                fail,
                reads: Vec::new(),
            }
        }

        fn rejected(
            tx: TxEnv,
            code: Bytecode,
            detached: bool,
            fail: FailMode,
        ) -> EVMError<TestDbError> {
            let make = || {
                Context::mainnet()
                    .modify_cfg_chained(|cfg| cfg.spec = SpecId::PRAGUE)
                    .with_db(setup(code.clone(), detached, fail))
            };
            let expected = make().build_mainnet().transact(tx.clone()).unwrap_err();
            let mut evm = GuillotineMiniEvm::try_new(make()).unwrap();
            let original = evm.ctx.tx.clone();
            let actual = evm.transact_with_accounting(tx).unwrap_err();
            assert_eq!(actual, expected);
            assert_eq!(evm.ctx.tx, original);
            evm.ctx.journaled_state.database = setup(Bytecode::default(), false, FailMode::None);
            let retry = evm.transact_with_accounting(call()).unwrap();
            assert!(retry.result.is_success());
            assert_eq!(retry.state[&OWNER].info.nonce, 4);
            actual
        }

        fn contract(tx: TxEnv, detached: bool) {
            assert_eq!(
                rejected(
                    tx,
                    Bytecode::new_legacy(Bytes::from_static(&[0])),
                    detached,
                    FailMode::None
                ),
                EVMError::Transaction(InvalidTransaction::RejectCallerWithCode)
            );
        }

        #[test]
        fn rejects_inline_code() {
            contract(call(), false);
        }

        #[test]
        fn rejects_code_fetched_by_hash() {
            contract(call(), true);
        }

        #[test]
        fn rejects_contract_creator() {
            contract(
                TxEnv {
                    kind: TxKind::Create,
                    ..call()
                },
                true,
            );
        }

        #[test]
        fn code_precedes_high_nonce() {
            contract(TxEnv { nonce: 4, ..call() }, false);
        }

        #[test]
        fn code_precedes_low_nonce() {
            contract(TxEnv { nonce: 2, ..call() }, true);
        }

        #[test]
        fn code_precedes_payment() {
            contract(
                TxEnv {
                    value: U256::from(10_000_000),
                    ..call()
                },
                false,
            );
        }

        #[test]
        fn code_lookup_error_precedes_nonce() {
            assert_eq!(
                rejected(
                    TxEnv { nonce: 7, ..call() },
                    Bytecode::new_legacy(Bytes::from_static(&[0])),
                    true,
                    FailMode::CodeByHash
                ),
                EVMError::Database(TestDbError("code_by_hash failed"))
            );
        }

        #[test]
        fn inline_code_does_not_need_database_lookup() {
            assert_eq!(
                rejected(
                    call(),
                    Bytecode::new_legacy(Bytes::from_static(&[0x60, 0])),
                    false,
                    FailMode::CodeByHash
                ),
                EVMError::Transaction(InvalidTransaction::RejectCallerWithCode)
            );
        }

        #[test]
        fn legacy_prefix_is_not_delegation() {
            assert_eq!(
                rejected(
                    call(),
                    Bytecode::new_legacy(Bytes::from_static(&[0xef, 1, 0])),
                    true,
                    FailMode::None
                ),
                EVMError::Transaction(InvalidTransaction::RejectCallerWithCode)
            );
        }

        #[test]
        fn intrinsic_validation_precedes_code_lookup() {
            assert!(matches!(
                rejected(
                    TxEnv {
                        gas_limit: 20_999,
                        ..call()
                    },
                    Bytecode::new_legacy(Bytes::from_static(&[0])),
                    true,
                    FailMode::CodeByHash
                ),
                EVMError::Transaction(InvalidTransaction::CallGasCostMoreThanGasLimit { .. })
            ));
        }

        #[test]
        fn sender_read_error_precedes_code_lookup() {
            assert_eq!(
                rejected(
                    call(),
                    Bytecode::new_legacy(Bytes::from_static(&[0])),
                    true,
                    FailMode::Basic(OWNER)
                ),
                EVMError::Database(TestDbError("basic failed"))
            );
        }

        #[test]
        fn empty_hash_skips_code_lookup() {
            let ctx =
                Context::mainnet().with_db(setup(Bytecode::default(), true, FailMode::CodeByHash));
            let got = GuillotineMiniEvm::try_new(ctx)
                .unwrap()
                .transact_with_accounting(call())
                .unwrap();
            assert!(got.result.is_success());
        }

        #[test]
        fn transaction_envelope_matrix() {
            for (kind, destination) in [
                (0, TxKind::Call(CONTRACT)),
                (0, TxKind::Create),
                (1, TxKind::Call(CONTRACT)),
                (1, TxKind::Create),
                (2, TxKind::Call(CONTRACT)),
                (2, TxKind::Create),
            ] {
                for nonce in [2, 3, 4] {
                    for detached in [false, true] {
                        for byte in [0, 0x5b, 0xfe, 0xff] {
                            let tx = TxEnv {
                                tx_type: kind,
                                kind: destination,
                                gas_priority_fee: (kind == 2).then_some(1),
                                nonce,
                                ..call()
                            };
                            let error = rejected(
                                tx,
                                Bytecode::new_legacy(Bytes::from(vec![byte])),
                                detached,
                                FailMode::None,
                            );
                            assert_eq!(
                                error,
                                EVMError::Transaction(InvalidTransaction::RejectCallerWithCode)
                            );
                        }
                    }
                }
            }
        }

        fn designated(code: &[u8], detached: bool) -> InMemoryDB {
            let mut db = setup(Bytecode::new_eip7702(CONTRACT), detached, FailMode::None).inner;
            db.insert_account_info(
                CONTRACT,
                AccountInfo::from_balance(U256::from(21))
                    .with_code(Bytecode::new_legacy(Bytes::copy_from_slice(code))),
            );
            db
        }

        fn paid(code: &[u8], tx: TxEnv, miner: Address) -> ResultAndState {
            let mut result = None;
            for detached in [false, true] {
                let got = compare(
                    designated(code, detached),
                    tx.clone(),
                    SpecId::PRAGUE,
                    miner,
                );
                let owner = &got.state[&OWNER];
                assert_eq!(
                    owner.info.code_hash,
                    Bytecode::new_eip7702(CONTRACT).hash_slow()
                );
                assert_eq!(owner.info.nonce, 4);
                result = Some(got);
            }
            result.unwrap()
        }

        #[test]
        fn delegated_sender_pays_for_value_call() {
            let got = paid(&[0], call(), MINER);
            assert_eq!(got.state[&CONTRACT].info.balance, U256::from(65));
        }

        #[test]
        fn delegated_sender_can_also_receive_the_tip() {
            paid(&[0], call(), OWNER);
        }

        #[test]
        fn delegated_sender_pays_for_a_revert() {
            let got = paid(&[0x5f, 0x5f, 0xfd], call(), MINER);
            assert!(matches!(got.result, ExecutionResult::Revert { .. }));
        }

        #[test]
        fn delegated_sender_pays_for_a_halt() {
            let got = paid(&[0xfe], call(), MINER);
            assert_eq!(got.result.gas_used(), 100_000);
        }

        #[test]
        fn delegated_sender_can_create() {
            let tx = TxEnv {
                kind: TxKind::Create,
                data: Bytes::from_static(&[0x5f, 0x5f, 0xf3]),
                ..call()
            };
            assert!(paid(&[0], tx, MINER).state[&OWNER.create(3)].is_created());
        }

        #[test]
        fn delegated_sender_can_revert_creation() {
            let tx = TxEnv {
                kind: TxKind::Create,
                data: Bytes::from_static(&[0x5f, 0x5f, 0xfd]),
                ..call()
            };
            assert!(matches!(
                paid(&[0], tx, MINER).result,
                ExecutionResult::Revert { .. }
            ));
        }

        #[test]
        fn delegated_sender_self_call_runs_the_designated_code() {
            let tx = TxEnv {
                kind: TxKind::Call(OWNER),
                value: U256::ZERO,
                ..call()
            };
            let got = paid(&[0x30, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3], tx, MINER);
            assert_eq!(&got.result.output().unwrap()[12..], OWNER.as_slice());
        }

        #[test]
        fn delegated_sender_self_call_keeps_storage_on_owner() {
            let tx = TxEnv {
                kind: TxKind::Call(OWNER),
                value: U256::ZERO,
                ..call()
            };
            let got = paid(&[0x60, 42, 0x5f, 0x55, 0], tx, MINER);
            assert_eq!(
                got.state[&OWNER].storage[&U256::ZERO].present_value,
                U256::from(42)
            );
            assert!(!got.state.contains_key(&CONTRACT));
        }

        #[test]
        fn delegated_sender_does_not_run_its_own_code_for_an_unrelated_transfer() {
            let tx = TxEnv {
                kind: TxKind::Call(MINER),
                ..call()
            };
            assert!(paid(&[0xfe], tx, MINER).result.is_success());
        }

        #[test]
        fn delegated_sender_does_not_change_origin_or_caller() {
            let got = paid(
                &[0x32, 0x33, 0x14, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3],
                call(),
                MINER,
            );
            assert_eq!(
                U256::from_be_slice(got.result.output().unwrap()),
                U256::from(1)
            );
        }

        #[test]
        fn delegated_sender_self_transfer_keeps_the_prepaid_balance() {
            let tx = TxEnv {
                kind: TxKind::Call(OWNER),
                ..call()
            };
            assert!(paid(&[0], tx, MINER).result.is_success());
        }

        #[test]
        fn delegated_sender_creation_inside_a_call_spends_another_nonce() {
            let tx = TxEnv {
                kind: TxKind::Call(OWNER),
                value: U256::ZERO,
                ..call()
            };
            let got = compare(
                designated(&[0x5f, 0x5f, 0x5f, 0xf0, 0x50, 0], true),
                tx,
                SpecId::PRAGUE,
                MINER,
            );
            assert_eq!(got.state[&OWNER].info.nonce, 5);
            assert!(got.state[&OWNER.create(4)].is_created());
        }

        #[test]
        fn delegated_sender_reverted_creation_spends_only_the_transaction_nonce() {
            let tx = TxEnv {
                kind: TxKind::Call(OWNER),
                value: U256::ZERO,
                ..call()
            };
            let got = paid(&[0x5f, 0x5f, 0x5f, 0xf0, 0x50, 0x5f, 0x5f, 0xfd], tx, MINER);
            assert!(!got.state.contains_key(&OWNER.create(4)));
        }

        #[test]
        fn delegated_sender_commit_preserves_designation() {
            for detached in [false, true] {
                let ctx = Context::mainnet()
                    .modify_cfg_chained(|cfg| cfg.spec = SpecId::PRAGUE)
                    .with_db(designated(&[0], detached));
                let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
                for nonce in 3..6 {
                    let tx = TxEnv { nonce, ..call() };
                    let got = evm.transact_with_accounting(tx).unwrap();
                    assert_eq!(got.state[&OWNER].info.nonce, nonce + 1);
                    evm.ctx.journaled_state.database.commit(got.state);
                    let db = &mut evm.ctx.journaled_state.database;
                    let info = db.basic(OWNER).unwrap().unwrap();
                    assert_eq!(
                        db.code_by_hash(info.code_hash).unwrap(),
                        Bytecode::new_eip7702(CONTRACT)
                    );
                }
            }
        }
    }

    mod exceptional_creations {
        use super::*;
        use revm::context::result::{HaltReason, OutOfGasError};
        use revm::handler::validation::validate_initial_tx_gas;

        pub(super) fn deploy(code: &[u8], budget: u64) -> TxEnv {
            let mut tx = call();
            tx.kind = TxKind::Create;
            tx.data = Bytes::copy_from_slice(code);
            tx.gas_limit = validate_initial_tx_gas(&tx, SpecId::CANCUN, false)
                .unwrap()
                .initial_gas
                + budget;
            tx
        }

        pub(super) fn check(db: InMemoryDB, tx: TxEnv, reason: HaltReason) {
            let limit = tx.gas_limit;
            let got = compare(db, tx, SpecId::CANCUN, MINER);
            assert_eq!(
                got.result,
                ExecutionResult::Halt {
                    reason,
                    gas_used: limit
                }
            );
            assert_eq!(got.state[&OWNER].info.nonce, 4);
            assert!(!got.state.contains_key(&OWNER.create(3)));
        }

        fn failure(init: &[u8], reason: HaltReason) {
            check(database(&[]), deploy(init, 45000), reason);
        }

        #[test]
        fn collision_on_nonce() {
            let mut db = database(&[]);
            db.insert_account_info(
                OWNER.create(3),
                AccountInfo {
                    nonce: 1,
                    ..Default::default()
                },
            );
            check(db, deploy(&[0], 1000), HaltReason::CreateCollision);
        }

        #[test]
        fn collision_on_code_before_constructor_fault() {
            let mut db = database(&[]);
            db.insert_account_info(
                OWNER.create(3),
                AccountInfo::default().with_code(Bytecode::new_legacy(Bytes::from_static(&[0]))),
            );
            check(db, deploy(&[0xfe], 1000), HaltReason::CreateCollision);
        }

        #[test]
        fn reserved_prefix() {
            failure(
                &[0x60, 0xef, 0x5f, 0x53, 0x60, 1, 0x5f, 0xf3],
                HaltReason::CreateContractStartingWithEF,
            );
        }

        #[test]
        fn reserved_prefix_before_size_and_price() {
            failure(
                &[0x60, 0xef, 0x5f, 0x53, 0x61, 0x60, 1, 0x5f, 0xf3],
                HaltReason::CreateContractStartingWithEF,
            );
        }

        #[test]
        fn oversized_before_deposit_price() {
            failure(
                &[0x61, 0x60, 1, 0x5f, 0xf3],
                HaltReason::CreateContractSizeLimit,
            );
        }

        #[test]
        fn exact_size_limit_still_charges_deposit() {
            failure(
                &[0x61, 0x60, 0, 0x5f, 0xf3],
                HaltReason::OutOfGas(OutOfGasError::Basic),
            );
        }

        #[test]
        fn deposit_short_by_one() {
            check(
                database(&[]),
                deploy(&[0x60, 1, 0x5f, 0xf3], 207),
                HaltReason::OutOfGas(OutOfGasError::Basic),
            );
        }

        #[test]
        fn deposit_exactly_funded() {
            let got = compare(
                database(&[]),
                deploy(&[0x60, 1, 0x5f, 0xf3], 208),
                SpecId::CANCUN,
                MINER,
            );
            assert!(got.state[&OWNER.create(3)].is_created());
        }

        #[test]
        fn invalid_after_storage_and_log() {
            failure(
                &[0x60, 1, 0x5f, 0x55, 0x5f, 0x5f, 0xa0, 0xfe],
                HaltReason::InvalidFEOpcode,
            );
        }

        #[test]
        fn invalid_jump() {
            failure(&[0x5f, 0x56], HaltReason::InvalidJump);
        }

        #[test]
        fn missing_operand() {
            failure(&[0x50], HaltReason::StackUnderflow);
        }

        #[test]
        fn unknown_opcode() {
            failure(&[0x0c], HaltReason::OpcodeNotFound);
        }

        #[test]
        fn bad_copy() {
            failure(&[0x60, 1, 0x5f, 0x5f, 0x3e], HaltReason::OutOfOffset);
        }

        #[test]
        fn constructor_memory() {
            failure(
                &[0x63, 1, 0, 0, 0, 0x51],
                HaltReason::OutOfGas(OutOfGasError::Memory),
            );
        }

        #[test]
        fn empty_revert_with_no_gas_left() {
            let got = compare(
                database(&[]),
                deploy(&[0x5f, 0x5f, 0xfd], 4),
                SpecId::CANCUN,
                MINER,
            );
            assert!(matches!(got.result, ExecutionResult::Revert { .. }));
        }

        #[test]
        fn child_failure_does_not_halt_parent() {
            // Store INVALID as child init code. Return the zero from CREATE
            // as the parent's 32-byte runtime.
            let init = [
                0x60, 0xfe, 0x5f, 0x53, 0x60, 1, 0x5f, 0x5f, 0xf0, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3,
            ];
            let got = compare(database(&[]), deploy(&init, 600_000), SpecId::CANCUN, MINER);
            assert_eq!(got.result.output().unwrap().as_ref(), &[0; 32]);
            assert_eq!(got.state[&OWNER.create(3)].info.nonce, 2);
            assert!(!got.state.contains_key(&OWNER.create(3).create(1)));
        }

        #[test]
        fn deposit_gas_grid() {
            // PUSH2, PUSH0, RETURN. Charge for memory in whole words
            // and code per byte, including the quadratic memory term.
            for size in [
                1u64, 2, 3, 15, 31, 32, 33, 63, 64, 65, 127, 128, 129, 255, 256, 257, 703, 704,
                705, 736, 737, 1024, 2048,
            ] {
                let words = size.div_ceil(32);
                let cost = 5 + 3 * words + words * words / 512 + 200 * size;
                let init = [0x61, (size >> 8) as u8, size as u8, 0x5f, 0xf3];
                for budget in [cost - 1, cost, cost + 1] {
                    let got = compare(database(&[]), deploy(&init, budget), SpecId::CANCUN, MINER);
                    assert_eq!(
                        got.result.is_success(),
                        budget >= cost,
                        "size={size}, budget={budget}"
                    );
                }
            }
        }

        #[test]
        fn constructor_revert_preserves_data() {
            let got = compare(
                database(&[]),
                deploy(&[0x60, 13, 0x5f, 0x53, 0x60, 1, 0x5f, 0xfd], 100),
                SpecId::CANCUN,
                MINER,
            );
            assert!(
                matches!(got.result,ExecutionResult::Revert{output,..} if output.as_ref()==[13])
            );
        }
    }

    mod exceptional_calls {
        use super::*;
        use revm::context::result::HaltReason;

        fn halt(code: &[u8], reason: HaltReason) {
            check_opcode_failure(code, SpecId::CANCUN, reason);
        }

        fn check_opcode_failure(code: &[u8], fork: SpecId, reason: HaltReason) {
            let tx = call();
            let limit = tx.gas_limit;
            let got = compare(database(code), tx, fork, MINER);
            assert_eq!(
                got.result,
                ExecutionResult::Halt {
                    reason,
                    gas_used: limit
                }
            );
            assert!(!got.state.contains_key(&CONTRACT));
            assert_eq!(got.state[&OWNER].info.nonce, 4);
        }

        fn exhausted(code: &[u8], budget: u64, kind: revm::context::result::OutOfGasError) {
            let mut tx = call();
            tx.gas_limit = 21_000 + budget;
            let got = compare(database(code), tx, SpecId::CANCUN, MINER);
            assert_eq!(
                got.result,
                ExecutionResult::Halt {
                    reason: HaltReason::OutOfGas(kind),
                    gas_used: 21_000 + budget,
                }
            );
            assert!(!got.state.contains_key(&CONTRACT));
            assert_eq!(got.state[&OWNER].info.nonce, 4);
        }

        mod memory_operands {
            use super::*;
            use revm::context::result::OutOfGasError::{Basic, InvalidOperand, Memory};

            // Two pushes cost six gas. The value is unused by MLOAD.
            fn program(op: u8, offset: U256) -> Vec<u8> {
                let mut code = vec![0x60, 0xab, 0x7f];
                code.extend_from_slice(&offset.to_be_bytes::<32>());
                code.push(op);
                code
            }

            #[test]
            fn wider_than_host_word_is_an_invalid_operand() {
                for op in 0x51..=0x53 {
                    for offset in [U256::from(u64::MAX) + U256::from(1), U256::MAX] {
                        exhausted(&program(op, offset), 500, InvalidOperand);
                    }
                }
            }

            #[test]
            fn host_offsets_beyond_native_memory_exhaust_expansion_gas() {
                for op in 0x51..=0x53 {
                    for offset in [u32::MAX as u64, 1 << 32, u64::MAX] {
                        exhausted(&program(op, U256::from(offset)), 500, Memory);
                    }
                }
            }

            #[test]
            fn instruction_cost_precedes_operand_conversion() {
                for op in 0x51..=0x53 {
                    let code = program(op, U256::MAX);
                    exhausted(&code, 8, Basic);
                    exhausted(&code, 9, InvalidOperand);
                }
            }

            #[test]
            fn constructors_rollback_on_wide_memory_offsets() {
                for op in 0x51..=0x53 {
                    for (offset, kind) in [
                        (U256::from(1u64 << 32), Memory),
                        (U256::MAX, InvalidOperand),
                    ] {
                        let code = program(op, offset);
                        let tx = exceptional_creations::deploy(&code, 500);
                        exceptional_creations::check(database(&[]), tx, HaltReason::OutOfGas(kind));
                    }
                }
            }

            #[test]
            fn expansion_at_word_boundaries_matches_revm() {
                for op in 0x51..=0x53 {
                    for offset in [0u64, 1, 31, 32, 33, 704, 705, 736, 737] {
                        let mut code = program(op, U256::from(offset));
                        // Return the expanded memory to check writes and MSIZE.
                        code.extend_from_slice(&[0x59, 0x5f, 0xf3]);
                        let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                        assert!(got.result.is_success());
                    }
                }
            }

            fn copy(len: U256, src: U256, dest: U256) -> Vec<u8> {
                let mut code = vec![];
                for word in [len, src, dest] {
                    code.push(0x7f);
                    code.extend_from_slice(&word.to_be_bytes::<32>());
                }
                code.push(0x5e);
                code
            }

            #[test]
            fn mload_reads_a_word_across_the_alignment_boundary() {
                // Store AB CD at offsets 31 and 32, then return MLOAD(1).
                let code = [
                    0x61, 0xab, 0xcd, 0x60, 1, 0x52, 0x60, 1, 0x51, 0x5f, 0x52, 0x60, 32, 0x5f,
                    0xf3,
                ];
                let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                let word = U256::from(0xabcdu64).to_be_bytes::<32>();
                assert_eq!(got.result.output().unwrap().as_ref(), word);
            }

            #[test]
            fn mcopy_charges_the_exact_fee_for_a_length_above_u32() {
                // Invalid destination prevents expansion or allocation. Fund
                // the sender to cover the three pushes and 2^27 copy words.
                let code = copy(U256::from(1u64 << 32), U256::ZERO, U256::MAX);
                let mut db = database(&code);
                db.insert_account_info(
                    OWNER,
                    AccountInfo {
                        balance: U256::from(5_000_000_000u64),
                        nonce: 3,
                        ..Default::default()
                    },
                );
                let fee = 9 + 3 + 3 * (1u64 << 27);
                for (budget, kind) in [(fee - 1, Basic), (fee, InvalidOperand)] {
                    let mut tx = call();
                    tx.gas_limit = 21_000 + budget;
                    let got = compare(db.clone(), tx, SpecId::CANCUN, MINER);
                    assert_eq!(
                        got.result,
                        ExecutionResult::Halt {
                            reason: HaltReason::OutOfGas(kind),
                            gas_used: 21_000 + budget,
                        }
                    );
                }
            }

            #[test]
            fn mcopy_rejects_invalid_length_before_charging() {
                exhausted(&copy(U256::MAX, U256::ZERO, U256::ZERO), 9, InvalidOperand);
            }

            #[test]
            fn mcopy_charges_nonempty_copy_before_checking_offsets() {
                for (src, dest) in [(U256::MAX, U256::ZERO), (U256::ZERO, U256::MAX)] {
                    let code = copy(U256::from(1), src, dest);
                    exhausted(&code, 14, Basic);
                    exhausted(&code, 15, InvalidOperand);
                }
            }

            #[test]
            fn mcopy_empty_range_ignores_unrepresentable_offsets() {
                let mut code = copy(U256::ZERO, U256::MAX, U256::MAX);
                exhausted(&code, 11, Basic);
                code.extend_from_slice(&[0x59, 0x5f, 0xf3]);
                let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                assert_eq!(got.result.output().unwrap().len(), 0);
                assert!(got.result.is_success());
            }

            #[test]
            fn mcopy_checks_both_indices_before_expansion() {
                let wide = U256::from(1u64 << 32);
                for (src, dest) in [(wide, U256::MAX), (U256::MAX, wide)] {
                    exhausted(&copy(U256::from(1), src, dest), 500, InvalidOperand);
                }
                exhausted(&copy(U256::from(1), wide, wide), 500, Memory);
            }

            #[test]
            fn mcopy_boundaries_match_revm() {
                let words = [
                    U256::ZERO,
                    U256::from(1),
                    U256::from(33),
                    U256::from(1u64 << 32),
                    U256::from(u64::MAX),
                    U256::MAX,
                ];
                for length in words {
                    for src in words {
                        for dest in words {
                            // Seed two bytes so an overlapping copy differs from zero fill.
                            let mut code = vec![0x61, 0xab, 0xcd, 0x5f, 0x52];
                            code.extend(copy(length, src, dest));
                            code.extend_from_slice(&[0x59, 0x5f, 0xf3]);
                            compare(database(&code), call(), SpecId::CANCUN, MINER);
                        }
                    }
                }
            }
        }

        mod padded_copies {
            use super::*;
            use revm::context::result::OutOfGasError::{Basic, InvalidOperand, Memory};

            const OPS: [u8; 3] = [0x37, 0x39, 0x3c];

            fn program(op: u8, length: U256, source: U256, dest: U256) -> Vec<u8> {
                let mut code = Vec::new();
                for word in [length, source, dest] {
                    code.push(0x7f);
                    code.extend_from_slice(&word.to_be_bytes::<32>());
                }
                if op == 0x3c {
                    code.push(0x30); // ADDRESS selects our own warm account.
                }
                code.push(op);
                code
            }

            // Three PUSH32s, then either ADDRESS or the local copy base fee.
            fn before_words(op: u8) -> u64 {
                if op == 0x3c {
                    11
                } else {
                    12
                }
            }

            #[test]
            fn unrepresentable_lengths_fail_before_copy_fees() {
                for op in OPS {
                    let code = program(op, U256::MAX, U256::ZERO, U256::ZERO);
                    exhausted(&code, if op == 0x3c { 11 } else { 9 }, InvalidOperand);
                }
            }

            #[test]
            fn host_lengths_above_u32_still_pay_for_every_word() {
                for op in OPS {
                    for len in [1u64 << 32, u64::MAX] {
                        exhausted(
                            &program(op, U256::from(len), U256::ZERO, U256::ZERO),
                            100,
                            Basic,
                        );
                    }
                }
            }

            #[test]
            fn nonempty_destinations_checked_after_copy_fees() {
                for op in OPS {
                    for (len, words) in [(1u64, 1), (32, 1), (33, 2), (65, 3)] {
                        let fee = before_words(op) + 3 * words;
                        let code = program(op, U256::from(len), U256::MAX, U256::MAX);
                        exhausted(&code, fee - 1, Basic);
                        exhausted(&code, fee, InvalidOperand);
                    }
                }
            }

            #[test]
            fn representable_large_destinations_fail_expansion() {
                for op in OPS {
                    for dest in [u32::MAX as u64, 1 << 32, u64::MAX] {
                        exhausted(
                            &program(op, U256::from(1), U256::ZERO, U256::from(dest)),
                            500,
                            Memory,
                        );
                    }
                }
            }

            #[test]
            fn full_width_length_fee_boundary_precedes_invalid_destination() {
                for op in OPS {
                    let code = program(op, U256::from(1u64 << 32), U256::ZERO, U256::MAX);
                    let mut db = database(&code);
                    db.insert_account_info(
                        OWNER,
                        AccountInfo {
                            balance: U256::from(5_000_000_000u64),
                            nonce: 3,
                            ..Default::default()
                        },
                    );
                    let fee = before_words(op) + 3 * (1u64 << 27);
                    for (budget, kind) in [(fee - 1, Basic), (fee, InvalidOperand)] {
                        let mut tx = call();
                        tx.gas_limit = 21_000 + budget;
                        let got = compare(db.clone(), tx, SpecId::CANCUN, MINER);
                        assert_eq!(
                            got.result,
                            ExecutionResult::Halt {
                                reason: HaltReason::OutOfGas(kind),
                                gas_used: 21_000 + budget
                            }
                        );
                    }
                }
            }

            #[test]
            fn empty_copies_ignore_both_offsets_and_pay_access() {
                for op in OPS {
                    let code = program(op, U256::ZERO, U256::MAX, U256::MAX);
                    let budget = before_words(op) + if op == 0x3c { 100 } else { 0 };
                    exhausted(&code, budget - 1, Basic);
                    let mut tx = call();
                    tx.gas_limit = 21_000 + budget;
                    let got = compare(database(&code), tx, SpecId::CANCUN, MINER);
                    assert!(got.result.is_success());
                }
            }

            #[test]
            fn out_of_range_sources_zero_existing_bytes() {
                for op in OPS {
                    let mut code = vec![0x5f, 0x19, 0x5f, 0x52]; // Fill with FF.
                    code.extend(program(op, U256::from(30), U256::MAX, U256::from(1)));
                    code.extend_from_slice(&[0x60, 32, 0x5f, 0xf3]);
                    let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                    let mut expected = [0; 32];
                    expected[0] = 0xff;
                    expected[31] = 0xff;
                    assert_eq!(got.result.output().unwrap().as_ref(), expected);
                }
            }

            #[test]
            fn constructor_destination_failure_spends_limit_and_rolls_back() {
                for op in OPS {
                    let code = program(op, U256::from(1), U256::ZERO, U256::MAX);
                    let tx = exceptional_creations::deploy(&code, 500);
                    exceptional_creations::check(
                        database(&[]),
                        tx,
                        HaltReason::OutOfGas(InvalidOperand),
                    );
                }
            }

            #[test]
            fn external_copy_expands_after_word_fee_before_warm_access() {
                let code = program(0x3c, U256::from(33), U256::ZERO, U256::ZERO);
                exhausted(&code, 16, Basic);
                exhausted(&code, 17, Memory);
                exhausted(&code, 22, Memory);
                exhausted(&code, 23, Basic);
                exhausted(&code, 122, Basic);
                let mut tx = call();
                tx.gas_limit = 21_123;
                assert!(compare(database(&code), tx, SpecId::CANCUN, MINER)
                    .result
                    .is_success());
            }

            #[test]
            fn copy_word_matrix_matches_revm() {
                let words = [
                    U256::ZERO,
                    U256::from(1),
                    U256::from(33),
                    U256::from(1u64 << 32),
                    U256::from(u64::MAX),
                    U256::MAX,
                ];
                for op in OPS {
                    for len in words {
                        for src in words {
                            for dest in words {
                                let mut code = program(op, len, src, dest);
                                code.extend_from_slice(&[0x59, 0x5f, 0xf3]);
                                let mut tx = call();
                                tx.data = Bytes::from_static(&[0x11, 0x22, 0x33]);
                                compare(database(&code), tx, SpecId::CANCUN, MINER);
                            }
                        }
                    }
                }
            }
        }

        mod output_ranges {
            use super::*;
            use revm::context::result::OutOfGasError::{InvalidOperand, Memory};

            const RETURN: u8 = 0xf3;
            const REVERT: u8 = 0xfd;

            fn program(op: u8, length: U256, offset: U256) -> Vec<u8> {
                let mut code = Vec::new();
                for operand in [length, offset] {
                    code.push(0x7f);
                    code.extend_from_slice(&operand.to_be_bytes::<32>());
                }
                code.push(op);
                code
            }

            #[test]
            fn oversized_lengths_are_invalid_before_expansion() {
                for op in [RETURN, REVERT] {
                    for length in [U256::from(u64::MAX) + U256::from(1), U256::MAX] {
                        exhausted(&program(op, length, U256::ZERO), 6, InvalidOperand);
                    }
                }
            }

            #[test]
            fn nonempty_ranges_reject_wide_offsets() {
                for op in [RETURN, REVERT] {
                    for length in [1u64, 1 << 32, u64::MAX] {
                        exhausted(
                            &program(op, U256::from(length), U256::MAX),
                            500,
                            InvalidOperand,
                        );
                    }
                }
            }

            #[test]
            fn host_lengths_above_u32_exhaust_expansion() {
                for op in [RETURN, REVERT] {
                    for len in [1u64 << 32, u64::MAX] {
                        exhausted(&program(op, U256::from(len), U256::ZERO), 500, Memory);
                    }
                }
            }

            #[test]
            fn unpayable_ends_do_not_wrap_to_small_ranges() {
                for op in [RETURN, REVERT] {
                    for offset in [u32::MAX as u64, 1 << 32, u64::MAX] {
                        exhausted(&program(op, U256::from(2), U256::from(offset)), 500, Memory);
                    }
                }
            }

            #[test]
            fn empty_ranges_ignore_the_offset_even_at_zero_remaining_gas() {
                for op in [RETURN, REVERT] {
                    let mut tx = call();
                    tx.gas_limit = 21_006;
                    let code = program(op, U256::ZERO, U256::MAX);
                    let got = compare(database(&code), tx, SpecId::CANCUN, MINER);
                    assert_eq!(got.result.is_success(), op == RETURN);
                    assert!(got.result.output().unwrap().is_empty());
                    assert_eq!(got.result.gas_used(), 21_006);
                }
            }

            #[test]
            fn constructors_distinguish_invalid_operands_from_memory_costs() {
                for op in [RETURN, REVERT] {
                    for (offset, kind) in [
                        (U256::MAX, InvalidOperand),
                        (U256::from(1u64 << 32), Memory),
                    ] {
                        let code = program(op, U256::from(1), offset);
                        let tx = exceptional_creations::deploy(&code, 500);
                        exceptional_creations::check(database(&[]), tx, HaltReason::OutOfGas(kind));
                    }
                }
            }

            #[test]
            fn last_gas_unit_distinguishes_expansion_halt_from_revert() {
                for op in [RETURN, REVERT] {
                    for len in [1u64, 32, 33, 704, 705, 736, 737] {
                        let code = program(op, U256::from(len), U256::ZERO);
                        let words = len.div_ceil(32);
                        let cost = 6 + 3 * words + words * words / 512;
                        exhausted(&code, cost - 1, Memory);
                        let mut tx = call();
                        tx.gas_limit = 21_000 + cost;
                        let got = compare(database(&code), tx, SpecId::CANCUN, MINER);
                        assert_eq!(got.result.is_success(), op == RETURN);
                        assert_eq!(got.result.output().unwrap().len() as u64, len);
                    }
                }
            }

            #[test]
            fn output_crosses_a_word_boundary_with_existing_bytes() {
                for op in [RETURN, REVERT] {
                    let mut code = vec![0x61, 0xab, 0xcd, 0x60, 1, 0x52];
                    code.extend(program(op, U256::from(4), U256::from(30)));
                    let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                    assert_eq!(got.result.is_success(), op == RETURN);
                    assert_eq!(got.result.output().unwrap().as_ref(), [0, 0xab, 0xcd, 0]);
                }
            }

            #[test]
            fn stack_checks_precede_length_conversion() {
                for op in [RETURN, REVERT] {
                    let mut code = vec![0x7f];
                    code.extend_from_slice(&[0xff; 32]);
                    code.push(op);
                    halt(&code, HaltReason::StackUnderflow);
                }
            }

            #[test]
            fn calls_and_constructors_match_the_output_range_matrix() {
                let words = [
                    U256::ZERO,
                    U256::from(1),
                    U256::from(33),
                    U256::from(u32::MAX),
                    U256::from(1u64 << 32),
                    U256::from(u64::MAX),
                    U256::MAX,
                ];
                for op in [RETURN, REVERT] {
                    for length in words {
                        for offset in words {
                            let code = program(op, length, offset);
                            compare(database(&code), call(), SpecId::CANCUN, MINER);
                            let tx = exceptional_creations::deploy(&code, 20_000);
                            compare(database(&[]), tx, SpecId::CANCUN, MINER);
                        }
                    }
                }
            }
        }

        mod call_ranges {
            use super::*;
            use revm::context::result::OutOfGasError::{Basic, InvalidOperand, Memory};

            const OPS: [u8; 4] = [0xf1, 0xf2, 0xf4, 0xfa];
            type Range = (U256, U256); // (offset, length)
            const EMPTY: Range = (U256::ZERO, U256::ZERO);
            const WIDE: Range = (U256::MAX, U256::ONE);
            const BYTE: Range = (U256::ZERO, U256::ONE);

            fn program(op: u8, input: Range, output: Range) -> Vec<u8> {
                let mut code = Vec::new();
                for arg in [output.1, output.0, input.1, input.0] {
                    code.push(0x7f);
                    code.extend_from_slice(&arg.to_be_bytes::<32>());
                }
                if matches!(op, 0xf1 | 0xf2) {
                    code.extend([0x60, 0]); // value
                }
                code.extend([0x60, 0x24, 0x60, 0, op]);
                code
            }

            #[test]
            fn input_offset_must_fit_for_one_byte() {
                for op in OPS {
                    halt(
                        &program(op, WIDE, EMPTY),
                        HaltReason::OutOfGas(InvalidOperand),
                    );
                }
            }

            #[test]
            fn output_offset_must_fit_even_if_callee_returns_nothing() {
                for op in OPS {
                    halt(
                        &program(op, EMPTY, WIDE),
                        HaltReason::OutOfGas(InvalidOperand),
                    );
                }
            }

            #[test]
            fn input_length_must_fit_before_expansion() {
                for op in OPS {
                    halt(
                        &program(op, (U256::ZERO, U256::MAX), BYTE),
                        HaltReason::OutOfGas(InvalidOperand),
                    );
                }
            }

            #[test]
            fn output_length_checked_after_valid_input() {
                for op in OPS {
                    halt(
                        &program(op, BYTE, (U256::ZERO, U256::MAX)),
                        HaltReason::OutOfGas(InvalidOperand),
                    );
                }
            }

            #[test]
            fn input_expansion_can_mask_an_invalid_output() {
                for op in OPS {
                    halt(
                        &program(op, (U256::from(u64::MAX), U256::ONE), WIDE),
                        HaltReason::OutOfGas(Memory),
                    );
                }
            }

            #[test]
            fn input_error_precedes_unaffordable_output() {
                for op in OPS {
                    halt(
                        &program(op, WIDE, (U256::from(u64::MAX), U256::ONE)),
                        HaltReason::OutOfGas(InvalidOperand),
                    );
                }
            }

            #[test]
            fn output_check_starts_once_input_gas_is_paid() {
                for op in OPS {
                    let pushes = if matches!(op, 0xf1 | 0xf2) { 21 } else { 18 };
                    let code = program(op, BYTE, WIDE);
                    exhausted(&code, pushes + 2, Memory);
                    exhausted(&code, pushes + 3, InvalidOperand);
                }
            }

            #[test]
            fn empty_ranges_ignore_both_offsets() {
                let ignored = (U256::MAX, U256::ZERO);
                for op in OPS {
                    let mut code = program(op, ignored, ignored);
                    // Return MSIZE to expose even an otherwise affordable expansion.
                    code.extend([0x59, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3]);
                    let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                    assert_eq!(got.result.output().unwrap().as_ref(), &[0; 32]);
                }
            }

            #[test]
            fn overlapping_memory_pays_for_the_larger_end_once() {
                for op in OPS {
                    let pushes = if matches!(op, 0xf1 | 0xf2) { 21 } else { 18 };
                    let two = (U256::from(32), U256::ONE);
                    for (input, output) in [(BYTE, two), (two, BYTE), (two, two)] {
                        let code = program(op, input, output);
                        let mut tx = call();
                        tx.gas_limit = 21_000 + pushes + 6 + 2600;
                        exhausted(&code, pushes + 6 + 2599, Basic);
                        assert!(compare(database(&code), tx, SpecId::CANCUN, MINER)
                            .result
                            .is_success());
                    }
                }
            }

            #[test]
            fn overlapping_identity_copy_preserves_unwritten_bytes() {
                for op in OPS {
                    for (input, output, expected) in [
                        (1, 2, [0xaa, 0xaa, 0xcc]),
                        (2, 1, [0xaa, 0xaa, 0xcc]),
                        (2, 2, [0xaa, 0xaa, 0xbb]),
                    ] {
                        let mut code = vec![
                            0x60, 0xaa, 0x5f, 0x53, 0x60, 0xbb, 0x60, 1, 0x53, 0x60, 0xcc, 0x60, 2,
                            0x53,
                        ];
                        code.extend([0x60, output, 0x60, 1, 0x60, input, 0x5f]);
                        if matches!(op, 0xf1 | 0xf2) {
                            code.push(0x5f);
                        }
                        // Identity precompile at 4. Return the first three bytes.
                        code.extend([0x60, 4, 0x61, 3, 0xe8, op, 0x60, 3, 0x5f, 0xf3]);
                        let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                        assert_eq!(got.result.output().unwrap().as_ref(), expected);
                    }
                }
            }

            #[test]
            fn calls_and_constructors_match_revm_on_range_pairs() {
                let ranges = [
                    EMPTY,
                    BYTE,
                    WIDE,
                    (U256::MAX, U256::ZERO),
                    (U256::from(31), U256::from(2)),
                    (U256::from(u32::MAX), U256::ONE),
                    (U256::from(u64::MAX), U256::ONE),
                    (U256::ZERO, U256::MAX),
                ];
                for op in OPS {
                    for input in ranges {
                        for output in ranges {
                            let code = program(op, input, output);
                            compare(database(&code), call(), SpecId::CANCUN, MINER);
                            let tx = exceptional_creations::deploy(&code, 20_000);
                            compare(database(&[]), tx, SpecId::CANCUN, MINER);
                        }
                    }
                }
            }
        }

        mod creation_ranges {
            use super::*;
            use revm::context::result::OutOfGasError::{Basic, InvalidOperand, Memory};

            const CREATE: u8 = 0xf0;
            const CREATE2: u8 = 0xf5;

            // Push the salt first. REVM consumes it only after processing the range.
            fn program(op: u8, len: U256, offset: U256) -> Vec<u8> {
                let mut code = Vec::new();
                if op == CREATE2 {
                    code.extend([0x60, 1]);
                }
                for arg in [len, offset] {
                    code.push(0x7f);
                    code.extend_from_slice(&arg.to_be_bytes::<32>());
                }
                code.extend([0x60, 0, op]);
                code
            }

            #[test]
            fn full_width_length_precedes_the_fork_limit() {
                for op in [CREATE, CREATE2] {
                    halt(
                        &program(op, U256::MAX, U256::ZERO),
                        HaltReason::OutOfGas(InvalidOperand),
                    );
                }
            }

            #[test]
            fn oversized_initcode_halts_the_creator() {
                for op in [CREATE, CREATE2] {
                    halt(
                        &program(op, U256::from(49_153), U256::ZERO),
                        HaltReason::CreateInitCodeSizeLimit,
                    );
                }
            }

            #[test]
            fn size_limit_precedes_invalid_offset() {
                for op in [CREATE, CREATE2] {
                    halt(
                        &program(op, U256::from(1u64 << 32), U256::MAX),
                        HaltReason::CreateInitCodeSizeLimit,
                    );
                }
            }

            #[test]
            fn shanghai_activates_the_limit() {
                for op in [CREATE, CREATE2] {
                    let code = program(op, U256::from(49_153), U256::MAX);
                    check_opcode_failure(
                        &code,
                        SpecId::MERGE,
                        HaltReason::OutOfGas(InvalidOperand),
                    );
                    check_opcode_failure(
                        &code,
                        SpecId::SHANGHAI,
                        HaltReason::CreateInitCodeSizeLimit,
                    );
                }
            }

            #[test]
            fn exact_limit_still_reaches_creation() {
                for op in [CREATE, CREATE2] {
                    let code = program(op, U256::from(49_152), U256::ZERO);
                    let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                    assert!(got.result.is_success());
                    assert_eq!(got.state[&CONTRACT].info.nonce, 1);
                }
            }

            #[test]
            fn empty_initcode_ignores_wide_offsets() {
                for op in [CREATE, CREATE2] {
                    let code = program(op, U256::ZERO, U256::MAX);
                    let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                    assert!(got.result.is_success());
                }
            }

            #[test]
            fn two_word_fee_precedes_invalid_offset() {
                for (op, pushes) in [(CREATE, 9), (CREATE2, 12)] {
                    let code = program(op, U256::from(33), U256::MAX);
                    exhausted(&code, pushes + 3, Basic);
                    exhausted(&code, pushes + 4, InvalidOperand);
                }
            }

            #[test]
            fn host_width_offset_fails_expansion() {
                for op in [CREATE, CREATE2] {
                    for offset in [1u64 << 32, u64::MAX] {
                        exhausted(
                            &program(op, U256::from(1), U256::from(offset)),
                            5000,
                            Memory,
                        );
                    }
                }
            }

            #[test]
            fn create2_reads_salt_after_memory_expansion() {
                let code = [0x60, 1, 0x60, 0, 0x60, 0, CREATE2];
                exhausted(&code, 10, Basic);
                exhausted(&code, 11, Memory);
                halt(&code, HaltReason::StackUnderflow);
            }

            #[test]
            fn calls_and_constructors_agree_on_creation_ranges() {
                let lengths = [
                    U256::ZERO,
                    U256::from(1),
                    U256::from(33),
                    U256::from(49_152),
                    U256::from(49_153),
                    U256::from(u64::MAX),
                    U256::MAX,
                ];
                let offsets = [
                    U256::ZERO,
                    U256::from(31),
                    U256::from(u32::MAX),
                    U256::from(1u64 << 32),
                    U256::from(u64::MAX),
                    U256::MAX,
                ];
                for op in [CREATE, CREATE2] {
                    for len in lengths {
                        for offset in offsets {
                            let code = program(op, len, offset);
                            let mut tx = call();
                            tx.gas_limit = 41_000;
                            compare(database(&code), tx, SpecId::CANCUN, MINER);
                            let tx = exceptional_creations::deploy(&code, 20_000);
                            compare(database(&[]), tx, SpecId::CANCUN, MINER);
                        }
                    }
                }
            }
        }

        mod hash_ranges {
            use super::*;
            use revm::context::result::OutOfGasError::{Basic, InvalidOperand, Memory};

            fn program(length: U256, offset: U256) -> Vec<u8> {
                let mut code = vec![];
                for arg in [length, offset] {
                    code.push(0x7f);
                    code.extend_from_slice(&arg.to_be_bytes::<32>());
                }
                code.push(0x20);
                code
            }

            #[test]
            fn empty_input_skips_offset_and_memory() {
                let code = program(U256::ZERO, U256::MAX);
                let mut tx = call();
                tx.gas_limit = 21_036;
                let got = compare(database(&code), tx, SpecId::CANCUN, MINER);
                assert!(got.result.is_success());
                assert_eq!(got.result.gas_used(), 21_036);
                exhausted(&code, 35, Basic);
            }

            #[test]
            fn invalid_length_precedes_the_charge() {
                exhausted(&program(U256::MAX, U256::ZERO), 6, InvalidOperand);
            }

            #[test]
            fn host_width_lengths_pay_the_word_fee_first() {
                for n in [1u64 << 32, u64::MAX] {
                    exhausted(&program(U256::from(n), U256::MAX), 5000, Basic);
                }
            }

            #[test]
            fn short_budget_masks_invalid_offset() {
                exhausted(&program(U256::from(1), U256::MAX), 41, Basic);
            }

            #[test]
            fn exact_word_charge_exposes_invalid_offset() {
                exhausted(&program(U256::from(1), U256::MAX), 42, InvalidOperand);
            }

            #[test]
            fn host_width_offset_exhausts_memory_gas() {
                exhausted(
                    &program(U256::from(1), U256::from(1u64 << 32)),
                    5000,
                    Memory,
                );
            }

            #[test]
            fn end_does_not_wrap_into_low_memory() {
                exhausted(&program(U256::from(2), U256::from(u64::MAX)), 5000, Memory);
            }

            #[test]
            fn partial_words_pay_for_expansion_and_input_separately() {
                for (len, cost) in [(1, 45), (32, 45), (33, 54), (64, 54), (65, 63)] {
                    let code = program(U256::from(len), U256::ZERO);
                    exhausted(&code, cost - 1, Memory);
                    let mut tx = call();
                    tx.gas_limit = 21_000 + cost;
                    let got = compare(database(&code), tx, SpecId::CANCUN, MINER);
                    assert!(got.result.is_success());
                    assert_eq!(got.result.gas_used(), 21_000 + cost);
                }
            }

            #[test]
            fn input_across_the_memory_frontier_matches_revm() {
                let mut code = vec![0x60, 0xab, 0x60, 31, 0x53];
                code.extend(program(U256::from(2), U256::from(31)));
                code.extend([0x5f, 0x52, 0x60, 32, 0x5f, 0xf3]);
                let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                assert_eq!(got.result.output().unwrap().len(), 32);
            }

            #[test]
            fn calls_and_constructors_match_the_range_matrix() {
                let words = [
                    U256::ZERO,
                    U256::from(1),
                    U256::from(32),
                    U256::from(33),
                    U256::from(u32::MAX),
                    U256::from(1u64 << 32),
                    U256::from(u64::MAX),
                    U256::MAX,
                ];
                for length in words {
                    for offset in words {
                        let code = program(length, offset);
                        compare(database(&code), call(), SpecId::CANCUN, MINER);
                        let tx = exceptional_creations::deploy(&code, 20_000);
                        compare(database(&[]), tx, SpecId::CANCUN, MINER);
                    }
                }
            }
        }

        mod log_ranges {
            use super::*;
            use revm::context::result::OutOfGasError::{Basic, InvalidOperand, Memory};

            fn program(topics: u8, length: U256, offset: U256) -> Vec<u8> {
                let mut code = Vec::new();
                for topic in (1..=topics).rev() {
                    code.extend([0x60, topic]);
                }
                for operand in [length, offset] {
                    code.push(0x7f);
                    code.extend_from_slice(&operand.to_be_bytes::<32>());
                }
                code.push(0xa0 + topics);
                code
            }

            // Two range pushes, one push per topic, LOG base and topic charges.
            fn fixed(topics: u8) -> u64 {
                381 + 378 * u64::from(topics)
            }

            #[test]
            fn empty_logs_ignore_offset_and_preserve_topics_at_exact_cost() {
                for n in 0..=4 {
                    let code = program(n, U256::ZERO, U256::MAX);
                    let mut tx = call();
                    tx.gas_limit = 21_000 + fixed(n);
                    let got = compare(database(&code), tx, SpecId::CANCUN, MINER);
                    let log = &got.result.logs()[0];
                    assert_eq!(log.address, CONTRACT);
                    assert_eq!(log.data.topics().len(), n as usize);
                    assert!(log.data.data.is_empty());
                    assert_eq!(got.result.gas_used(), 21_000 + fixed(n));
                }
            }

            #[test]
            fn length_conversion_precedes_the_log_charge() {
                for n in 0..=4 {
                    exhausted(
                        &program(n, U256::MAX, U256::ZERO),
                        6 + 3 * u64::from(n),
                        InvalidOperand,
                    );
                }
            }

            #[test]
            fn wide_byte_costs_exhaust_basic_gas_without_wrapping() {
                for n in 0..=4 {
                    for len in [1u64 << 32, 1 << 61, u64::MAX] {
                        exhausted(&program(n, U256::from(len), U256::MAX), 5000, Basic);
                    }
                }
            }

            #[test]
            fn log_charge_precedes_nonempty_offset_conversion() {
                for n in 0..=4 {
                    let code = program(n, U256::from(1), U256::MAX);
                    exhausted(&code, fixed(n) + 7, Basic);
                    exhausted(&code, fixed(n) + 8, InvalidOperand);
                }
            }

            #[test]
            fn unpayable_end_offsets_are_memory_halts() {
                for n in 0..=4 {
                    for off in [u32::MAX as u64, 1 << 32, u64::MAX] {
                        exhausted(&program(n, U256::from(2), U256::from(off)), 5000, Memory);
                    }
                }
            }

            #[test]
            fn expansion_includes_word_rounding_and_quadratic_term() {
                for n in 0..=4 {
                    for len in [1u64, 32, 33, 704, 705, 736, 737] {
                        let code = program(n, U256::from(len), U256::ZERO);
                        let words = len.div_ceil(32);
                        let cost = fixed(n) + 8 * len + 3 * words + words * words / 512;
                        exhausted(&code, cost - 1, Memory);
                        let mut tx = call();
                        tx.gas_limit = 21_000 + cost;
                        let got = compare(database(&code), tx, SpecId::CANCUN, MINER);
                        assert_eq!(got.result.logs()[0].data.data.len() as u64, len);
                    }
                }
            }

            #[test]
            fn topic_underflow_follows_data_and_expansion_checks() {
                for n in 1..=4 {
                    let mut code = program(0, U256::from(1), U256::ZERO);
                    *code.last_mut().unwrap() += n;
                    let charge = 389 + 375 * u64::from(n);
                    exhausted(&code, charge - 1, Basic);
                    exhausted(&code, charge, Memory);
                    halt(&code, HaltReason::StackUnderflow);
                }
            }

            #[test]
            fn existing_memory_mixes_with_zero_filled_log_data() {
                for n in 0..=4 {
                    let mut code = vec![0x61, 0xab, 0xcd, 0x60, 0, 0x52];
                    code.extend(program(n, U256::from(4), U256::from(29)));
                    let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                    assert_eq!(got.result.logs()[0].data.data.as_ref(), [0, 0xab, 0xcd, 0]);
                }
            }

            #[test]
            fn later_failure_discards_earlier_logs() {
                for n in 0..=4 {
                    let mut code = program(n, U256::from(2), U256::ZERO);
                    code.extend(program(n, U256::from(1), U256::MAX));
                    exhausted(&code, 5000, InvalidOperand);
                    let tx = exceptional_creations::deploy(&code, 5000);
                    exceptional_creations::check(
                        database(&[]),
                        tx,
                        HaltReason::OutOfGas(InvalidOperand),
                    );
                }
            }

            #[test]
            fn log_call_and_deployment_matrix_matches_revm() {
                let words = [
                    U256::ZERO,
                    U256::from(1),
                    U256::from(33),
                    U256::from(u32::MAX),
                    U256::from(1u64 << 32),
                    U256::from(u64::MAX),
                    U256::MAX,
                ];
                for n in 0..=4 {
                    for length in words {
                        for offset in words {
                            let code = program(n, length, offset);
                            compare(database(&code), call(), SpecId::CANCUN, MINER);
                            let tx = exceptional_creations::deploy(&code, 20_000);
                            compare(database(&[]), tx, SpecId::CANCUN, MINER);
                        }
                    }
                }
            }
        }

        mod returndata_copy {
            use super::*;
            use revm::context::result::OutOfGasError::{Basic, InvalidOperand, Memory};

            // Leave the single byte AB in the return buffer via STATICCALL to identity.
            fn returned(suffix: &[u8]) -> Vec<u8> {
                let mut code = vec![
                    0x60, 0xab, 0x5f, 0x53, 0x5f, 0x5f, 0x60, 1, 0x5f, 0x60, 4, 0x5a, 0xfa, 0x50,
                ];
                code.extend_from_slice(suffix);
                code
            }

            #[test]
            fn source_and_destination_boundaries_match_revm() {
                // Compare both empty and non-empty buffers, including the
                // distinction between representable and overflowing operands.
                let wide = U256::from(u64::MAX);
                let words = [
                    U256::ZERO,
                    U256::from(1),
                    U256::from(2),
                    wide,
                    wide + U256::from(1),
                    U256::MAX,
                ];
                for full in [false, true] {
                    for length in words {
                        for source in words {
                            for dest in words {
                                let mut code = if full { returned(&[]) } else { Vec::new() };
                                for operand in [length, source, dest] {
                                    code.push(0x7f);
                                    code.extend_from_slice(&operand.to_be_bytes::<32>());
                                }
                                // Return MSIZE so even a zero-cost expansion is visible.
                                code.extend_from_slice(&[
                                    0x3e, 0x59, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3,
                                ]);
                                compare(database(&code), call(), SpecId::CANCUN, MINER);
                            }
                        }
                    }
                }
            }

            #[test]
            fn missing_return_byte() {
                halt(&[0x60, 1, 0x5f, 0x5f, 0x3e], HaltReason::OutOfOffset);
            }

            #[test]
            fn zero_length_past_end() {
                halt(&[0x5f, 0x60, 1, 0x5f, 0x3e], HaltReason::OutOfOffset);
            }

            #[test]
            fn huge_source_is_not_truncated() {
                halt(&[0x5f, 0x5f, 0x19, 0x5f, 0x3e], HaltReason::OutOfOffset);
            }

            #[test]
            fn length_overflow_precedes_bounds() {
                exhausted(&[0x5f, 0x19, 0x5f, 0x19, 0x5f, 0x3e], 500, InvalidOperand);
            }

            #[test]
            fn machine_word_length_checks_source() {
                let mut code = vec![0x67];
                code.extend_from_slice(&u64::MAX.to_be_bytes());
                code.extend_from_slice(&[0x5f, 0x5f, 0x3e]);
                halt(&code, HaltReason::OutOfOffset);
            }

            #[test]
            fn bounds_precede_copy_charge() {
                let mut tx = call();
                tx.gas_limit = 21_007;
                let got = compare(
                    database(&[0x60, 1, 0x5f, 0x5f, 0x3e]),
                    tx,
                    SpecId::CANCUN,
                    MINER,
                );
                assert!(matches!(
                    got.result,
                    ExecutionResult::Halt {
                        reason: HaltReason::OutOfOffset,
                        ..
                    }
                ));
            }

            #[test]
            fn bad_source_precedes_bad_destination() {
                halt(&[0x60, 1, 0x5f, 0x5f, 0x19, 0x3e], HaltReason::OutOfOffset);
            }

            #[test]
            fn missing_byte_discards_prior_store() {
                halt(
                    &[0x60, 1, 0x5f, 0x55, 0x60, 1, 0x5f, 0x5f, 0x3e],
                    HaltReason::OutOfOffset,
                );
            }

            #[test]
            fn zero_length_still_costs_three() {
                exhausted(&[0x5f, 0x5f, 0x5f, 0x3e], 8, Basic);
            }

            #[test]
            fn zero_length_ignores_unrepresentable_destination() {
                let got = compare(
                    database(&[0x5f, 0x5f, 0x5f, 0x19, 0x3e, 0]),
                    call(),
                    SpecId::CANCUN,
                    MINER,
                );
                assert!(got.result.is_success());
            }

            #[test]
            fn zero_length_leaves_memory_empty() {
                let code = [
                    0x5f, 0x5f, 0x61, 1, 0, 0x3e, 0x59, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3,
                ];
                let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                assert_eq!(got.result.output().unwrap().as_ref(), &[0; 32]);
            }

            #[test]
            fn exact_last_byte() {
                let code = returned(&[0x60, 1, 0x5f, 0x60, 32, 0x3e, 0x60, 1, 0x60, 32, 0xf3]);
                let got = compare(database(&code), call(), SpecId::CANCUN, MINER);
                assert_eq!(got.result.output().unwrap().as_ref(), &[0xab]);
            }

            #[test]
            fn empty_at_end() {
                let code = returned(&[0x5f, 0x60, 1, 0x5f, 0x19, 0x3e, 0]);
                assert!(compare(database(&code), call(), SpecId::CANCUN, MINER)
                    .result
                    .is_success());
            }

            #[test]
            fn crossing_end_of_actual_result() {
                halt(
                    &returned(&[0x60, 2, 0x5f, 0x5f, 0x3e]),
                    HaltReason::OutOfOffset,
                );
            }

            #[test]
            fn nonempty_destination_exceeds_machine_word() {
                exhausted(
                    &returned(&[0x60, 1, 0x5f, 0x5f, 0x19, 0x3e]),
                    5000,
                    InvalidOperand,
                );
            }

            #[test]
            fn large_machine_word_destination_exhausts_memory() {
                exhausted(
                    &returned(&[0x60, 1, 0x5f, 0x64, 1, 0, 0, 0, 0, 0x3e]),
                    5000,
                    Memory,
                );
            }
        }

        mod exhaustion {
            use super::exhausted;
            use revm::context::result::OutOfGasError::{Basic, Memory, ReentrancySentry};

            #[test]
            fn sentry_checks_the_stack_first() {
                use super::*;
                let mut tx = call();
                tx.gas_limit = 21_001;
                let got = compare(database(&[0x55]), tx, SpecId::CANCUN, MINER);
                assert!(matches!(
                    got.result,
                    ExecutionResult::Halt {
                        reason: HaltReason::StackUnderflow,
                        ..
                    }
                ));
            }

            #[test]
            fn sentry_boundary() {
                use super::*;
                let code = [0x5f, 0x5f, 0x55];
                for remaining in [2299, 2300, 2301] {
                    let mut tx = call();
                    tx.gas_limit = 21_004 + remaining;
                    let got = compare(database(&code), tx, SpecId::CANCUN, MINER);
                    assert_eq!(got.result.is_success(), remaining > 2300);
                }
            }

            #[test]
            fn exact_budget_revert_has_no_halt_tag() {
                use super::*;
                let mut tx = call();
                tx.gas_limit = 21_008;
                let got = compare(database(&[0x60, 1, 0x5f, 0xfd]), tx, SpecId::CANCUN, MINER);
                assert!(
                    matches!(got.result, ExecutionResult::Revert { gas_used: 21_008, output } if output.as_ref() == [0])
                );
            }

            // PUSH2 + MLOAD cost six gas before expanding. Test both sides of
            // word boundaries and the quadratic term against the pinned engine.
            #[test]
            fn memory_cost_thresholds() {
                use super::*;
                for offset in [
                    0u16, 1, 31, 32, 33, 671, 672, 673, 704, 705, 1024, 8191, 32768, 65535,
                ] {
                    let [hi, lo] = offset.to_be_bytes();
                    let code = [0x61, hi, lo, 0x51];
                    let words = (u64::from(offset) + 32).div_ceil(32);
                    let cost = 6 + 3 * words + words * words / 512;
                    for budget in [5, 6, cost - 1, cost, cost + 1] {
                        let mut tx = call();
                        tx.gas_limit = 21_000 + budget;
                        let got = compare(database(&code), tx, SpecId::CANCUN, MINER);
                        assert_eq!(got.result.is_success(), budget >= cost);
                    }
                }
            }

            #[test]
            fn repeated_access_only_pays_for_new_words() {
                use super::*;
                // Two PUSH0/MLOAD pairs cost 5 each, plus one expansion.
                let mut tx = call();
                tx.gas_limit = 21_013;
                let got = compare(
                    database(&[0x5f, 0x51, 0x5f, 0x51]),
                    tx,
                    SpecId::CANCUN,
                    MINER,
                );
                assert!(got.result.is_success());
            }

            #[test]
            fn extcodecopy_expands_before_access() {
                exhausted(&[0x60, 1, 0x5f, 0x5f, 0x5f, 0x3c], 14, Memory);
            }

            #[test]
            fn call_expansion_precedes_access() {
                for op in [0xf4, 0xfa] {
                    exhausted(&[0x60, 1, 0x5f, 0x5f, 0x5f, 0x5f, 0x5f, op], 15, Memory);
                    exhausted(&[0x60, 1, 0x5f, 0x5f, 0x5f, 0x5f, 0x5f, op], 16, Basic);
                }
                exhausted(
                    &[0x60, 1, 0x5f, 0x5f, 0x5f, 0x5f, 0x5f, 0x5f, 0xf2],
                    17,
                    Memory,
                );
            }

            #[test]
            fn creation_word_then_expansion_then_base_charge() {
                for (code, prefix) in [
                    (&[0x60, 1, 0x5f, 0x5f, 0xf0][..], 7),
                    (&[0x5f, 0x60, 1, 0x5f, 0x5f, 0xf5][..], 9),
                ] {
                    exhausted(code, prefix + 1, Basic);
                    exhausted(code, prefix + 2, Memory);
                    exhausted(code, prefix + 4, Memory);
                    exhausted(code, prefix + 5, Basic);
                }
            }

            #[test]
            fn push1() {
                exhausted(&[0x60, 0x01], 2, Basic);
            }
            #[test]
            fn add() {
                exhausted(&[0x5f, 0x5f, 0x01], 6, Basic);
            }
            #[test]
            fn jumpdest() {
                exhausted(&[0x5f, 0x5b], 2, Basic);
            }
            #[test]
            fn pop() {
                exhausted(&[0x5f, 0x50], 3, Basic);
            }
            #[test]
            fn sload_cold() {
                exhausted(&[0x5f, 0x54], 2101, Basic);
            }
            #[test]
            fn sstore_sentry() {
                exhausted(&[0x5f, 0x5f, 0x55], 2304, ReentrancySentry);
            }
            #[test]
            fn sstore_cold() {
                exhausted(&[0x60, 0x01, 0x5f, 0x55], 22104, Basic);
            }
            #[test]
            fn tstore() {
                exhausted(&[0x5f, 0x5f, 0x5d], 103, Basic);
            }
            #[test]
            fn log_base() {
                exhausted(&[0x5f, 0x5f, 0xa0], 378, Basic);
            }
            #[test]
            fn mload_base() {
                exhausted(&[0x5f, 0x51], 4, Basic);
            }
            #[test]
            fn mload_expand() {
                exhausted(&[0x5f, 0x51], 7, Memory);
            }
            #[test]
            fn mstore_expand() {
                exhausted(&[0x5f, 0x5f, 0x52], 9, Memory);
            }
            #[test]
            fn mstore8_expand() {
                exhausted(&[0x5f, 0x5f, 0x53], 9, Memory);
            }
            #[test]
            fn return_expand() {
                exhausted(&[0x60, 0x01, 0x5f, 0xf3], 7, Memory);
            }
            #[test]
            fn revert_expand() {
                exhausted(&[0x60, 0x01, 0x5f, 0xfd], 7, Memory);
            }
            #[test]
            fn copy_word() {
                exhausted(&[0x60, 0x01, 0x5f, 0x5f, 0x37], 12, Basic);
            }
            #[test]
            fn copy_expand() {
                exhausted(&[0x60, 0x01, 0x5f, 0x5f, 0x37], 15, Memory);
            }
            #[test]
            fn mcopy_expand() {
                exhausted(&[0x60, 0x01, 0x5f, 0x5f, 0x5e], 15, Memory);
            }
            #[test]
            fn log_expand() {
                exhausted(&[0x60, 0x01, 0x5f, 0xa0], 388, Memory);
            }
            #[test]
            fn call_expand() {
                exhausted(
                    &[0x60, 0x01, 0x5f, 0x5f, 0x5f, 0x5f, 0x5f, 0x5f, 0xf1],
                    17,
                    Memory,
                );
            }
            #[test]
            fn after_store() {
                exhausted(&[0x60, 0x01, 0x5f, 0x55, 0x60, 0x02], 22107, Basic);
            }
        }

        #[test]
        fn dispatch_reserved_low_byte() {
            check_opcode_failure(&[0xc], SpecId::CANCUN, HaltReason::OpcodeNotFound);
        }

        #[test]
        fn dispatch_reserved_high_byte() {
            check_opcode_failure(&[0xfb], SpecId::CANCUN, HaltReason::OpcodeNotFound);
        }

        #[test]
        fn dispatch_reserved_after_value_push() {
            check_opcode_failure(
                &[0x60, 0xfe, 0x21],
                SpecId::CANCUN,
                HaltReason::OpcodeNotFound,
            );
        }

        #[test]
        fn dispatch_reserved_after_storage_write() {
            check_opcode_failure(
                &[0x60, 0x1, 0x5f, 0x55, 0xf],
                SpecId::CANCUN,
                HaltReason::OpcodeNotFound,
            );
        }

        #[test]
        fn dispatch_reserved_after_log() {
            check_opcode_failure(
                &[0x5f, 0x5f, 0xa0, 0xaa],
                SpecId::CANCUN,
                HaltReason::OpcodeNotFound,
            );
        }

        #[test]
        fn dispatch_reserved_after_jump() {
            check_opcode_failure(
                &[0x60, 0x4, 0x56, 0xfe, 0x5b, 0xef],
                SpecId::CANCUN,
                HaltReason::OpcodeNotFound,
            );
        }

        #[test]
        fn dispatch_inactive_basefee() {
            check_opcode_failure(&[0x48], SpecId::BERLIN, HaltReason::NotActivated);
        }

        #[test]
        fn dispatch_inactive_push0() {
            check_opcode_failure(&[0x5f], SpecId::LONDON, HaltReason::NotActivated);
        }

        #[test]
        fn dispatch_inactive_blobhash() {
            check_opcode_failure(&[0x49], SpecId::SHANGHAI, HaltReason::NotActivated);
        }

        #[test]
        fn dispatch_inactive_blobbasefee() {
            check_opcode_failure(&[0x4a], SpecId::SHANGHAI, HaltReason::NotActivated);
        }

        #[test]
        fn dispatch_inactive_tload() {
            check_opcode_failure(&[0x5c], SpecId::SHANGHAI, HaltReason::NotActivated);
        }

        #[test]
        fn dispatch_inactive_tstore() {
            check_opcode_failure(&[0x5d], SpecId::SHANGHAI, HaltReason::NotActivated);
        }

        #[test]
        fn dispatch_inactive_mcopy() {
            check_opcode_failure(&[0x5e], SpecId::SHANGHAI, HaltReason::NotActivated);
        }

        #[test]
        fn dispatch_inactive_clz() {
            check_opcode_failure(&[0x1e], SpecId::PRAGUE, HaltReason::NotActivated);
        }

        #[test]
        fn every_unassigned_opcode_matches_revm() {
            for op in 0..=u8::MAX {
                if revm::bytecode::opcode::OpCode::new(op).is_none() {
                    halt(&[op], HaltReason::OpcodeNotFound);
                }
            }
        }

        // REVM checks the instruction table's static charge before calling
        // the handler, including when the current fork disables that handler.
        #[test]
        fn inactive_gas_boundary() {
            use revm::context::result::OutOfGasError;
            use revm::interpreter::{
                host::DummyHost, instruction_table, interpreter::EthInterpreter,
            };
            let table = instruction_table::<EthInterpreter, DummyHost>();
            for (fork, opcodes) in [
                (SpecId::FRONTIER, &[0xf4][..]),
                (SpecId::HOMESTEAD, &[0x3d, 0x3e, 0xfa, 0xfd]),
                (SpecId::BYZANTIUM, &[0x1b, 0x1c, 0x1d, 0x3f, 0xf5]),
                (SpecId::PETERSBURG, &[0x46, 0x47]),
                (SpecId::BERLIN, &[0x48]),
                (SpecId::LONDON, &[0x5f]),
                (SpecId::SHANGHAI, &[0x49, 0x4a, 0x5c, 0x5d, 0x5e]),
                (SpecId::PRAGUE, &[0x1e]),
            ] {
                for &op in opcodes {
                    let cost = table[op as usize].static_gas();
                    for available in cost.saturating_sub(1)..=cost {
                        let mut tx = call();
                        tx.gas_limit = 21_000 + available;
                        let reason = if available < cost {
                            HaltReason::OutOfGas(OutOfGasError::Basic)
                        } else {
                            HaltReason::NotActivated
                        };
                        let got = compare(database(&[op]), tx, fork, MINER);
                        assert_eq!(
                            got.result,
                            ExecutionResult::Halt {
                                reason,
                                gas_used: 21_000 + available
                            },
                            "opcode {op:#x}, available {available}"
                        );
                    }
                }
            }
        }

        #[test]
        fn invalid_fe() {
            halt(&[0xfe], HaltReason::InvalidFEOpcode);
        }
        #[test]
        fn invalid_after_write() {
            halt(&[0x60, 1, 0x5f, 0x55, 0xfe], HaltReason::InvalidFEOpcode);
        }
        #[test]
        fn jump_past_end() {
            halt(&[0x60, 3, 0x56], HaltReason::InvalidJump);
        }
        #[test]
        fn jump_into_immediate() {
            halt(&[0x60, 4, 0x56, 0x60, 0x5b], HaltReason::InvalidJump);
        }
        #[test]
        fn conditional_jump() {
            halt(&[0x60, 1, 0x5f, 0x57], HaltReason::InvalidJump);
        }
        #[test]
        fn wide_jump() {
            halt(&[0x5f, 0x19, 0x56], HaltReason::InvalidJump);
        }
        #[test]
        fn missing_operand() {
            halt(&[0x5f, 1], HaltReason::StackUnderflow);
        }
        #[test]
        fn short_dup() {
            // revm-interpreter 28 maps a failed DUP or SWAP to StackOverflow.
            halt(&[0x5f, 0x81], HaltReason::StackOverflow);
        }
        #[test]
        fn short_swap() {
            halt(&[0x5f, 0x90], HaltReason::StackOverflow);
        }
        #[test]
        fn missing_revert_length() {
            halt(&[0x5f, 0xfd], HaltReason::StackUnderflow);
        }
        #[test]
        fn stack_limit() {
            halt(&[0x5f; 1025], HaltReason::StackOverflow);
        }
        #[test]
        fn empty_revert_at_zero_gas_is_not_a_halt() {
            let mut tx = call();
            tx.gas_limit = 21_004;
            let got = compare(database(&[0x5f, 0x5f, 0xfd]), tx, SpecId::CANCUN, MINER);
            assert!(matches!(
                got.result,
                ExecutionResult::Revert {
                    gas_used: 21_004,
                    ..
                }
            ));
        }
    }

    mod blobs {
        use super::*;
        use revm::{
            context::result::{EVMError, InvalidTransaction},
            primitives::{eip4844::GAS_PER_BLOB, B256},
        };

        fn blob_call() -> TxEnv {
            let mut tx = call();
            tx.tx_type = 3;
            tx.gas_priority_fee = Some(2);
            tx.max_fee_per_blob_gas = 9;
            tx.blob_hashes = vec![B256::repeat_byte(1)];
            tx
        }

        #[test]
        fn settles_at_block_price_and_burns_the_blob_fee() {
            for fork in [SpecId::CANCUN, SpecId::PRAGUE, SpecId::OSAKA] {
                let got = compare(database(&[0]), blob_call(), fork, MINER);
                assert_eq!(got.result.gas_used(), 21_000);
                assert_eq!(got.state[&MINER].info.balance, U256::from(42_000));
                assert_eq!(
                    got.state[&OWNER].info.balance,
                    U256::from(10_000_000 - 44 - 21_000 * 9 - GAS_PER_BLOB)
                );
            }
        }

        #[test]
        fn observes_prepaid_balance_hashes_and_blob_price() {
            let mut tx = blob_call();
            let mut other = B256::repeat_byte(42);
            other[0] = 1;
            tx.blob_hashes.push(other);
            // BALANCE(CALLER), BLOBHASH(1), BLOBBASEFEE, GASPRICE.
            let db = database(&[
                0x33, 0x31, 0x5f, 0x52, 0x60, 1, 0x49, 0x60, 32, 0x52, 0x4a, 0x60, 64, 0x52, 0x3a,
                0x60, 96, 0x52, 0x60, 128, 0x5f, 0xf3,
            ]);
            let make = || {
                Context::mainnet()
                    .modify_cfg_chained(|c| c.spec = SpecId::CANCUN)
                    .modify_block_chained(|b| {
                        b.basefee = 7;
                        b.beneficiary = MINER;
                        b.blob_excess_gas_and_price.as_mut().unwrap().blob_gasprice = 5;
                    })
                    .with_db(db.clone())
            };
            let expected = make().build_mainnet().transact(tx.clone()).unwrap();
            let got = GuillotineMiniEvm::new(make())
                .transact_with_accounting(tx)
                .unwrap();
            assert_eq!(got.result, expected.result);
            let output = got.result.output().unwrap();
            assert_eq!(
                U256::from_be_slice(&output[..32]),
                U256::from(10_000_000 - 44 - 900_000 - 10 * GAS_PER_BLOB)
            );
            assert_eq!(&output[32..64], other.as_slice());
            assert_eq!(U256::from_be_slice(&output[64..96]), U256::from(5));
            assert_eq!(U256::from_be_slice(&output[96..]), U256::from(9));
            assert_eq!(
                got.state[&OWNER].info.balance,
                expected.state[&OWNER].info.balance
            );
        }

        #[test]
        fn reverted_value_does_not_refund_blob_gas() {
            let got = compare(
                database(&[0x5f, 0x5f, 0xfd]),
                blob_call(),
                SpecId::PRAGUE,
                MINER,
            );
            assert!(matches!(got.result, ExecutionResult::Revert { .. }));
            assert_eq!(
                got.state[&OWNER].info.balance,
                U256::from(10_000_000 - got.result.gas_used() * 9 - GAS_PER_BLOB)
            );
            assert_eq!(got.state[&OWNER].info.nonce, 4);
        }

        #[test]
        fn sender_as_beneficiary_recovers_only_execution_tip() {
            let got = compare(database(&[0]), blob_call(), SpecId::CANCUN, OWNER);
            assert_eq!(
                got.state[&OWNER].info.balance,
                U256::from(10_000_000 - 44 - 21_000 * 7 - GAS_PER_BLOB)
            );
        }

        #[test]
        fn exact_maximum_balance_is_enough_even_with_zero_execution_budget() {
            let mut tx = blob_call();
            tx.gas_limit = 21_000;
            tx.value = U256::from(10_000_000 - 21_000 * 11 - 9 * GAS_PER_BLOB);
            let got = compare(database(&[0]), tx, SpecId::CANCUN, MINER);
            assert_eq!(
                got.state[&OWNER].info.balance,
                U256::from(21_000 * 2 + 8 * GAS_PER_BLOB)
            );
        }

        fn rejects(tx: TxEnv, fork: SpecId, max: Option<u64>) -> InvalidTransaction {
            let make = || {
                Context::mainnet()
                    .modify_cfg_chained(|c| {
                        c.spec = fork;
                        c.max_blobs_per_tx = max;
                    })
                    .with_db(database(&[0]))
            };
            let expected = make().build_mainnet().transact(tx.clone()).unwrap_err();
            let mut evm = GuillotineMiniEvm::new(make());
            let original = evm.ctx.tx.clone();
            let actual = evm.transact_with_accounting(tx).unwrap_err();
            assert_eq!(actual, expected);
            assert_eq!(evm.ctx.tx, original);
            assert!(evm
                .transact_with_accounting(call())
                .unwrap()
                .result
                .is_success());
            let EVMError::Transaction(e) = actual else {
                panic!("expected a transaction error")
            };
            e
        }

        #[test]
        fn pre_cancun_rejects_type_three() {
            assert_eq!(
                rejects(blob_call(), SpecId::SHANGHAI, None),
                InvalidTransaction::Eip4844NotSupported
            );
        }

        #[test]
        fn block_price_cannot_exceed_blob_fee_cap() {
            let mut tx = blob_call();
            tx.max_fee_per_blob_gas = 0;
            assert!(matches!(
                rejects(tx, SpecId::CANCUN, None),
                InvalidTransaction::BlobGasPriceGreaterThanMax { .. }
            ));
        }

        #[test]
        fn checks_funds_against_both_caps_before_execution() {
            let mut tx = blob_call();
            tx.value = U256::from(10_000_000 - 100_000 * 11 - 9 * GAS_PER_BLOB + 1);
            assert!(matches!(
                rejects(tx, SpecId::PRAGUE, None),
                InvalidTransaction::LackOfFundForMaxFee { .. }
            ));
        }

        #[test]
        fn respects_configured_count_and_checks_every_version() {
            let mut tx = blob_call();
            tx.blob_hashes.push(B256::repeat_byte(1));
            assert!(matches!(
                rejects(tx.clone(), SpecId::PRAGUE, Some(1)),
                InvalidTransaction::TooManyBlobs { have: 2, max: 1 }
            ));
            tx.blob_hashes[1] = B256::ZERO;
            assert_eq!(
                rejects(tx, SpecId::PRAGUE, Some(2)),
                InvalidTransaction::BlobVersionNotSupported
            );
            let mut tx = blob_call();
            tx.blob_hashes.clear();
            assert_eq!(
                rejects(tx, SpecId::CANCUN, None),
                InvalidTransaction::EmptyBlobs
            );
        }

        #[test]
        fn committing_then_reusing_handle_clears_hashes_and_blob_charges() {
            let code = [0x5f, 0x49, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3];
            let mut evm = GuillotineMiniEvm::new(
                Context::mainnet()
                    .modify_cfg_chained(|c| c.spec = SpecId::CANCUN)
                    .modify_block_chained(|b| {
                        b.basefee = 7;
                        b.beneficiary = MINER;
                    })
                    .with_db(database(&code)),
            );
            let got = evm.transact_with_accounting(blob_call()).unwrap();
            assert_eq!(got.result.output().unwrap().as_ref(), &[1; 32]);
            let remaining = got.state[&OWNER].info.balance;
            evm.ctx.journaled_state.database.commit(got.state);
            let mut tx = call();
            tx.nonce = 4;
            let next = evm.transact_with_accounting(tx).unwrap();
            assert_eq!(next.result.output().unwrap().as_ref(), &[0; 32]);
            assert_eq!(
                next.state[&OWNER].info.balance,
                remaining - U256::from(44 + next.result.gas_used() * 11)
            );
        }
    }

    #[test]
    fn sent_value_and_tip_match_legacy_forks() {
        for fork in [SpecId::BERLIN, SpecId::LONDON, SpecId::CANCUN] {
            compare(database(&[0]), call(), fork, MINER);
        }
    }
    #[test]
    fn dynamic_fee_caps_payment_and_exposes_prepaid_sender() {
        let mut tx = call();
        tx.tx_type = 2;
        tx.gas_priority_fee = Some(2);
        // Return BALANCE(CALLER), GASPRICE, and remaining GAS.
        compare(
            database(&[
                0x33, 0x31, 0x5f, 0x52, 0x3a, 0x60, 32, 0x52, 0x5a, 0x60, 64, 0x52, 0x60, 96, 0x5f,
                0xf3,
            ]),
            tx,
            SpecId::CANCUN,
            MINER,
        );
    }
    #[test]
    fn beneficiary_may_be_sender_or_destination() {
        for miner in [OWNER, CONTRACT] {
            compare(database(&[0]), call(), SpecId::CANCUN, miner);
        }
    }
    #[test]
    fn revert_pays_for_gas_but_returns_value() {
        let got = compare(
            database(&[0x60, 7, 0x5f, 0x55, 0x5f, 0x5f, 0xfd]),
            call(),
            SpecId::CANCUN,
            MINER,
        );
        assert!(matches!(got.result, ExecutionResult::Revert { .. }));
        assert!(got
            .state
            .get(&CONTRACT)
            .is_none_or(|a| a.storage.is_empty()));
    }
    #[test]
    fn init_code_pays_intrinsic_and_preserves_created_address() {
        let mut tx = call();
        tx.kind = TxKind::Create;
        tx.data = Bytes::from_static(&[0x60, 1, 0x5f, 0xf3]);
        compare(database(&[]), tx, SpecId::CANCUN, MINER);
    }
    #[test]
    fn reverted_creation_pays_gas_and_consumes_nonce() {
        let mut tx = call();
        tx.kind = TxKind::Create;
        tx.data = Bytes::from_static(&[0x5f, 0x5f, 0xfd]);
        compare(database(&[]), tx, SpecId::CANCUN, MINER);
    }
    #[test]
    fn calldata_floor_varies_by_fork() {
        let mut tx = call();
        tx.data = Bytes::from(vec![1; 101]);
        for spec in [SpecId::CANCUN, SpecId::PRAGUE] {
            compare(database(&[0]), tx.clone(), spec, MINER);
        }
    }
    #[test]
    fn clearing_storage_caps_refund_across_london() {
        for spec in [SpecId::BERLIN, SpecId::LONDON] {
            let mut db = database(&[0x60, 0, 0x60, 0, 0x55, 0]);
            db.insert_account_storage(CONTRACT, U256::ZERO, U256::from(99))
                .unwrap();
            let got = compare(db, call(), spec, MINER);
            assert_eq!(
                got.state[&CONTRACT].storage[&U256::ZERO].present_value,
                U256::ZERO
            );
        }
    }
    #[test]
    fn committed_nonce_cannot_be_spent_twice() {
        let mut evm = GuillotineMiniEvm::new(Context::mainnet().with_db(database(&[0])));
        let first = evm.transact_with_accounting(call()).unwrap();
        assert_eq!(first, evm.transact_with_accounting(call()).unwrap());
        evm.ctx.journaled_state.database.commit(first.state);
        assert!(evm.transact_with_accounting(call()).is_err());
        let mut tx = call();
        tx.nonce += 1;
        assert_eq!(
            evm.transact_with_accounting(tx).unwrap().state[&OWNER]
                .info
                .nonce,
            5
        );
    }
    #[test]
    fn access_list_price_and_warm_storage_match_berlin() {
        use revm::context_interface::transaction::{AccessList, AccessListItem};
        let mut tx = call();
        tx.tx_type = 1;
        tx.access_list = AccessList(vec![AccessListItem {
            address: CONTRACT,
            storage_keys: vec![Default::default()],
        }]);
        compare(database(&[0x60, 0, 0x54, 0]), tx, SpecId::BERLIN, MINER);
    }

    #[test]
    fn selfdestruct_returning_exact_prepayment_is_kept() {
        // After the call, the target sends back exactly the gas prepayment.
        let mut db = database(&[0x33, 0xff]);
        db.insert_account_info(
            CONTRACT,
            AccountInfo {
                balance: U256::from(1_100_000 - 44),
                ..Default::default()
            }
            .with_code(Bytecode::new_legacy(Bytes::from_static(&[0x33, 0xff]))),
        );
        compare(db, call(), SpecId::CANCUN, MINER);
    }

    #[test]
    fn validation_errors_do_not_replace_the_context_or_charge_fees() {
        use revm::context::result::{EVMError, InvalidTransaction};
        let mut evm = GuillotineMiniEvm::new(Context::mainnet().with_db(database(&[0])));
        let original = evm.ctx.tx.clone();
        let mut tx = call();
        tx.gas_limit = 20_999;
        assert!(matches!(
            evm.transact_with_accounting(tx),
            Err(EVMError::Transaction(
                InvalidTransaction::CallGasCostMoreThanGasLimit { .. }
            ))
        ));
        let mut tx = call();
        tx.tx_type = 2;
        tx.gas_priority_fee = Some(12);
        assert!(matches!(
            evm.transact_with_accounting(tx),
            Err(EVMError::Transaction(
                InvalidTransaction::PriorityFeeGreaterThanMaxFee
            ))
        ));
        let mut tx = call();
        tx.gas_price = 101;
        assert!(matches!(
            evm.transact_with_accounting(tx),
            Err(EVMError::Transaction(
                InvalidTransaction::LackOfFundForMaxFee { .. }
            ))
        ));
        assert_eq!(evm.ctx.tx, original);
        let mut tx = call();
        tx.gas_limit = 21_000;
        let got = evm.transact_with_accounting(tx).unwrap();
        assert_eq!(got.result.gas_used(), 21_000);
        assert_eq!(
            got.state[&OWNER].info.balance,
            U256::from(10_000_000 - 44 - 231_000)
        );
        assert_eq!(evm.ctx.tx, original);
    }

    #[test]
    fn disabled_nonce_check_consumes_database_nonce_and_checks_overflow() {
        use revm::context::result::{EVMError, InvalidTransaction};
        let mut evm = GuillotineMiniEvm::new(
            Context::mainnet()
                .modify_cfg_chained(|cfg| cfg.disable_nonce_check = true)
                .with_db(database(&[0])),
        );
        let mut tx = call();
        tx.nonce = 0;
        assert_eq!(
            evm.transact_with_accounting(tx.clone()).unwrap().state[&OWNER]
                .info
                .nonce,
            4
        );
        evm.ctx.journaled_state.database.insert_account_info(
            OWNER,
            AccountInfo {
                nonce: u64::MAX,
                ..Default::default()
            },
        );
        assert!(matches!(
            evm.transact_with_accounting(tx),
            Err(EVMError::Transaction(
                InvalidTransaction::NonceOverflowInTransaction
            ))
        ));
    }

    #[test]
    fn out_of_gas_spends_full_limit_and_rolls_back_the_transfer() {
        let mut tx = call();
        tx.gas_limit = 21_002;
        let got = GuillotineMiniEvm::new(Context::mainnet().with_db(database(&[0x60, 1])))
            .transact_with_accounting(tx)
            .unwrap();
        assert!(!got.result.is_success());
        assert_eq!(got.result.gas_used(), 21002);
        assert_eq!(
            got.state[&OWNER].info.balance,
            U256::from(10_000_000 - 21002 * 11)
        );
        assert!(!got.state.contains_key(&CONTRACT));
    }
    #[test]
    fn exact_intrinsic_budget_permits_empty_code_and_stop() {
        for code in [&[][..], &[0][..]] {
            let mut tx = call();
            tx.gas_limit = 21_000;
            compare(database(code), tx, SpecId::CANCUN, MINER);
        }
    }

    #[test]
    fn sender_calling_itself_still_spends_fees() {
        let mut tx = call();
        tx.kind = TxKind::Call(OWNER);
        compare(database(&[]), tx, SpecId::CANCUN, MINER);
    }
}

#[test]
fn oversized_block_number_is_rejected_before_call() {
    let mut evm = GuillotineMiniEvm::new(Context::mainnet());
    evm.ctx.block.number = revm::primitives::U256::MAX;
    assert!(evm.transact(TxEnv::default()).is_err());
}
#[test]
fn oversized_block_timestamp_is_rejected_before_creation() {
    let mut evm = GuillotineMiniEvm::new(Context::mainnet());
    evm.ctx.block.timestamp =
        revm::primitives::U256::from(u64::MAX) + revm::primitives::U256::from(1);
    let tx = TxEnv::builder().kind(TxKind::Create).build().unwrap();
    assert!(evm.transact(tx).is_err());
    evm.ctx.block.timestamp = revm::primitives::U256::from(u64::MAX);
    evm.ctx.block.number = revm::primitives::U256::from(u64::MAX);
    assert!(evm.transact(TxEnv::default()).unwrap().result.is_success());
}

/// Run independent handles concurrently and vary allocation sizes between
/// transactions. Each handle must retain only its current input and output.
#[test]
fn independent_handles_reuse_and_release_buffers_across_threads() {
    let start = std::sync::Arc::new(std::sync::Barrier::new(4));
    let mut jobs = Vec::new();
    for marker in 1..=4_u8 {
        let start = start.clone();
        jobs.push(std::thread::spawn(move || {
            start.wait();
            let mut db = InMemoryDB::default();
            // CALLDATACOPY(0, 0, size), RETURN(0, size).
            let code = Bytes::from_static(&[0x36, 0x5f, 0x5f, 0x37, 0x36, 0x5f, 0xf3]);
            db.insert_account_info(
                CONTRACT,
                AccountInfo::default().with_code(Bytecode::new_legacy(code)),
            );
            let mut evm = GuillotineMiniEvm::new(Context::mainnet().with_db(db));
            let request = |byte, len| {
                TxEnv::builder()
                    .kind(TxKind::Call(CONTRACT))
                    .gas_limit(1_000_000)
                    .data(Bytes::from(vec![byte; len]))
                    .build()
                    .unwrap()
            };
            assert!(evm.transact(request(0, 256)).unwrap().result.is_success());

            for len in [1, 4097, 0, 32, 16384, 31, 0, 1] {
                let tx = request(marker, len);
                let expected = tx.data.clone();
                let result = evm.transact(tx).unwrap().result;
                assert!(result.is_success());
                assert_eq!(result.output(), Some(&expected));
            }
        }));
    }
    for job in jobs {
        job.join().unwrap();
    }
}

#[test]
fn lazy_storage_error_recovery_matches_fresh_adapter_and_revm() {
    use revm::{ExecuteEvm, MainBuilder};

    // Read slot 4 before failing on slot 5. Return both words on retry.
    let code = Bytecode::new_raw(Bytes::from_static(&[
        0x60, 4, 0x54, 0x5f, 0x52, // MSTORE(0, SLOAD(4))
        0x60, 5, 0x54, 0x60, 32, 0x52, // MSTORE(32, SLOAD(5))
        0x60, 64, 0x5f, 0xf3, // RETURN(0, 64)
    ]));
    let context = |first: u64, fail| {
        let mut inner = InMemoryDB::default();
        inner.insert_account_info(CONTRACT, AccountInfo::default().with_code(code.clone()));
        for (slot, value) in [(4, first), (5, 0x99)] {
            inner
                .insert_account_storage(CONTRACT, U256::from(slot), U256::from(value))
                .unwrap();
        }
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|block| block.basefee = 0)
            .with_db(FaultyDb {
                inner,
                fail,
                reads: Vec::new(),
            })
    };
    let tx = TxEnv::builder()
        .kind(TxKind::Call(CONTRACT))
        .gas_limit(100_000)
        .build()
        .unwrap();
    let failure = FailMode::Storage(CONTRACT, U256::from(5));
    let mut evm = GuillotineMiniEvm::try_new(context(0x11, failure)).unwrap();
    assert_eq!(
        evm.transact(tx.clone()).unwrap_err(),
        EvmAdapterError::Db(TestDbError("storage failed"))
    );

    // A stale native entry would hide the changed value or reduce cold-read gas.
    let db = &mut evm.ctx.journaled_state.database;
    db.fail = FailMode::None;
    db.inner
        .insert_account_storage(CONTRACT, U256::from(4), U256::from(0x77))
        .unwrap();
    let actual = evm.transact(tx.clone()).unwrap().result;
    let fresh = GuillotineMiniEvm::try_new(context(0x77, FailMode::None))
        .unwrap()
        .transact(tx.clone())
        .unwrap()
        .result;
    let reference = context(0x77, FailMode::None)
        .build_mainnet()
        .transact(tx)
        .unwrap()
        .result;
    let mut expected = [0u8; 64];
    expected[31] = 0x77;
    expected[63] = 0x99;
    assert!(actual.is_success(), "{actual:?}");
    assert_eq!(actual.output().unwrap().as_ref(), expected);
    assert!(fresh.is_success(), "{fresh:?}");
    assert!(reference.is_success(), "{reference:?}");
    assert_eq!(actual.output(), fresh.output());
    assert_eq!(actual.output(), reference.output());
    assert_eq!(actual.gas_used(), fresh.gas_used());
    // REVM includes the intrinsic cost of a call with empty calldata.
    assert_eq!(actual.gas_used() + 21_000, reference.gas_used());
}
