//! Identical cases through every engine. `cargo run --release --bin bench [cases] [rounds] [workload]`.
//!
//! Each engine is timed over the whole sweep, including compiling the plan and
//! building one EVM. REVM and Guillotine are not charged for converting their results;
//! the sweep's time includes producing complete `Outcome`s. Engines alternate within a round; the median round is shown.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::{
        result::{ExecutionResult, ResultAndState},
        TxEnv,
    },
    database_interface::WrapDatabaseRef,
    primitives::hardfork::SpecId,
    Context, MainContext,
};
use std::{hint::black_box, time::Instant};
use sweep_evm::{
    intrinsic_gas, outcome,
    workloads::{self, block, Workload, CONTRACT},
    Case, Outcome, Reference, Status, Sweep,
};

/// Run the published adapter, reusing one handle, and hand each raw result to `keep`.
fn guillotine(w: &Workload, mut keep: impl FnMut(&Case, Option<ResultAndState>)) {
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_block(block())
        .with_db(WrapDatabaseRef(&w.db));
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    for c in &w.cases {
        // The adapter reports execution gas only, and executes even when the limit
        // is below the intrinsic cost; give it the documented execution budget.
        let budget = c.gas_limit.checked_sub(intrinsic_gas(&c.data));
        let run = |gas_limit| evm.transact(TxEnv { gas_limit, ..c.tx(CONTRACT) }).unwrap();
        keep(c, budget.map(run));
    }
}

fn guillotine_outcomes(w: &Workload) -> Vec<Outcome> {
    let mut all = vec![];
    guillotine(w, |c, r| {
        all.push(r.map_or_else(Outcome::rejected, |r| {
            let refund = match &r.result {
                ExecutionResult::Success { gas_refunded, .. } => *gas_refunded,
                _ => 0,
            };
            let mut o = outcome(r.result, r.state.get(&CONTRACT));
            let spent = o.gas_used + intrinsic_gas(&c.data);
            o.gas_used = spent - refund.min(spent / 5);
            o
        }))
    });
    all
}

fn revm(w: &Workload) {
    let mut evm = Reference::new(&w.db, block(), CONTRACT);
    w.cases.iter().for_each(|c| drop(black_box(evm.raw(c).unwrap())));
}

fn reference(w: &Workload) -> Vec<Outcome> {
    let mut evm = Reference::new(&w.db, block(), CONTRACT);
    w.cases.iter().map(|c| evm.run(c).unwrap()).collect()
}

fn sweep(w: &Workload, threads: usize) -> sweep_evm::Report {
    Sweep::new(&w.db, block(), CONTRACT).unwrap().run(&w.cases, threads).unwrap()
}

fn main() {
    let arg = |i: usize, d: usize| std::env::args().nth(i).map_or(d, |a| a.parse().unwrap());
    let (n, rounds) = (arg(1, 1024), arg(2, 5));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    println!("cases {n}, rounds {rounds}, microseconds per case (median round)");
    println!(
        "{:<16}{:>12}{:>9}{:>9}{:>9}{:>10}{:>9}{:>8}{:>7}  mismatches vs REVM",
        "workload", "guillotine", "revm", "sweep", format!("sweep x{threads}"), "vs guill.", "vs revm", "shared", "fallbk"
    );
    let only = std::env::args().nth(3);
    for w in workloads::all(n) {
        if only.as_ref().is_some_and(|o| o != w.name) {
            continue;
        }
        type Engine<'a> = Box<dyn Fn() + 'a>;
        let engines: [Engine; 4] = [
            Box::new(|| guillotine(&w, |_, r| drop(black_box(r)))),
            Box::new(|| revm(&w)),
            Box::new(|| drop(black_box(sweep(&w, 1)))),
            Box::new(|| drop(black_box(sweep(&w, threads)))),
        ];
        // A single tiny case needs repetition to be measurable.
        let reps = (64 / w.cases.len()).max(1) as u32;
        let mut times = [const { Vec::<f64>::new() }; 4];
        for round in 0..rounds + 1 {
            for (engine, times) in engines.iter().zip(&mut times) {
                let t = Instant::now();
                (0..reps).for_each(|_| engine());
                if round > 0 {
                    times.push((t.elapsed() / reps).as_secs_f64() * 1e6 / w.cases.len() as f64);
                }
            }
        }
        let [g, r, s, m] = times.map(|mut t| {
            t.sort_by(f64::total_cmp);
            t[t.len() / 2]
        });
        let expected = reference(&w);
        let report = sweep(&w, 1);
        let old = guillotine_outcomes(&w);
        let wrong = |got: &[Outcome]| got.iter().zip(&expected).filter(|(a, b)| a != b).count();
        // The adapter documents that it reports exceptional halts as reverts.
        let as_revert = |a: &Outcome, b: &Outcome| {
            b.status == Status::Halt && *a == Outcome { status: Status::Revert, ..b.clone() }
        };
        let relabelled = old.iter().zip(&expected).filter(|(a, b)| as_revert(a, b)).count();
        let gas = old.iter().zip(&expected).filter(|(a, b)| a.gas_used != b.gas_used).count();
        println!(
            "{:<16}{g:>12.2}{r:>9.2}{s:>9.3}{m:>9.3}{:>9.1}x{:>8.2}x{:>8.1}{:>7}  sweep {}, guillotine {} (+{relabelled} halt as revert; gas {gas})",
            format!("{}{}", w.name, if w.adverse { " *" } else { "" }),
            g / s, r / s,
            report.stats.lane_block_runs as f64 / report.stats.block_runs.max(1) as f64,
            report.fallbacks, wrong(&report.outcomes), wrong(&old) - relabelled,
        );
    }
    println!("* adverse. shared = mean lanes advanced per dispatched block (max 64).");
}
