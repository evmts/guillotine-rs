//! Tutorial example: call a counter contract through guillotine-rs, then check
//! the answer against REVM. Copy into the crate's `examples/` directory to run.
use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, Bytes, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, DatabaseCommit, ExecuteEvm, MainBuilder, MainContext,
};

fn main() {
    let counter = address!("1000000000000000000000000000000000000000");
    // slot0 = SLOAD(0) + 1; return slot0
    let code = Bytes::from_static(&[
        0x5f, 0x54, 0x60, 0x01, 0x01, 0x80, 0x5f, 0x55, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3,
    ]);
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        counter,
        AccountInfo::default().with_code(Bytecode::new_raw(code)),
    );
    db.insert_account_storage(counter, U256::ZERO, U256::from(41))
        .unwrap();

    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db.clone());
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    let tx = TxEnv::builder()
        .kind(TxKind::Call(counter))
        .gas_limit(100_000)
        .build()
        .unwrap();

    // 1. Execute. Nothing is committed yet.
    let first = evm.transact(tx.clone()).unwrap();
    let word = U256::from_be_slice(first.result.output().unwrap());
    let slot = &first.state[&counter].storage[&U256::ZERO];
    println!("success      {}", first.result.is_success());
    println!("output       {word}");
    println!("gas_used     {}", first.result.gas_used());
    println!(
        "slot 0       {} -> {}",
        slot.original_value, slot.present_value
    );

    // 2. Same input, no commit: the answer must not move.
    let again = evm.transact(tx.clone()).unwrap();
    println!(
        "uncommitted  {}",
        U256::from_be_slice(again.result.output().unwrap())
    );

    // 3. Independent check: REVM on the same database and transaction.
    let mut oracle = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db)
        .build_mainnet();
    let expected = oracle.transact(tx.clone()).unwrap();
    assert_eq!(first.result.output(), expected.result.output());
    assert_eq!(
        slot.present_value,
        expected.state[&counter].storage[&U256::ZERO].present_value
    );
    println!(
        "revm output  {}",
        U256::from_be_slice(expected.result.output().unwrap())
    );
    println!("revm gas     {}", expected.result.gas_used());
    assert_eq!(first.result.gas_used() + 21_000, expected.result.gas_used());

    // 4. Commit the returned state, then call once more.
    evm.ctx.journaled_state.database.commit(first.state);
    let next = evm.transact(tx).unwrap();
    println!(
        "committed    {}",
        U256::from_be_slice(next.result.output().unwrap())
    );
    println!("all checks passed");
}
