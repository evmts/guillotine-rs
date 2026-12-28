//! Compare EIP-7702 authorization lists with REVM, including the committed state.

use guillotine_rs::GuillotineMiniEvm;
use proptest::prelude::*;
use revm::{
    context::{
        either::Either,
        result::{EVMError, ExecutionResult, InvalidTransaction},
        transaction::{
            AccessListItem, Authorization, RecoveredAuthority, RecoveredAuthorization,
            SignedAuthorization,
        },
        TxEnv,
    },
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, uint, Address, Bytes, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, DatabaseCommit, DatabaseRef, ExecuteEvm, MainBuilder, MainContext,
};

const OWNER: Address = Address::repeat_byte(0x11);
const ALICE: Address = Address::repeat_byte(0x22);
const ABSENT: Address = Address::repeat_byte(0x33);
const MINER: Address = Address::repeat_byte(0x44);
const DELEGATED: Address = Address::repeat_byte(0x55);
const WRITER: Address = Address::repeat_byte(0x61);
const REVERTER: Address = Address::repeat_byte(0x62);
const HALTER: Address = Address::repeat_byte(0x63);
const FACTORY: Address = Address::repeat_byte(0x64);
const INSPECTOR: Address = Address::repeat_byte(0x65);
const CALLER: Address = Address::repeat_byte(0x66);
const CLEARER: Address = Address::repeat_byte(0x67);
const DESTROYER: Address = Address::repeat_byte(0x68);
const PRECOMPILE: Address = Address::with_last_byte(4);
const FRESH: Address = Address::repeat_byte(0x7f);

const ACCOUNTS: [Address; 15] = [
    OWNER, ALICE, ABSENT, MINER, DELEGATED, WRITER, REVERTER, HALTER, FACTORY, INSPECTOR, CALLER,
    CLEARER, DESTROYER, PRECOMPILE, FRESH,
];
const AUTHORITIES: [Address; 7] = [OWNER, ALICE, ABSENT, MINER, DELEGATED, WRITER, FRESH];

type Signed = Either<SignedAuthorization, RecoveredAuthorization>;

fn authorize(authority: Address, target: Address, nonce: u64) -> Signed {
    on_chain(1, authority, target, nonce)
}

fn on_chain(chain: u64, authority: Address, target: Address, nonce: u64) -> Signed {
    let inner = Authorization {
        chain_id: U256::from(chain),
        address: target,
        nonce,
    };
    Either::Right(RecoveredAuthorization::new_unchecked(
        inner,
        RecoveredAuthority::Valid(authority),
    ))
}

/// Record the code size, code hash, balance and warm access cost of each account.
fn inspector() -> Vec<u8> {
    let mut code = Vec::new();
    let mut slot = 0;
    for account in [ALICE, ABSENT, DELEGATED, FRESH] {
        // GAS, BALANCE, POP, GAS, SWAP1, SUB, then store the difference.
        code.extend([0x5a, 0x73]);
        code.extend_from_slice(account.as_slice());
        code.extend([0x31, 0x50, 0x5a, 0x90, 0x03, 0x60, slot, 0x55]);
        for op in [0x3b, 0x3f, 0x31] {
            slot += 1;
            code.push(0x73);
            code.extend_from_slice(account.as_slice());
            code.extend([op, 0x60, slot, 0x55]);
        }
        slot += 1;
    }
    code
}

/// Call each authority with one wei and keep the success flags.
fn call_all() -> Vec<u8> {
    let mut code = Vec::new();
    for (slot, account) in [ALICE, ABSENT, DELEGATED, OWNER].into_iter().enumerate() {
        code.extend([0x60, 0, 0x60, 0, 0x60, 0, 0x60, 0, 0x60, 1, 0x73]);
        code.extend_from_slice(account.as_slice());
        code.extend([0x61, 0xff, 0xff, 0xf1, 0x60, slot as u8, 0x55]);
    }
    code
}

