//! State returned after a nested creation must describe the deployed contract.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::{result::ResultAndState, TxEnv},
    database::InMemoryDB,
    database_interface::DatabaseCommit,
    primitives::{address, hardfork::SpecId, keccak256, Address, TxKind, B256, U256},
    state::{AccountInfo, Bytecode, EvmState},
    Context, ExecuteEvm, MainBuilder, MainContext,
};

const SENDER: Address = address!("a94f5374fce5edbc8e2a8697c15331677e6ebf0b");
const FACTORY: Address = address!("1000000000000000000000000000000000000000");
const CREATE: u8 = 0xf0;
const CREATE2: u8 = 0xf5;
const SALT: u8 = 7;

/// Return the word 42.
const RUNTIME: [u8; 8] = [0x60, 42, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3];

/// Deploy `RUNTIME`. Exactly 16 bytes long.
fn init_code() -> Vec<u8> {
    [
        &[0x67][..],
        &RUNTIME,
        &[0x5f, 0x52, 0x60, 8, 0x60, 24, 0xf3],
    ]
    .concat()
}

/// Run `init` (at most 32 bytes) `repeats` times; return the last CREATE result.
fn setup(op: u8, init: &[u8], repeats: usize, value: u8) -> InMemoryDB {
    assert!(init.len() <= 32);
    let len = init.len() as u8;
    let mut code = vec![0x5f + len]; // PUSH<len>
    code.extend(init);
    code.extend([0x5f, 0x52]);
    for _ in 0..repeats {
        if op == CREATE2 {
            code.extend([0x60, SALT]);
        }
        code.extend([0x60, len, 0x60, 32 - len, 0x60, value, op]);
        // Keep the result at 32 so the init code at 0 survives.
        code.extend([0x60, 32, 0x52]);
    }
    code.extend([0x60, 32, 0x60, 32, 0xf3]);

    let mut db = InMemoryDB::default();
    db.insert_account_info(SENDER, AccountInfo::from_balance(U256::from(1_000_000)));
    db.insert_account_info(
        FACTORY,
        AccountInfo {
            nonce: 1,
            balance: U256::from(100),
            ..Default::default()
        }
        .with_code(Bytecode::new_raw(code.into())),
    );
    db
}

fn custom_address(op: u8, init: &[u8]) -> Address {
    if op == CREATE2 {
        FACTORY.create2(B256::from(U256::from(SALT)), keccak256(init))
    } else {
        FACTORY.create(1)
    }
}

fn address_word(address: Address) -> U256 {
    U256::from_be_slice(address.as_slice())
}

fn factory_nonce(outcome: &ResultAndState) -> u64 {
    outcome.state[&FACTORY].info.nonce
}

fn created_address(op: u8) -> Address {
    custom_address(op, &init_code())
}

fn database(op: u8, value: u8) -> InMemoryDB {
    setup(op, &init_code(), 1, value)
}

fn transact(native: bool, db: &InMemoryDB, to: Address) -> ResultAndState {
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| {
            cfg.spec = SpecId::CANCUN;
            // Sender nonce accounting is not under test.
            cfg.disable_nonce_check = true;
        })
        .modify_block_chained(|block| block.basefee = 0)
        .with_db(db.clone());
    let tx = TxEnv::builder()
        .caller(SENDER)
        .kind(TxKind::Call(to))
        .gas_limit(1_000_000)
        .gas_price(0)
        .build()
        .unwrap();
    let outcome = if native {
        GuillotineMiniEvm::try_new(ctx)
            .unwrap()
            .transact(tx)
            .unwrap()
    } else {
        ctx.build_mainnet().transact(tx).unwrap()
    };
    assert!(outcome.result.is_success(), "{:?}", outcome.result);
    outcome
}

fn output_word(outcome: &ResultAndState) -> U256 {
    U256::from_be_slice(outcome.result.output().unwrap())
}

