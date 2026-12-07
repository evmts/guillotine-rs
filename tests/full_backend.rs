#![cfg(feature = "full-guillotine")]
use guillotine_rs::{
    full_ffi::{BlockInfo, Call, CallKind, Evm, Options, TierMode, Transaction},
    GuillotineEvm,
};
use revm::{
    context::TxEnv,
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, Bytes, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, ExecuteEvm, MainBuilder, MainContext,
};
#[test]
fn host_storage_and_creation_match_revm() {
    let target = address!("1000000000000000000000000000000000000001");
    for (kind, code, data) in [
        (
            TxKind::Call(target),
            vec![
                0x60, 42, 0x5f, 0x55, 0x5f, 0x54, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3,
            ],
            vec![],
        ),
        (
            TxKind::Create,
            vec![],
            vec![0x60, 1, 0x5f, 0x53, 0x60, 1, 0x5f, 0xf3],
        ),
        (
            TxKind::Call(target),
            vec![0x60, 42, 0x5f, 0x55, 0x5f, 0x5f, 0xfd],
            vec![],
        ),
    ] {
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            target,
            AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from(code))),
        );
        let tx = TxEnv::builder()
            .kind(kind)
            .data(data.into())
            .gas_limit(100_000)
            .gas_price(0)
            .build()
            .unwrap();
        let mut full = GuillotineEvm::new(db.clone(), BlockInfo::default());
        let actual = full.transact(tx.clone()).unwrap();
        let mut oracle = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::OSAKA)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db)
            .build_mainnet();
        let expected = oracle.transact(tx.clone()).unwrap();
        assert_eq!(actual.result.success(), expected.result.is_success());
        assert_eq!(
            actual.result.output(),
            expected.result.output().unwrap().as_ref()
        );
        assert_eq!(
            tx.gas_limit - actual.result.gas_left(),
            expected.result.gas_used()
        );
        assert_eq!(actual.result.logs(), expected.result.logs());
        for (address, account) in &actual.state {
            let expected = &expected.state[address];
            assert_eq!(account.info.balance, expected.info.balance);
            assert_eq!(account.info.nonce, expected.info.nonce);
            assert_eq!(account.info.code_hash, expected.info.code_hash);
            for (key, slot) in &account.storage {
                assert_eq!(slot.present_value, expected.storage[key].present_value);
            }
        }
        // Compare committed post-state across every address/slot the oracle reports,
        // including expected writes absent from the adapter's diff.
        {
            use revm::database_interface::{Database, DatabaseCommit};
            let mut actual_db = full.db.clone();
            let mut expected_db = full.db.clone();
            actual_db.commit(actual.state.clone());
            expected_db.commit(expected.state.clone());
            for (address, account) in &expected.state {
                let a = actual_db.basic(*address).unwrap();
                let e = expected_db.basic(*address).unwrap();
                assert_eq!(
                    a.as_ref().map(|a| (a.balance, a.nonce, a.code_hash)),
                    e.as_ref().map(|a| (a.balance, a.nonce, a.code_hash))
                );
                for key in account.storage.keys() {
                    assert_eq!(
                        actual_db.storage(*address, *key).unwrap(),
                        expected_db.storage(*address, *key).unwrap()
                    );
                }
            }
        }
        // Uncommitted state must never survive a call.
        let again = full.transact(tx).unwrap();
        assert_eq!(actual.result.output(), again.result.output());
    }
}
#[test]
fn tiers_create2_and_parallel_block() {
    for tier in [TierMode::Tier0, TierMode::Tier1, TierMode::Jit] {
        let mut evm = Evm::new(
            &BlockInfo::default(),
            Options {
                tier,
                hot_threshold: 1,
                fusion: true,
            },
        )
        .unwrap();
        let init = [0x60, 1, 0x5f, 0x53, 0x60, 1, 0x5f, 0xf3];
        let r = evm
            .call(&Call {
                caller: [1; 20],
                to: [0; 20],
                value: [0; 32],
                input: &init,
                gas: 100_000,
                kind: CallKind::Create2,
                salt: [7; 32],
            })
            .unwrap();
        assert!(r.success(), "{}", r.error_message());
        assert_eq!(evm.code(r.created_address().unwrap()).unwrap(), [1]);
    }
    let mut parallel = Evm::new(&BlockInfo::default(), Options::default()).unwrap();
    let mut serial = Evm::new(&BlockInfo::default(), Options::default()).unwrap();
    for evm in [&mut parallel, &mut serial] {
        evm.set_balance([1; 20], U256::from(100).to_be_bytes())
            .unwrap();
    }
    let txs: Vec<_> = (0..4)
        .map(|nonce| Transaction {
            from: [1; 20],
            to: Some([2; 20]),
            nonce: Some(nonce),
            value: U256::from(1).to_be_bytes(),
            ..Default::default()
        })
        .collect();
    let expected: Vec<_> = txs
        .iter()
        .map(|tx| serial.execute_tx(tx).unwrap())
        .collect();
    let result = parallel.execute_block_parallel(&txs, 2).unwrap();
    for (r, e) in result.results().iter().zip(expected) {
        assert_eq!(r.success, e.success());
        assert_eq!(r.gas_left, e.gas_left());
    }
    for address in [[1; 20], [2; 20]] {
        assert_eq!(
            parallel.balance(address).unwrap(),
            serial.balance(address).unwrap()
        );
        assert_eq!(
            parallel.nonce(address).unwrap(),
            serial.nonce(address).unwrap()
        );
    }
    assert!(parallel.execute_block_parallel(&txs, 0).is_err());
}