fn database() -> InMemoryDB {
    let mut db = InMemoryDB::default();
    let mut put = |address, balance: u64, nonce, code: Bytecode| {
        let info = AccountInfo {
            balance: U256::from(balance),
            nonce,
            ..Default::default()
        };
        db.insert_account_info(address, info.with_code(code));
    };
    put(OWNER, 1_000_000_000_000, 3, Bytecode::default());
    put(ALICE, 50, 7, Bytecode::default());
    put(MINER, 9, 0, Bytecode::default());
    put(DELEGATED, 60, 2, Bytecode::new_eip7702(WRITER));
    let mut destroyer = vec![0x73];
    destroyer.extend_from_slice(ABSENT.as_slice());
    destroyer.push(0xff);
    for (address, code) in [
        // sstore(0, caller), sstore(1, add(1, sload(1)))
        (
            WRITER,
            vec![
                0x33, 0x60, 0, 0x55, 0x60, 1, 0x54, 0x60, 1, 0x01, 0x60, 1, 0x55,
            ],
        ),
        (
            REVERTER,
            vec![0x60, 1, 0x60, 0, 0x55, 0x60, 0, 0x60, 0, 0xfd],
        ),
        (HALTER, vec![0x60, 1, 0x60, 0, 0x55, 0xfe]),
        // create(0, 0, 0) and keep the address
        (
            FACTORY,
            vec![0x60, 0, 0x60, 0, 0x60, 0, 0xf0, 0x60, 2, 0x55],
        ),
        (INSPECTOR, inspector()),
        (CALLER, call_all()),
        // sstore(9, 0) earns an execution refund
        (CLEARER, vec![0x60, 0, 0x60, 9, 0x55]),
        (DESTROYER, destroyer),
    ] {
        put(address, 10, 1, Bytecode::new_legacy(code.into()));
    }
    for account in ACCOUNTS {
        db.insert_account_storage(account, U256::from(9), U256::from(5))
            .unwrap();
    }
    // The slot above creates these two accounts. Remove them again.
    db.cache.accounts.remove(&ABSENT);
    db.cache.accounts.remove(&FRESH);
    db.cache.accounts.remove(&PRECOMPILE);
    db
}

fn transaction(to: Address, list: Vec<Signed>) -> TxEnv {
    TxEnv {
        tx_type: 4,
        caller: OWNER,
        gas_limit: 1_000_000,
        gas_price: 20,
        gas_priority_fee: Some(3),
        kind: TxKind::Call(to),
        nonce: 3,
        chain_id: Some(1),
        authorization_list: list,
        ..Default::default()
    }
}

type Outcome = Result<(ExecutionResult, InMemoryDB), EVMError<std::convert::Infallible>>;

fn run(db: &InMemoryDB, tx: &TxEnv, spec: SpecId) -> (Outcome, Outcome) {
    let make = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .modify_block_chained(|block| {
                block.gas_limit = 30_000_000;
                block.basefee = 7;
                block.beneficiary = MINER;
            })
            .with_db(db.clone())
    };
    let commit = |out: revm::context::result::ResultAndState| {
        let mut db = db.clone();
        db.commit(out.state);
        (out.result, db)
    };
    let expected = make().build_mainnet().transact(tx.clone()).map(commit);
    let actual = GuillotineMiniEvm::try_new(make())
        .unwrap()
        .transact_with_accounting(tx.clone())
        .map(commit);
    (actual, expected)
}

fn compare(tx: &TxEnv, spec: SpecId) -> Outcome {
    compare_on(&database(), tx, spec)
}