/// Balance, nonce and code hash.
fn metadata(state: &EvmState, address: Address) -> Option<(U256, u64, B256)> {
    state.get(&address).map(|account| {
        let info = &account.info;
        (info.balance, info.nonce, info.code_hash)
    })
}

#[test]
fn nested_creation_returns_code_and_nonces() {
    for op in [CREATE, CREATE2] {
        // Without an endowment, no balance change can add the account.
        for value in [0, 1] {
            let label = format!("{op:#x} with value {value}");
            let db = database(op, value);
            let created = created_address(op);
            let expected = transact(false, &db, FACTORY);
            let actual = transact(true, &db, FACTORY);

            // Both engines agree that the creation succeeded.
            let address = U256::from_be_slice(created.as_slice());
            assert_eq!(output_word(&expected), address, "{label}: REVM");
            assert_eq!(output_word(&actual), address, "{label}: adapter");

            assert_eq!(
                metadata(&expected.state, created),
                Some((U256::from(value), 1, keccak256(RUNTIME))),
                "{label}: REVM created account"
            );
            for account in [created, FACTORY] {
                assert_eq!(
                    metadata(&actual.state, account),
                    metadata(&expected.state, account),
                    "{label}: account {account}"
                );
            }
        }
    }
}

/// Call the factory, the deployed contract, then the factory again,
/// committing each result.
fn committed_outputs(native: bool, op: u8) -> [U256; 3] {
    let mut db = database(op, 1);
    [FACTORY, created_address(op), FACTORY].map(|to| {
        let outcome = transact(native, &db, to);
        let word = output_word(&outcome);
        db.commit(outcome.state);
        word
    })
}

#[test]
fn nested_creation_survives_commit() {
    for op in [CREATE, CREATE2] {
        let second = if op == CREATE {
            // The factory nonce advanced, so the address changes.
            U256::from_be_slice(FACTORY.create(2).as_slice())
        } else {
            // The same salt and init code collide with the first contract.
            U256::ZERO
        };
        let expected = [
            U256::from_be_slice(created_address(op).as_slice()),
            U256::from(42),
            second,
        ];
        assert_eq!(committed_outputs(false, op), expected, "{op:#x}: REVM");
        assert_eq!(committed_outputs(true, op), expected, "{op:#x}: adapter");
    }
}

#[test]
fn empty_deployment_creates_a_codeless_account() {
    for op in [CREATE2, CREATE] {
        // No init code, STOP, and RETURN(0, 0) all deploy empty code.
        for init in [&[][..], &[0x00], &[0x5f, 0x5f, 0xf3]] {
            let db = setup(op, init, 1, 0);
            let created = custom_address(op, init);
            for native in [false, true] {
                let label = format!("{op:#x} init {init:x?} native={native}");
                let outcome = transact(native, &db, FACTORY);
                assert_eq!(output_word(&outcome), address_word(created), "{label}");
                assert_eq!(
                    metadata(&outcome.state, created),
                    Some((U256::ZERO, 1, keccak256(b""))),
                    "{label}"
                );
                assert!(outcome.state[&created].is_created());
                assert_eq!(factory_nonce(&outcome), 2, "{label}");
            }
        }
    }
}

#[test]
fn failed_deployment_rolls_back_the_child_but_not_the_factory_nonce() {
    // SSTORE(1, 42), then REVERT(0, 0) or INVALID.
    let revert = [0x60, 42, 0x60, 1, 0x55, 0x5f, 0x5f, 0xfd];
    let invalid = [0x60, 42, 0x60, 1, 0x55, 0xfe];
    for op in [CREATE2, CREATE] {
        for init in [&revert[..], &invalid] {
            let db = setup(op, init, 1, 0);
            let created = custom_address(op, init);
            for native in [false, true] {
                let label = format!("{op:#x} init {init:x?} native={native}");
                let outcome = transact(native, &db, FACTORY);
                assert_eq!(output_word(&outcome), U256::ZERO, "{label}");
                assert_eq!(factory_nonce(&outcome), 2, "{label}");
                // An engine may omit the child or report it as empty.
                assert!(
                    outcome.state.get(&created).is_none_or(|account| {
                        account.info.is_empty()
                            && account.storage.values().all(|s| s.present_value.is_zero())
                    }),
                    "{label}"
                );
            }
        }
    }
}

