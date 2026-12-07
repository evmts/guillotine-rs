//! Identical compute bytecode and correctness checks before Criterion timing.
//! Native tiers reuse handles (warm JIT); host adapter includes handle creation.
use criterion::{black_box, Criterion};
use guillotine_rs::{
    full_ffi::{BlockInfo, Call, CallKind, Evm, Options, TierMode},
    GuillotineEvm, GuillotineMiniEvm,
};
use revm::{
    context::TxEnv,
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, Bytes, TxKind},
    state::{AccountInfo, Bytecode},
    Context, ExecuteEvm, MainBuilder, MainContext,
};
fn main() {
    let address = address!("1000000000000000000000000000000000000001");
    // 1024 ADDs depending on CALLDATALOAD, so the whole workload cannot
    // be folded into a constant before execution. Return the result from memory.
    let mut code = vec![0x5f, 0x35];
    for _ in 0..1024 {
        code.extend([0x60, 1, 0x01]);
    }
    code.extend([0x5f, 0x52, 0x60, 32, 0x5f, 0xf3]);
    let mut expected = [0; 32];
    expected[30] = 4;
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        address,
        AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from(code.clone()))),
    );
    let tx = TxEnv::builder()
        .kind(TxKind::Call(address))
        .gas_limit(1_000_000)
        .gas_price(0)
        .build()
        .unwrap();
    let mut c = Criterion::default()
        .sample_size(20)
        .warm_up_time(std::time::Duration::from_secs(1))
        .measurement_time(std::time::Duration::from_secs(2))
        .configure_from_args();
    let mut group = c.benchmark_group("calldata_1024_adds");
    for (name, tier) in [
        ("full_tier0", TierMode::Tier0),
        ("full_tier1", TierMode::Tier1),
        ("full_jit", TierMode::Jit),
    ] {
        let mut evm = Evm::new(
            &BlockInfo::default(),
            Options {
                tier,
                hot_threshold: 1,
                fusion: true,
            },
        )
        .unwrap();
        evm.set_code(address.0 .0, &code).unwrap();
        let call = Call {
            caller: [0; 20],
            to: address.0 .0,
            value: [0; 32],
            input: &[],
            gas: 1_000_000,
            kind: CallKind::Call,
            salt: [0; 32],
        };
        let r = evm.call(&call).unwrap();
        assert!(r.success(), "{}", r.error_message());
        assert_eq!(r.output(), expected);
        group.bench_function(name, |b| {
            b.iter(|| black_box(evm.call(black_box(&call)).unwrap()))
        });
        if matches!(tier, TierMode::Jit) {
            println!(
                "JIT supported={} stats={:?}",
                Evm::jit_supported(),
                evm.jit_stats().unwrap()
            );
        }
    }
    let mut host = GuillotineEvm::new(db.clone(), BlockInfo::default());
    assert_eq!(host.transact(tx.clone()).unwrap().result.output(), expected);
    group.bench_function("full_host_transact", |b| {
        b.iter(|| black_box(host.transact(black_box(tx.clone())).unwrap()))
    });
    let mut mini = GuillotineMiniEvm::new(
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::OSAKA)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db.clone()),
    );
    assert_eq!(
        mini.transact(tx.clone())
            .unwrap()
            .result
            .output()
            .unwrap()
            .as_ref(),
        expected
    );
    group.bench_function("mini_transact", |b| {
        b.iter(|| black_box(mini.transact(black_box(tx.clone())).unwrap()))
    });
    let mut oracle = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::OSAKA)
        .modify_block_chained(|b| b.basefee = 0)
        .with_db(db)
        .build_mainnet();
    assert_eq!(
        oracle
            .transact(tx.clone())
            .unwrap()
            .result
            .output()
            .unwrap()
            .as_ref(),
        expected
    );
    group.bench_function("revm_transact", |b| {
        b.iter(|| black_box(oracle.transact(black_box(tx.clone())).unwrap()))
    });
    group.finish();
    c.final_summary();
}