/// Require the same result and the same committed accounts, code and storage.
fn compare_on(db: &InMemoryDB, tx: &TxEnv, spec: SpecId) -> Outcome {
    let (actual, expected) = run(db, tx, spec);
    match (&actual, &expected) {
        (Ok((result, db)), Ok((wanted, reference))) => {
            assert_eq!(result, wanted, "{tx:?}");
            let children = (0..12).flat_map(|n| ACCOUNTS.map(|a| a.create(n)));
            for address in ACCOUNTS.into_iter().chain(children) {
                let read = |db: &InMemoryDB| {
                    // EIP-161 treats a touched empty account as absent.
                    let stored = db
                        .basic_ref(address)
                        .unwrap()
                        .filter(|info| !info.is_empty());
                    stored.map(|info| {
                        let code = db.code_by_hash_ref(info.code_hash).unwrap();
                        (info.balance, info.nonce, info.code_hash, code)
                    })
                };
                assert_eq!(read(db), read(reference), "{address} in {tx:?}");
                for slot in (0..17).map(U256::from) {
                    assert_eq!(
                        db.storage_ref(address, slot).unwrap(),
                        reference.storage_ref(address, slot).unwrap(),
                        "{address} slot {slot} in {tx:?}"
                    );
                }
            }
        }
        (Err(error), Err(wanted)) => assert_eq!(error, wanted),
        _ => panic!("{actual:?} but REVM returned {expected:?}"),
    }
    actual
}

fn same(to: Address, list: Vec<Signed>) -> (ExecutionResult, InMemoryDB) {
    let tx = transaction(to, list);
    compare(&tx, SpecId::OSAKA).unwrap();
    compare(&tx, SpecId::PRAGUE).unwrap()
}

fn info(db: &InMemoryDB, address: Address) -> AccountInfo {
    db.basic_ref(address).unwrap().unwrap_or_default()
}

fn designates(db: &InMemoryDB, address: Address, target: Address) -> bool {
    info(db, address).code_hash == Bytecode::new_eip7702(target).hash_slow()
}

#[test]
fn new_designation_executes_in_the_same_transaction() {
    let (result, db) = same(ALICE, vec![authorize(ALICE, WRITER, 7)]);
    assert!(result.is_success());
    assert!(designates(&db, ALICE, WRITER));
    assert_eq!(info(&db, ALICE).nonce, 8);
    assert_eq!(
        db.storage_ref(ALICE, U256::ZERO).unwrap(),
        U256::from_be_bytes(OWNER.into_word().0)
    );
}

#[test]
fn sender_authorizes_itself_with_the_incremented_nonce() {
    let (_, db) = same(OWNER, vec![authorize(OWNER, WRITER, 4)]);
    assert!(designates(&db, OWNER, WRITER));
    assert_eq!(info(&db, OWNER).nonce, 5);
    // The transaction nonce itself is stale by the time the list is applied.
    let (_, db) = same(OWNER, vec![authorize(OWNER, WRITER, 3)]);
    assert!(info(&db, OWNER).is_empty_code_hash());
    assert_eq!(info(&db, OWNER).nonce, 4);
}

#[test]
fn delegated_sender_continues_from_the_authorization_nonce() {
    let (_, db) = same(OWNER, vec![authorize(OWNER, FACTORY, 4)]);
    assert_eq!(info(&db, OWNER).nonce, 6);
    assert_eq!(info(&db, OWNER.create(5)).nonce, 1);
}

#[test]
fn revert_and_halt_keep_the_designation_and_its_refund() {
    for target in [REVERTER, HALTER] {
        let (result, db) = same(target, vec![authorize(ALICE, WRITER, 7)]);
        assert!(!result.is_success());
        assert!(designates(&db, ALICE, WRITER));
        assert_eq!(info(&db, ALICE).nonce, 8);
    }
    // 21,000 + 25,000 - the 20% refund cap, plus the reverting code.
    let (existing, _) = same(REVERTER, vec![authorize(ALICE, WRITER, 7)]);
    let (absent, _) = same(REVERTER, vec![authorize(ABSENT, WRITER, 0)]);
    assert!(existing.gas_used() < absent.gas_used());
}

#[test]
fn zero_address_clears_an_existing_designation() {
    let (_, db) = same(DELEGATED, vec![authorize(DELEGATED, Address::ZERO, 2)]);
    assert!(info(&db, DELEGATED).is_empty_code_hash());
    assert_eq!(info(&db, DELEGATED).nonce, 3);
    assert_eq!(db.storage_ref(DELEGATED, U256::ZERO).unwrap(), U256::ZERO);
}