#[test]
fn constructor_storage_survives_commit() {
    // Runtime: return SLOAD(1).
    let runtime = [0x60, 1, 0x54, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3];
    // Constructor: SSTORE(1, 42), then deploy the runtime.
    let init = [
        &[0x60, 42, 0x60, 1, 0x55, 0x68][..],
        &runtime,
        &[0x5f, 0x52, 0x60, 9, 0x60, 23, 0xf3],
    ]
    .concat();
    for op in [CREATE2, CREATE] {
        let created = custom_address(op, &init);
        for native in [false, true] {
            let label = format!("{op:#x} native={native}");
            let mut db = setup(op, &init, 1, 0);
            let outcome = transact(native, &db, FACTORY);
            assert_eq!(output_word(&outcome), address_word(created), "{label}");
            let slot = outcome.state[&created].storage.get(&U256::from(1));
            assert_eq!(
                slot.map(|s| s.present_value),
                Some(U256::from(42)),
                "{label}"
            );

            db.commit(outcome.state);
            let read = transact(native, &db, created);
            assert_eq!(output_word(&read), U256::from(42), "{label}");
        }
    }
}

#[test]
fn repeated_creates_increment_the_factory_nonce_each_time() {
    let success = init_code();
    let revert = [0x5f, 0x5f, 0xfd];
    for (init, last) in [
        (&success[..], address_word(FACTORY.create(3))),
        (&revert[..], U256::ZERO),
    ] {
        let db = setup(CREATE, init, 3, 0);
        for native in [false, true] {
            let label = format!("init {init:x?} native={native}");
            let outcome = transact(native, &db, FACTORY);
            assert_eq!(output_word(&outcome), last, "{label}");
            assert_eq!(factory_nonce(&outcome), 4, "{label}");
            if !last.is_zero() {
                for nonce in 1..=3 {
                    assert_eq!(
                        metadata(&outcome.state, FACTORY.create(nonce)),
                        Some((U256::ZERO, 1, keccak256(RUNTIME))),
                        "{label}: child {nonce}"
                    );
                }
            }
        }
    }
}

#[test]
fn constructor_starts_with_empty_storage_and_preserves_prefunding() {
    // Copy the initial slot 1 into slot 2, then write 42 to slot 1.
    let init = [0x60, 1, 0x54, 0x60, 2, 0x55, 0x60, 42, 0x60, 1, 0x55, 0];
    for op in [CREATE, CREATE2] {
        let addr = custom_address(op, &init);
        for native in [false, true] {
            let mut db = setup(op, &init, 1, 2);
            db.insert_account_info(addr, AccountInfo::from_balance(U256::from(7)));
            db.insert_account_storage(addr, U256::from(1), U256::from(42))
                .unwrap();
            let outcome = transact(native, &db, FACTORY);
            let child = &outcome.state[&addr];
            assert!(child.is_created(), "native={native}");
            assert_eq!(child.info.balance, U256::from(9));
            db.commit(outcome.state);
            let slots = &db.cache.accounts[&addr].storage;
            let value = |n: u64| slots.get(&U256::from(n)).copied().unwrap_or_default();
            assert_eq!(value(1), U256::from(42), "native={native}");
            assert_eq!(value(2), U256::ZERO, "native={native}");
        }
    }
}

#[test]
fn creation_collision_only_spends_the_factory_nonce() {
    for op in [CREATE, CREATE2] {
        let addr = created_address(op);
        let mut db = database(op, 3);
        let existing = AccountInfo {
            balance: U256::from(9),
            nonce: 1,
            ..Default::default()
        };
        db.insert_account_info(addr, existing);
        for native in [false, true] {
            let outcome = transact(native, &db, FACTORY);
            assert!(output_word(&outcome).is_zero());
            assert_eq!(factory_nonce(&outcome), 2);
            assert_eq!(outcome.state[&FACTORY].info.balance, U256::from(100));
            if let Some(account) = outcome.state.get(&addr) {
                assert!(!account.is_created());
                assert_eq!(account.info.balance, U256::from(9));
                assert_eq!(account.info.nonce, 1);
            }
        }
    }
}