#[test]
fn callbacks_preserve_database_errors_and_panics() {
    use guillotine_rs::full_evm::Error;
    use revm::{
        database_interface::{DBErrorMarker, Database},
        primitives::{Address, B256},
    };
    #[derive(Debug)]
    struct DbError;
    impl std::fmt::Display for DbError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "injected database failure")
        }
    }
    impl std::error::Error for DbError {}
    impl DBErrorMarker for DbError {}
    struct BadDb {
        panic: bool,
    }
    impl Database for BadDb {
        type Error = DbError;
        fn basic(&mut self, _: Address) -> Result<Option<AccountInfo>, DbError> {
            if self.panic {
                panic!("injected callback panic")
            } else {
                Err(DbError)
            }
        }
        fn storage(&mut self, _: Address, _: U256) -> Result<U256, DbError> {
            Err(DbError)
        }
        fn code_by_hash(&mut self, _: B256) -> Result<Bytecode, DbError> {
            Err(DbError)
        }
        fn block_hash(&mut self, _: u64) -> Result<B256, DbError> {
            Err(DbError)
        }
    }
    for panic in [false, true] {
        let mut evm = GuillotineEvm::new(BadDb { panic }, BlockInfo::default());
        let result = evm.transact(TxEnv::default());
        if panic {
            assert!(matches!(result, Err(Error::CallbackPanic)));
        } else {
            assert!(matches!(result, Err(Error::Database(_))));
        }
    }
}

#[test]
fn jit_executes_deployed_code_and_extensions_reset() {
    let mut evm = Evm::new(
        &BlockInfo::default(),
        Options {
            tier: TierMode::Jit,
            hot_threshold: 1,
            fusion: true,
        },
    )
    .unwrap();
    evm.set_code([2; 20], &[0x60, 42, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3])
        .unwrap();
    let call = Call {
        caller: [1; 20],
        to: [2; 20],
        value: [0; 32],
        input: &[],
        gas: 100_000,
        kind: CallKind::Call,
        salt: [0; 32],
    };
    for _ in 0..3 {
        let result = evm.call(&call).unwrap();
        assert!(result.success());
        assert_eq!(result.output()[31], 42);
    }
    if Evm::jit_supported() {
        let stats = evm.jit_stats().unwrap();
        assert!(stats.native_frames > 0, "{stats:?}");
        assert_eq!(stats.compile_failures, 0);
    }
    evm.set_code([2; 20], &[0x5f, 0x49, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3])
        .unwrap();
    evm.set_blob_hashes(&[[1; 32]]).unwrap();
    assert_eq!(evm.call(&call).unwrap().output(), [1; 32]);
    evm.set_blob_hashes(&[]).unwrap();
    assert_eq!(evm.call(&call).unwrap().output(), [0; 32]);
    evm.set_access_list(&[([2; 20], vec![[0; 32]])]).unwrap();
    evm.set_access_list(&[]).unwrap();
    evm.set_authorization_list(&[]).unwrap();
}

#[test]
fn committed_value_transfer_matches_revm() {
    let sender = address!("1000000000000000000000000000000000000001");
    let receiver = address!("2000000000000000000000000000000000000002");
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        sender,
        AccountInfo {
            balance: U256::from(1_000_000),
            ..Default::default()
        },
    );
    let mut full = GuillotineEvm::new(db.clone(), BlockInfo::default());
    let mut oracle = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::OSAKA)
        .modify_block_chained(|b| b.basefee = 0)
        .with_db(db)
        .build_mainnet();
    for nonce in 0..2 {
        let tx = TxEnv::builder()
            .caller(sender)
            .kind(TxKind::Call(receiver))
            .nonce(nonce)
            .value(U256::from(10))
            .gas_price(1)
            .gas_limit(100_000)
            .build()
            .unwrap();
        let expected = oracle.transact(tx.clone()).unwrap();
        let actual = full.transact(tx.clone()).unwrap();
        assert!(actual.result.success());
        assert_eq!(
            tx.gas_limit - actual.result.gas_left(),
            expected.result.gas_used()
        );
        for (address, account) in &expected.state {
            if account.is_touched() {
                let got = &actual.state[address];
                assert_eq!(got.info.balance, account.info.balance);
                assert_eq!(got.info.nonce, account.info.nonce);
            }
        }
        use revm::database_interface::DatabaseCommit;
        oracle.ctx.journaled_state.database.commit(expected.state);
        full.transact_commit(tx).unwrap();
    }
}