#[test]
fn later_tuples_see_earlier_ones() {
    let list = vec![
        authorize(ALICE, HALTER, 7),
        authorize(ALICE, WRITER, 7),
        authorize(ALICE, FACTORY, 8),
        authorize(ALICE, WRITER, 9),
    ];
    let (_, db) = same(ALICE, list);
    assert!(designates(&db, ALICE, WRITER));
    assert_eq!(info(&db, ALICE).nonce, 10);
}

#[test]
fn invalid_tuples_are_skipped_but_charged() {
    let invalid = Either::Right(RecoveredAuthorization::new_unchecked(
        Authorization {
            chain_id: U256::ZERO,
            address: WRITER,
            nonce: 7,
        },
        RecoveredAuthority::Invalid,
    ));
    let none = same(PRECOMPILE, vec![invalid]).0.gas_used();
    assert_eq!(none, 46_015);
    for tuple in [
        on_chain(2, ALICE, WRITER, 7),
        authorize(ALICE, WRITER, 6),
        authorize(ALICE, WRITER, u64::MAX),
        authorize(WRITER, HALTER, 1),
    ] {
        let (result, db) = same(PRECOMPILE, vec![tuple]);
        assert_eq!(result.gas_used(), none);
        assert!(info(&db, ALICE).is_empty_code_hash());
        assert_eq!(info(&db, ALICE).nonce, 7);
        assert_eq!(info(&db, WRITER).nonce, 1);
    }
}

#[test]
fn chain_zero_is_valid_everywhere() {
    let (_, db) = same(PRECOMPILE, vec![on_chain(0, ALICE, WRITER, 7)]);
    assert!(designates(&db, ALICE, WRITER));
}

#[test]
fn authorities_are_warm_and_visible_to_other_contracts() {
    let list = vec![
        authorize(ALICE, WRITER, 6), // stale, but still warm
        authorize(ABSENT, WRITER, 0),
        authorize(DELEGATED, Address::ZERO, 2),
    ];
    let (_, db) = same(INSPECTOR, list);
    let slot = |n: u64| db.storage_ref(INSPECTOR, U256::from(n)).unwrap();
    // FRESH is cold, so its access costs 2,500 more than the other three.
    assert_eq!([slot(4), slot(8)], [slot(0), slot(0)]);
    assert_eq!(slot(12), slot(0) + U256::from(2_500));
    assert_eq!(
        [slot(1), slot(5), slot(9)],
        [U256::ZERO, U256::from(23), U256::ZERO]
    );
}

#[test]
fn nested_calls_run_the_new_designations() {
    let list = vec![
        authorize(ALICE, WRITER, 7),
        authorize(ABSENT, FACTORY, 0),
        authorize(OWNER, WRITER, 4),
        authorize(DELEGATED, REVERTER, 2),
    ];
    let (_, db) = same(CALLER, list);
    assert_eq!(info(&db, ALICE).balance, U256::from(51));
    assert_eq!(info(&db, ABSENT).nonce, 2);
    assert_eq!(db.storage_ref(CALLER, U256::from(2)).unwrap(), U256::ZERO);
}

#[test]
fn designations_to_precompiles_and_cycles_run_no_code() {
    let (result, _) = same(ALICE, vec![authorize(ALICE, PRECOMPILE, 7)]);
    assert!(result.is_success());
    same(ALICE, vec![authorize(ALICE, ALICE, 7)]);
    same(
        ALICE,
        vec![authorize(ALICE, ABSENT, 7), authorize(ABSENT, ALICE, 0)],
    );
}

#[test]
fn execution_and_authorization_refunds_share_one_cap() {
    let list: Vec<_> = (7..11).map(|n| authorize(ALICE, WRITER, n)).collect();
    let ExecutionResult::Success {
        gas_used,
        gas_refunded,
        ..
    } = same(CLEARER, list).0
    else {
        panic!("expected success");
    };
    assert_eq!(gas_refunded, (gas_used + gas_refunded) / 5);
}