proptest::proptest! {
    #[test]
    fn deployment_metadata_matches_revm(
        salted in proptest::bool::ANY,
        funds in 0u8..=100,
        prefund in 0u64..=1_000_000,
        runtime in proptest::collection::vec(proptest::num::u8::ANY, 0..=23),
    ) {
        let op = if salted { CREATE2 } else { CREATE };
        let len = runtime.len() as u8;
        let mut init = vec![0x5f + len];
        init.extend(&runtime);
        init.extend([0x5f, 0x52, 0x60, len, 0x60, 32 - len, 0xf3]);
        let addr = custom_address(op, &init);
        let mut db = setup(op, &init, 1, funds);
        db.insert_account_info(addr, AccountInfo::from_balance(U256::from(prefund)));
        let expected = transact(false, &db, FACTORY);
        let actual = transact(true, &db, FACTORY);
        proptest::prop_assert_eq!(output_word(&actual), output_word(&expected));
        proptest::prop_assert_eq!(metadata(&actual.state, FACTORY), metadata(&expected.state, FACTORY));
        if runtime.first() == Some(&0xef) {
            proptest::prop_assert!(output_word(&actual).is_zero());
            proptest::prop_assert!(!actual.state.contains_key(&addr));
        } else {
            proptest::prop_assert_eq!(metadata(&actual.state, addr), metadata(&expected.state, addr));
            let child = &actual.state[&addr];
            proptest::prop_assert!(child.is_created() && child.is_touched());
            proptest::prop_assert_eq!(child.info.code.as_ref().unwrap().original_byte_slice(), runtime.as_slice());
        }
    }
}

/// The synchronous C interface also accepts preloaded slots without a DB callback.
#[test]
fn a_constructor_cannot_see_a_preloaded_slot() {
    use guillotine_rs::guillotine_mini::ffi;
    let child = FACTORY.create(1);
    // Write SLOAD(1) to slot 2, and a success marker to slot 3.
    let init = [0x60, 1, 0x54, 0x60, 2, 0x55, 0x60, 1, 0x60, 3, 0x55];
    let mut code = vec![0x6a];
    code.extend(init);
    code.extend([0x5f, 0x52, 0x60, 11, 0x60, 21, 0x5f, CREATE, 0]);
    let word = |n: u64| U256::from(n).to_be_bytes::<32>();
    // SAFETY: fixed-size addresses and words, live input slices and a
    // private result buffer. All calls are synchronous on this owned handle.
    unsafe {
        let h = ffi::evm_create(b"Cancun".as_ptr(), 6, 0);
        assert!(!h.is_null());
        assert!(ffi::evm_set_nonce(h, FACTORY.as_ptr(), 1));
        assert!(ffi::evm_set_storage(
            h,
            child.as_ptr(),
            word(1).as_ptr(),
            word(42).as_ptr()
        ));
        assert!(ffi::evm_set_bytecode(h, code.as_ptr(), code.len()));
        assert!(ffi::evm_set_execution_context(
            h,
            1_000_000,
            SENDER.as_ptr(),
            FACTORY.as_ptr(),
            word(0).as_ptr(),
            [].as_ptr(),
            0
        ));
        assert!(ffi::evm_execute(h));
        let slots = [1, 2, 3].map(|n| {
            let mut result = [0; 32];
            assert!(ffi::evm_get_storage(
                h,
                child.as_ptr(),
                word(n).as_ptr(),
                result.as_mut_ptr()
            ));
            U256::from_be_bytes(result)
        });
        ffi::evm_destroy(h);
        assert_eq!(slots, [U256::ZERO, U256::ZERO, U256::from(1)]);
    }
}
