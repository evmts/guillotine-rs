//! Which trade size nets the most? Quote 100,000 sizes through an 8-pool route.

use revm::primitives::U256;
use std::time::Instant;
use sweep_evm::{workloads, Case, Reference, Sweep};

fn main() {
    let w = workloads::all(100).swap_remove(1);
    let unit = U256::from(10u64.pow(17));
    let cases: Vec<Case> = (1..=100_000u64)
        .map(|i| Case {
            data: (unit * U256::from(i)).to_be_bytes::<32>().to_vec().into(),
            ..w.cases[0].clone()
        })
        .collect();
    let t = Instant::now();
    let sweep = Sweep::new(&w.db, workloads::block(), workloads::CONTRACT).unwrap();
    let report = sweep.run(&cases, 1).unwrap();
    let ours = t.elapsed();
    let t = Instant::now();
    let mut evm = Reference::new(&w.db, workloads::block(), workloads::CONTRACT);
    let expected: Vec<_> = cases.iter().map(|c| evm.run(c).unwrap()).collect();
    let revm = t.elapsed();
    assert_eq!(report.outcomes, expected);
    let quote = |i: usize| U256::from_be_slice(&report.outcomes[i].output);
    // Net result in the input token at a fixed price of 1.
    let gain = |&i: &usize| quote(i).saturating_sub(unit * U256::from(i + 1));
    let best = (0..cases.len()).max_by_key(gain).unwrap();
    println!("best size {} units, quote {}, gain {}", best + 1, quote(best), gain(&best));
    println!("100000 quotes on one thread: sweep {ours:.1?}, REVM {revm:.1?}, all results equal");
}