#[test]
fn beneficiary_can_be_an_authority() {
    let (result, db) = same(PRECOMPILE, vec![authorize(MINER, WRITER, 0)]);
    assert!(designates(&db, MINER, WRITER));
    let tip = U256::from(result.gas_used() * 3);
    assert_eq!(info(&db, MINER).balance, U256::from(9) + tip);
}

#[test]
fn signed_tuples_recover_their_authority() {
    // Signed with secret key 1 for chain 1, delegate WRITER and nonce 0.
    let signed = SignedAuthorization::new_unchecked(
        Authorization {
            chain_id: U256::ONE,
            address: WRITER,
            nonce: 0,
        },
        0,
        uint!(0xd47644539acec3da5e3ecf5fe8863c628a9c97e8b71e9ea9167a6f4f83c03c32_U256),
        uint!(0x2a4c5a5f6b3f7cbe21070014ef7d68b71867ed49e8f4d44bb30cbc5aa919080_U256),
    );
    let authority = address!("7E5F4552091A69125d5DfCb7b8C2659029395Bdf");
    let (_, db) = same(authority, vec![Either::Left(signed)]);
    assert!(designates(&db, authority, WRITER));
}

#[test]
fn invalid_transactions_match_and_change_nothing() {
    let list = || vec![authorize(ALICE, WRITER, 7)];
    assert_eq!(
        compare(&transaction(ALICE, list()), SpecId::CANCUN).unwrap_err(),
        EVMError::Transaction(InvalidTransaction::Eip7702NotSupported)
    );
    assert_eq!(
        compare(&transaction(ALICE, vec![]), SpecId::PRAGUE).unwrap_err(),
        EVMError::Transaction(InvalidTransaction::EmptyAuthorizationList)
    );
    // 21,000 + 25,000 intrinsic gas.
    let mut tx = transaction(ALICE, list());
    tx.gas_limit = 45_999;
    assert!(compare(&tx, SpecId::PRAGUE).is_err());
    tx.gas_limit = 46_000;
    assert!(compare(&tx, SpecId::PRAGUE).is_ok());
}

#[test]
fn unsupported_shapes_are_rejected() {
    let list = vec![authorize(ALICE, WRITER, 7)];
    let mut create = transaction(ALICE, list.clone());
    create.kind = TxKind::Create;
    let mut legacy = transaction(ALICE, list);
    legacy.tx_type = 0;
    legacy.gas_priority_fee = None;
    for tx in [create, legacy] {
        assert!(matches!(
            run(&database(), &tx, SpecId::PRAGUE).0,
            Err(EVMError::Custom(_))
        ));
    }
}

#[test]
fn handle_reuse_does_not_leak_designations() {
    let context = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::PRAGUE)
        .modify_block_chained(|block| block.basefee = 7)
        .with_db(database());
    let mut evm = GuillotineMiniEvm::try_new(context).unwrap();
    evm.transact_with_accounting(transaction(ALICE, vec![authorize(ALICE, WRITER, 7)]))
        .unwrap();
    // Nothing was committed, so ALICE has no code in the second transaction.
    let mut tx = transaction(ALICE, vec![]);
    tx.tx_type = 2;
    let out = evm.transact_with_accounting(tx).unwrap();
    assert_eq!(out.result.gas_used(), 21_000);
    assert!(out.state[&ALICE].storage.is_empty());
}

/// Call `to` once with `op` and `gas`, then store the flag and the gas left.
fn call_once(op: u8, to: Address, gas: u16, value: u8) -> Vec<u8> {
    let mut code = vec![0x5f; 4];
    if matches!(op, 0xf1 | 0xf2) {
        code.extend([0x60, value]);
    }
    code.push(0x73);
    code.extend_from_slice(to.as_slice());
    code.push(0x61);
    code.extend_from_slice(&gas.to_be_bytes());
    code.extend([op, 0x60, 2, 0x55, 0x5a, 0x60, 3, 0x55]);
    code
}

