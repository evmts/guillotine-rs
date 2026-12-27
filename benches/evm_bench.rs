//! Multi-workload performance benchmark suite for `guillotine-rs`.
//!
//! Follows `evmts/benchmark-methodology`: explicit warmup, `std::hint::black_box`,
//! sorted latency distributions (`p50`, `p95`, `p99`, `mean`), and throughput (`ops/sec`).
//!
//! Usage:
//!   cargo bench --locked --bench evm_bench
//!   BENCH_ITERS=200 cargo bench --locked --bench evm_bench   # fast CI smoke mode

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, Bytes, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, ExecuteEvm, MainBuilder, MainContext,
};
use std::{env, hint::black_box, time::Instant};

struct Stats {
    name: &'static str,
    iters: usize,
    mean_ns: f64,
    p50_ns: u128,
    p95_ns: u128,
    p99_ns: u128,
    ops_per_sec: f64,
}

fn percentile(sorted: &[u128], p: f64) -> u128 {
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn run_bench<F, R>(name: &'static str, iters: usize, mut f: F) -> Stats
where
    F: FnMut() -> R,
{
    let warmup = (iters / 5).clamp(10, 200);
    for _ in 0..warmup {
        black_box(f());
    }

    let mut samples = Vec::with_capacity(iters);
    for _ in 0..iters {
        let start = Instant::now();
        black_box(f());
        let elapsed = start.elapsed();
        samples.push(elapsed.as_nanos());
    }

    summarize(name, samples)
}

fn summarize(name: &'static str, mut samples: Vec<u128>) -> Stats {
    let iters = samples.len();
    samples.sort_unstable();
    let iqr = percentile(&samples, 0.75) - percentile(&samples, 0.25);
    println!("{name} IQR(ns)={iqr}");
    let p50_ns = percentile(&samples, 0.50);
    let p95_ns = percentile(&samples, 0.95);
    let p99_ns = percentile(&samples, 0.99);
    let mean_ns = samples.iter().sum::<u128>() as f64 / iters as f64;
    let ops_per_sec = if p50_ns > 0 {
        1_000_000_000.0 / p50_ns as f64
    } else {
        0.0
    };

    Stats {
        name,
        iters,
        mean_ns,
        p50_ns,
        p95_ns,
        p99_ns,
        ops_per_sec,
    }
}

fn main() {
    let iters: usize = env::var("BENCH_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|&n| n >= 10)
        .unwrap_or(1_000);

    let contract_stop = address!("1000000000000000000000000000000000000001");
    let contract_add = address!("1000000000000000000000000000000000000002");
    let contract_sstore = address!("1000000000000000000000000000000000000003");

    let mut db = InMemoryDB::default();
    // STOP
    db.insert_account_info(
        contract_stop,
        AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from_static(&[0x00]))),
    );
    // PUSH1 1, PUSH1 2, ADD, PUSH0, MSTORE, PUSH1 32, PUSH0, RETURN
    db.insert_account_info(
        contract_add,
        AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from_static(&[
            0x60, 0x01, 0x60, 0x02, 0x01, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3,
        ]))),
    );
    // PUSH1 0x2a, PUSH1 0x01, SSTORE, PUSH1 0x01, SLOAD, PUSH0, MSTORE, PUSH1 32, PUSH0, RETURN
    db.insert_account_info(
        contract_sstore,
        AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from_static(&[
            0x60, 0x2a, 0x60, 0x01, 0x55, 0x60, 0x01, 0x54, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3,
        ]))),
    );

    let tx_stop = TxEnv::builder()
        .kind(TxKind::Call(contract_stop))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();
    let tx_add = TxEnv::builder()
        .kind(TxKind::Call(contract_add))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();
    let tx_sstore = TxEnv::builder()
        .kind(TxKind::Call(contract_sstore))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();

    // Correctness assertions before timing.
    {
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db.clone());
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();

        let r_stop = evm.transact(tx_stop.clone()).unwrap();
        assert!(r_stop.result.is_success());

        let mut oracle = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db.clone())
            .build_mainnet();
        let r_add = evm.transact(tx_add.clone()).unwrap();
        assert!(r_add.result.is_success());
        assert_eq!(r_add.result.output().unwrap()[31], 3);

        let r_sstore = evm.transact(tx_sstore.clone()).unwrap();
        for (tx, actual) in [
            (&tx_stop, &r_stop),
            (&tx_add, &r_add),
            (&tx_sstore, &r_sstore),
        ] {
            let expected = oracle.transact(tx.clone()).unwrap();
            assert!(expected.result.is_success());
            assert_eq!(actual.result.output(), expected.result.output());
            assert_eq!(actual.result.logs(), expected.result.logs());
        }
        assert!(r_sstore.result.is_success());
        assert_eq!(r_sstore.result.output().unwrap()[31], 0x2a);
        assert_eq!(
            r_sstore.state[&contract_sstore].storage[&U256::from(1)].present_value,
            U256::from(0x2a)
        );
    }

    let mut results = Vec::new();
    // 1. EVM init + drop lifecycle
    results.push(run_bench("evm_init_drop", iters, || {
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .with_db(&mut db);
        let evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        drop(black_box(evm));
    }));

    // 2. Reused handle evm_reset + STOP call
    {
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db.clone());
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        results.push(run_bench("evm_reset_stop", iters, || {
            evm.transact(black_box(tx_stop.clone())).unwrap().result
        }));
    }

    // 3. Reused handle simple arithmetic ADD + MSTORE + RETURN
    let guillotine_add_stats = {
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db.clone());
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        let mut samples = [Vec::with_capacity(iters), Vec::with_capacity(iters)];
        let warmup = (iters / 5).clamp(10, 200);
        for round in 0..iters + warmup {
            for mode in [round % 2, 1 - round % 2] {
                let start = Instant::now();
                let result = if mode == 0 {
                    evm.transact(black_box(tx_add.clone())).unwrap()
                } else {
                    let ctx = Context::mainnet()
                        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
                        .modify_block_chained(|b| b.basefee = 0)
                        .with_db(db.clone());
                    GuillotineMiniEvm::try_new(ctx)
                        .unwrap()
                        .transact(black_box(tx_add.clone()))
                        .unwrap()
                };
                let elapsed = start.elapsed().as_nanos();
                assert_eq!(result.result.output().unwrap()[31], 3);
                if round >= warmup {
                    samples[mode].push(elapsed);
                }
            }
        }
        let [warm, cold] = samples;
        results.push(summarize("cold_add", cold));
        summarize("arith_add_return", warm)
    };
    let guillotine_add_p50 = guillotine_add_stats.p50_ns;
    results.push(guillotine_add_stats);

    // 4. Reused handle SSTORE + SLOAD + storage diff extraction
    {
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db.clone());
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        results.push(run_bench("sstore_sload_diff", iters, || {
            evm.transact(black_box(tx_sstore.clone())).unwrap()
        }));
    }

    // Same prepaid sender, base fee, priority fee and nonzero transfer.
    // Discard both state diffs between samples to reuse the starting nonce.
    {
        let owner = address!("2000000000000000000000000000000000000000");
        let miner = address!("3000000000000000000000000000000000000000");
        let mut funded = db.clone();
        funded.insert_account_info(
            contract_stop,
            AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from_static(&[0xfe]))),
        );
        let unknown = address!("1000000000000000000000000000000000000004");
        let inactive = address!("1000000000000000000000000000000000000005");
        let load = address!("1000000000000000000000000000000000000006");
        let store = address!("1000000000000000000000000000000000000007");
        let bad_copy = address!("1000000000000000000000000000000000000008");
        for (address, code) in [
            (load, &[0x5f, 0x51][..]),
            (store, &[0x5f, 0x5f, 0x55][..]),
            (bad_copy, &[0x60, 1, 0x5f, 0x5f, 0x3e][..]),
        ] {
            funded.insert_account_info(
                address,
                AccountInfo::default()
                    .with_code(Bytecode::new_legacy(Bytes::copy_from_slice(code))),
            );
        }
        for (address, byte) in [(unknown, 0x0c), (inactive, 0x1e)] {
            funded.insert_account_info(
                address,
                AccountInfo::default().with_code(Bytecode::new_legacy(Bytes::from(vec![byte]))),
            );
        }
        funded.insert_account_info(
            owner,
            AccountInfo {
                balance: U256::from(1_000_000),
                ..Default::default()
            },
        );
        let make = || {
            Context::mainnet()
                .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
                .modify_block_chained(|b| {
                    b.beneficiary = miner;
                    b.basefee = 3;
                })
                .with_db(funded.clone())
        };
        let tx = TxEnv::builder()
            .caller(owner)
            .kind(TxKind::Call(contract_add))
            .gas_limit(100_000)
            .gas_price(8)
            .gas_priority_fee(Some(2))
            .value(U256::from(19))
            .build()
            .unwrap();
        let mut native = GuillotineMiniEvm::try_new(make()).unwrap();
        let mut oracle = make().build_mainnet();
        let identity = TxEnv {
            kind: TxKind::Call(revm::primitives::Address::with_last_byte(4)),
            data: Bytes::from(vec![0xa5; 33]),
            // 21,000 base + 33 nonzero bytes + two identity words.
            gas_limit: 21_000 + 33 * 16 + 21,
            ..tx.clone()
        };
        let copied = native.transact_with_accounting(identity.clone()).unwrap();
        assert_eq!(
            copied.result,
            oracle.transact(identity.clone()).unwrap().result
        );
        assert_eq!(copied.result.output(), Some(&identity.data));
        results.push(run_bench("paid_identity", iters, || {
            native
                .transact_with_accounting(black_box(identity.clone()))
                .unwrap()
        }));
        results.push(run_bench("revm_paid_identity", iters, || {
            oracle.transact(black_box(identity.clone())).unwrap()
        }));
        // Same paid ADD and tip with a pre-existing sender designation.
        {
            let mut marked = funded.clone();
            marked.insert_account_info(
                owner,
                AccountInfo::from_balance(U256::from(1_000_000))
                    .with_code(Bytecode::new_eip7702(contract_stop)),
            );
            let context = || {
                Context::mainnet()
                    .modify_cfg_chained(|cfg| cfg.spec = SpecId::PRAGUE)
                    .modify_block_chained(|b| {
                        b.beneficiary = miner;
                        b.basefee = 3;
                    })
                    .with_db(marked.clone())
            };
            let mut adapter = GuillotineMiniEvm::try_new(context()).unwrap();
            let mut reference = context().build_mainnet();
            let actual = adapter.transact_with_accounting(tx.clone()).unwrap();
            let expected = reference.transact(tx.clone()).unwrap();
            assert_eq!(actual.result, expected.result);
            assert_eq!(actual.state[&owner].info, expected.state[&owner].info);
            results.push(run_bench("designated_sender", iters, || {
                adapter
                    .transact_with_accounting(black_box(tx.clone()))
                    .unwrap()
                    .result
            }));
            results.push(run_bench("revm_designated_sender", iters, || {
                reference.transact(black_box(tx.clone())).unwrap().result
            }));
        }
        let bad_sender = TxEnv {
            caller: load,
            ..tx.clone()
        };
        let err = native
            .transact_with_accounting(bad_sender.clone())
            .unwrap_err();
        assert_eq!(err, oracle.transact(bad_sender.clone()).unwrap_err());
        assert!(matches!(
            err,
            revm::context::result::EVMError::Transaction(
                revm::context::result::InvalidTransaction::RejectCallerWithCode
            )
        ));
        results.push(run_bench("contract_sender", iters, || {
            native
                .transact_with_accounting(black_box(bad_sender.clone()))
                .unwrap_err()
        }));
        results.push(run_bench("revm_contract_sender", iters, || {
            oracle.transact(black_box(bad_sender.clone())).unwrap_err()
        }));
        for (address, gas_limit, native_label, revm_label) in [
            (
                contract_stop,
                tx.gas_limit,
                "paid_invalid",
                "revm_paid_invalid",
            ),
            (unknown, tx.gas_limit, "paid_unknown", "revm_paid_unknown"),
            (
                inactive,
                tx.gas_limit,
                "paid_inactive",
                "revm_paid_inactive",
            ),
            (load, 21_004, "paid_basic_oog", "revm_paid_basic_oog"),
            (load, 21_007, "paid_memory_oog", "revm_paid_memory_oog"),
            (store, 23_304, "paid_sentry_oog", "revm_paid_sentry_oog"),
            (
                bad_copy,
                tx.gas_limit,
                "paid_bad_copy",
                "revm_paid_bad_copy",
            ),
        ] {
            let halt = TxEnv {
                gas_limit,
                kind: TxKind::Call(address),
                ..tx.clone()
            };
            let got = native.transact_with_accounting(halt.clone()).unwrap();
            assert!(got.result.is_halt());
            assert_eq!(got.result, oracle.transact(halt.clone()).unwrap().result);
            results.push(run_bench(native_label, iters, || {
                native
                    .transact_with_accounting(black_box(halt.clone()))
                    .unwrap()
            }));
            results.push(run_bench(revm_label, iters, || {
                oracle.transact(black_box(halt.clone())).unwrap()
            }));
        }
        let rejected = TxEnv {
            kind: TxKind::Create,
            data: Bytes::from_static(&[0x60, 0xef, 0x5f, 0x53, 0x60, 1, 0x5f, 0xf3]),
            ..tx.clone()
        };
        let got = native.transact_with_accounting(rejected.clone()).unwrap();
        assert!(got.result.is_halt());
        assert_eq!(
            got.result,
            oracle.transact(rejected.clone()).unwrap().result
        );
        results.push(run_bench("paid_create_ef", iters, || {
            native
                .transact_with_accounting(black_box(rejected.clone()))
                .unwrap()
        }));
        results.push(run_bench("revm_paid_create_ef", iters, || {
            oracle.transact(black_box(rejected.clone())).unwrap()
        }));
        let blob = TxEnv {
            tx_type: 3,
            max_fee_per_blob_gas: 1,
            blob_hashes: vec![revm::primitives::B256::repeat_byte(1)],
            ..tx.clone()
        };
        for (request, name, baseline) in [
            (tx, "paid_add", "revm_paid_add"),
            (blob, "blob_paid_add", "revm_blob_paid_add"),
        ] {
            let got = native.transact_with_accounting(request.clone()).unwrap();
            let expected = oracle.transact(request.clone()).unwrap();
            assert!(got.result.is_success());
            assert_eq!(got.result, expected.result);
            for address in [owner, miner, contract_add] {
                assert_eq!(got.state[&address].info, expected.state[&address].info);
            }
            results.push(run_bench(name, iters, || {
                native
                    .transact_with_accounting(black_box(request.clone()))
                    .unwrap()
            }));
            results.push(run_bench(baseline, iters, || {
                oracle.transact(black_box(request.clone())).unwrap()
            }));
        }
    }

    // Reuse the same pre-state and compare delegated ADD against REVM.
    {
        let mut delegated = db.clone();
        delegated.insert_account_info(
            contract_stop,
            AccountInfo::default().with_code(Bytecode::new_eip7702(contract_add)),
        );
        let make = || {
            Context::mainnet()
                .modify_cfg_chained(|c| c.spec = SpecId::PRAGUE)
                .with_db(delegated.clone())
        };
        let tx = TxEnv::builder()
            .kind(TxKind::Call(contract_stop))
            .gas_limit(100_000)
            .build()
            .unwrap();
        let mut native = GuillotineMiniEvm::try_new(make()).unwrap();
        let mut oracle = make().build_mainnet();
        let got = native.transact_with_accounting(tx.clone()).unwrap();
        assert!(got.result.is_success());
        assert_eq!(got.result, oracle.transact(tx.clone()).unwrap().result);
        results.push(run_bench("delegated_add", iters, || {
            native
                .transact_with_accounting(black_box(tx.clone()))
                .unwrap()
        }));
        results.push(run_bench("revm_delegated_add", iters, || {
            oracle.transact(black_box(tx.clone())).unwrap()
        }));
    }

    // Reused handle, one historical read and a 32-byte return.
    {
        let mut history = db.clone();
        let stored = revm::primitives::B256::repeat_byte(0xa3);
        history.cache.block_hashes.insert(U256::ZERO, stored);
        history.insert_account_info(
            contract_stop,
            AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from_static(&[
                0x5f, 0x40, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3,
            ]))),
        );
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.number = U256::from(1))
            .with_db(history);
        let reference = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.number = U256::from(1))
            .with_db(ctx.journaled_state.database.clone())
            .build_mainnet()
            .transact(tx_stop.clone())
            .unwrap();
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        let probe = evm.transact(tx_stop.clone()).unwrap();
        assert!(probe.result.is_success() && reference.result.is_success());
        assert_eq!(probe.result.output(), reference.result.output());
        assert_eq!(probe.result.logs(), reference.result.logs());
        assert_eq!(probe.result.output().unwrap().as_ref(), stored.as_slice());
        results.push(run_bench("blockhash_return", iters, || {
            evm.transact(black_box(tx_stop.clone())).unwrap().result
        }));
    }

    // 5. Upstream REVM baseline on identical arithmetic ADD + MSTORE + RETURN
    let revm_add_stats = {
        let mut revm_evm = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(db.clone())
            .build_mainnet();
        run_bench("revm_baseline_add", iters, || {
            revm_evm.transact(black_box(tx_add.clone())).unwrap().result
        })
    };
    let revm_add_p50 = revm_add_stats.p50_ns;
    results.push(revm_add_stats);

    println!(
        "{:<22} {:>8} {:>10} {:>10} {:>10} {:>10} {:>12}",
        "benchmark", "iters", "mean(ns)", "p50(ns)", "p95(ns)", "p99(ns)", "ops/sec"
    );
    println!("{}", "-".repeat(88));
    for r in &results {
        println!(
            "{:<22} {:>8} {:>10.1} {:>10} {:>10} {:>10} {:>12.0}",
            r.name, r.iters, r.mean_ns, r.p50_ns, r.p95_ns, r.p99_ns, r.ops_per_sec
        );
    }
    if revm_add_p50 > 0 {
        let ratio = guillotine_add_p50 as f64 / revm_add_p50 as f64;
        println!("\nadapter_vs_revm_p50_ratio (arith_add_return / revm_baseline_add): {ratio:.2}x");
    }
}