/// Compare a contract that calls an account whose designation is already stored.
fn nested(op: u8, target: Address, warm: bool, value: u8, gas: u16, limit: u64) -> bool {
    let mut db = database();
    db.insert_account_info(
        DELEGATED,
        AccountInfo::from_balance(U256::from(60)).with_code(Bytecode::new_eip7702(target)),
    );
    let code = Bytecode::new_legacy(call_once(op, DELEGATED, gas, value).into());
    db.insert_account_info(
        CALLER,
        AccountInfo::from_balance(U256::from(9)).with_code(code),
    );
    let mut tx = transaction(CALLER, vec![]);
    tx.tx_type = 2;
    tx.gas_limit = limit;
    if warm {
        tx.access_list.0.push(AccessListItem {
            address: target,
            storage_keys: vec![],
        });
    }
    let (result, _) = compare_on(&db, &tx, SpecId::PRAGUE).unwrap();
    result.is_success()
}

#[test]
fn nested_calls_follow_stored_designations() {
    for op in [0xf1, 0xf2, 0xf4, 0xfa] {
        // PRECOMPILE is always warm and has no code of its own.
        for target in [
            WRITER, REVERTER, HALTER, INSPECTOR, DELEGATED, ABSENT, PRECOMPILE,
        ] {
            for warm in [false, true] {
                for value in [0, 1, 10] {
                    assert!(nested(op, target, warm, value, 60_000, 500_000));
                }
            }
        }
    }
}

#[test]
fn nested_calls_charge_the_designation_before_forwarding_gas() {
    // Cross every charge between the intrinsic gas and a completed call.
    for op in [0xf1, 0xf4] {
        let outcomes: Vec<_> = (21_000..29_000)
            .step_by(97)
            .chain([23_600, 26_200, 26_219, 26_220, 26_221])
            .map(|limit| nested(op, ABSENT, false, 0, 100, limit))
            .collect();
        assert!(!outcomes.iter().any(|ok| *ok));
    }
}

fn tuple() -> impl Strategy<Value = Signed> {
    let nonce =
        prop_oneof![4 => Just(None), 1 => (0u64..9).prop_map(Some), 1 => Just(Some(u64::MAX))];
    (
        prop_oneof![6 => Just(1u64), 2 => Just(0), 1 => Just(2)],
        prop::sample::select(AUTHORITIES.to_vec()),
        prop_oneof![1 => Just(Address::ZERO), 8 => prop::sample::select(ACCOUNTS.to_vec())],
        nonce,
    )
        .prop_map(|(chain, authority, target, nonce)| {
            // Default to the stored nonce so that most tuples apply.
            let stored = match authority {
                OWNER => 4,
                ALICE => 7,
                DELEGATED => 2,
                WRITER => 1,
                _ => 0,
            };
            on_chain(chain, authority, target, nonce.unwrap_or(stored))
        })
}

proptest! {
    #[test]
    fn random_lists_match_revm(
        to in prop::sample::select(ACCOUNTS.to_vec()),
        list in prop::collection::vec(tuple(), 0..6),
        listed in prop::collection::vec(prop::sample::select(ACCOUNTS.to_vec()), 0..3),
        value in 0u64..3,
        op in prop::sample::select(vec![0xf1u8, 0xf2, 0xf4, 0xfa]),
        callee in prop::sample::select(AUTHORITIES.to_vec()),
        gas_limit in prop_oneof![Just(1_000_000u64), 40_000u64..400_000],
        data in prop::collection::vec(any::<u8>(), 0..80),
        osaka in any::<bool>(),
    ) {
        let mut tx = transaction(to, list);
        tx.value = U256::from(value);
        tx.gas_limit = gas_limit;
        tx.data = Bytes::from(data);
        for address in listed {
            tx.access_list.0.push(AccessListItem {
                address,
                storage_keys: vec![U256::ONE.into()],
            });
        }
        // CLEARER calls one possible authority in place of its usual program.
        let mut db = database();
        let code = Bytecode::new_legacy(call_once(op, callee, 50_000, 1).into());
        db.insert_account_info(CLEARER, AccountInfo::from_balance(U256::from(9)).with_code(code));
        let _ = compare_on(&db, &tx, if osaka { SpecId::OSAKA } else { SpecId::PRAGUE });
    }
}
