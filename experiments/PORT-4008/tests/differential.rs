//! Every result must equal REVM's: status, full gas, output, logs and storage writes.

use revm::{
    database::InMemoryDB,
    primitives::{address, Bytes, U256},
    state::AccountInfo,
};
use sweep_evm::{
    workloads::{self, block, db_with, Rng, CONTRACT},
    Case, Outcome, Reference, Status, Sweep,
};

fn oracle(db: &InMemoryDB, cases: &[Case]) -> Vec<Outcome> {
    let mut evm = Reference::new(db, block(), CONTRACT);
    cases.iter().map(|c| evm.run(c).unwrap()).collect()
}

fn sweep(db: &InMemoryDB, cases: &[Case], threads: usize) -> sweep_evm::Report {
    Sweep::new(db, block(), CONTRACT).unwrap().run(cases, threads).unwrap()
}

#[test]
fn workloads_match_revm() {
    for w in workloads::all(300) {
        let expected = oracle(&w.db, &w.cases);
        for threads in [1, 3] {
            let r = sweep(&w.db, &w.cases, threads);
            for (i, (a, b)) in r.outcomes.iter().zip(&expected).enumerate() {
                assert_eq!(a, b, "{} case {i}", w.name);
            }
            let all = if matches!(w.name, "external-call" | "single") { w.cases.len() } else { 0 };
            // A gas limit below the intrinsic cost is REVM's to reject.
            let rejected = expected.iter().filter(|o| o.status == Status::Rejected).count();
            assert_eq!(r.fallbacks, all + rejected, "{}", w.name);
        }
        let ok = expected.iter().filter(|o| o.status == Status::Success).count();
        if w.name == "failures" {
            let has = |s| expected.iter().any(|o| o.status == s);
            assert!(has(Status::Success) && has(Status::Revert) && has(Status::Halt));
        } else {
            assert_eq!(ok, w.cases.len(), "{}", w.name);
        }
    }
}

/// Negative control: the comparison must notice a wrong engine.
#[test]
fn a_changed_contract_is_detected() {
    let w = &workloads::all(64)[1];
    let mut db = w.db.clone();
    db.insert_account_storage(CONTRACT, U256::ZERO, U256::from(12345u64) << 112 | U256::from(999)).unwrap();
    assert_ne!(sweep(&db, &w.cases, 1).outcomes, oracle(&w.db, &w.cases));
}

fn interesting(r: &mut Rng) -> U256 {
    match r.below(8) {
        0 => U256::ZERO,
        1 => U256::MAX,
        2 => U256::from(1) << 255usize,
        3 => U256::from(r.below(300)),
        4 => (U256::from(1) << r.below(256) as usize).wrapping_sub(U256::from(r.below(3))),
        5 => r.word() >> (r.below(256) as usize),
        6 => U256::MAX - U256::from(r.below(40)),
        _ => r.word(),
    }
}

fn push(code: &mut Vec<u8>, v: U256) {
    let bytes = v.to_be_bytes_trimmed_vec();
    code.push(0x5f + bytes.len() as u8);
    code.extend(bytes);
}

/// Entries popped and pushed by an opcode of the generator's vocabulary.
fn arity(op: u8) -> (usize, usize) {
    match op {
        0x01..=0x07 | 0x0a..=0x0b | 0x10..=0x14 | 0x16..=0x18 | 0x1a..=0x1d | 0x20 => (2, 1),
        0x08 | 0x09 => (3, 1),
        0x15 | 0x19 | 0x35 | 0x49 | 0x51 | 0x54 | 0x5c => (1, 1),
        0x37 | 0x39 | 0x3e | 0x5e => (3, 0),
        0x50 => (1, 0),
        0x52 | 0x53 | 0x55 | 0x5d => (2, 0),
        0x80..=0x8f => (op as usize - 0x7f, op as usize - 0x7e),
        0x90..=0x9f => (op as usize - 0x8e, op as usize - 0x8e),
        0xa0..=0xa4 => (op as usize - 0x9e, 0),
        _ => (0, 1),
    }
}

/// Random program. The generator tracks the straight-line stack height and tops it up,
/// so most programs run deep instead of halting on an underflow.
fn program(r: &mut Rng) -> Bytes {
    const ALU: &[u8] = &[1, 2, 3, 4, 5, 6, 7, 8, 9, 0x0a, 0x0b, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15,
        0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d];
    const ENV: &[u8] = &[0x30, 0x32, 0x33, 0x34, 0x36, 0x38, 0x3a, 0x3d, 0x41, 0x42, 0x43, 0x44, 0x45,
        0x46, 0x47, 0x48, 0x49, 0x4a, 0x58, 0x59, 0x5a];
    const MEMORY: &[u8] = &[0x20, 0x37, 0x39, 0x51, 0x52, 0x53, 0x5e, 0xa0, 0xa1, 0xa2, 0xa3, 0xa4];
    let mut code = vec![];
    let mut dests: Vec<(usize, usize)> = vec![];
    let mut height = 0usize;
    fn word(r: &mut Rng, code: &mut Vec<u8>, height: &mut usize) {
        if r.below(2) == 0 {
            push(code, interesting(r));
        } else {
            push(code, U256::from(32 * r.below(4)));
            code.push(0x35);
        }
        *height += 1;
    }
    for _ in 0..4 + r.below(90) {
        let kind = r.below(24);
        let op = match kind {
            0..=9 => ALU[r.below(ALU.len() as u64) as usize],
            10..=12 => 0x80 + r.below(16) as u8,
            13..=15 => 0x90 + r.below(16) as u8,
            16 => ENV[r.below(ENV.len() as u64) as usize],
            17..=18 => MEMORY[r.below(MEMORY.len() as u64) as usize],
            19 => [0x54, 0x55, 0x5c, 0x5d][r.below(4) as usize],
            20 => {
                dests.push((code.len(), height));
                code.push(0x5b);
                continue;
            }
            21 => {
                // Branch on a calldata bit, usually backwards to a real destination.
                push(&mut code, U256::from(32 * r.below(4)));
                code.extend([0x35, 0x60, 1 << r.below(3), 0x16]);
                let to = match dests.len() as u64 {
                    0 => continue,
                    _ if r.below(15) == 0 => r.below(100),
                    n => dests[r.below(n) as usize].0 as u64,
                };
                push(&mut code, U256::from(to));
                code.push(0x57);
                continue;
            }
            22 => match r.below(30) {
                0 => [0x00, 0x56, 0xfe, 0x0c, 0x31, 0x40, 0xf1, 0x3e][r.below(8) as usize],
                1 => {
                    code.extend([0x60, 40, 0x5f, 0xfd]);
                    continue;
                }
                _ => 0x50,
            },
            _ => {
                word(r, &mut code, &mut height);
                continue;
            }
        };
        let (pops, pushes) = arity(op);
        if r.below(200) != 0 {
            while height < pops {
                word(r, &mut code, &mut height);
            }
        }
        if MEMORY.contains(&op) || matches!(op, 0x54..=0x55 | 0x5c..=0x5d) {
            // Offsets, lengths and slots are small, except now and then.
            let topics = if op >= 0xa0 { pops - 2 } else { 0 };
            let bound = if op < 0xa0 && (0x54..=0x5d).contains(&op) && op != 0x5e { 4 } else { 200 };
            let values = if matches!(op, 0x52 | 0x53 | 0x55 | 0x5d) { 1 } else { 0 };
            for _ in 0..pops - topics - values {
                let odd = r.below(60) == 0;
                push(&mut code, if odd { interesting(r) } else { U256::from(r.below(bound)) });
                height += 1;
            }
        }
        code.push(op);
        height = height.saturating_sub(pops) + pushes;
    }
    // Expose the final stack through memory.
    for i in 0..height.min(6) as u8 {
        code.extend([0x60, 32 * i, 0x52]);
    }
    if r.below(4) != 0 {
        code.extend([0x60, 192, 0x5f, 0xf3]);
    }
    code.into()
}

#[test]
fn random_programs_match_revm() {
    let programs: u64 = std::env::var("PROGRAMS").ok().and_then(|v| v.parse().ok()).unwrap_or(3000);
    let (mut seen, mut fallbacks, mut total) = ([0usize; 4], 0, 0);
    for seed in 0..programs {
        let mut r = Rng(seed);
        let code = program(&mut r);
        let mut db = db_with(code.clone());
        for slot in 0..3u64 {
            db.insert_account_storage(CONTRACT, U256::from(slot), interesting(&mut r)).unwrap();
        }
        let cases: Vec<Case> = (0..1 + r.below(100))
            .map(|_| {
                let words: Vec<u8> = (0..4).flat_map(|_| interesting(&mut r).to_be_bytes::<32>()).collect();
                Case {
                    data: words[..r.below(129) as usize].to_vec().into(),
                    gas_limit: 20_900 + if r.below(3) == 0 { r.below(60_000) } else { 200_000 },
                    ..Default::default()
                }
            })
            .collect();
        let got = sweep(&db, &cases, 1);
        for (i, (a, b)) in got.outcomes.iter().zip(oracle(&db, &cases)).enumerate() {
            assert_eq!(*a, b, "seed {seed} case {i} {:?} code {code}", cases[i]);
            seen[a.status as usize] += 1;
        }
        fallbacks += got.fallbacks;
        total += cases.len();
    }
    println!("programs {programs} cases {total} fallbacks {fallbacks} success/revert/halt/rejected {seen:?}");
    assert!(seen.iter().all(|&n| n > 0));
    assert!(fallbacks * 2 < total, "the engine itself must answer most cases");
    assert!(seen[0] * 3 > total, "a third of the cases must succeed");
}

/// Situations the engine does not model still get REVM's answer.
#[test]
fn unmodelled_cases_fall_back() {
    let rich = address!("00000000000000000000000000000000000000aa");
    let mut db = db_with(Bytes::from_static(&[0x34, 0x47, 0x01, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3]));
    db.insert_account_info(rich, AccountInfo::from_balance(U256::from(10).pow(U256::from(18))));
    let base = Case { caller: rich, gas_limit: 50_000, ..Default::default() };
    let cases = [
        Case { value: U256::from(5), ..base.clone() },
        Case { gas_price: 7, ..base.clone() },
        Case { gas_limit: 20_000, ..base.clone() },
        Case { value: U256::MAX, ..base.clone() },
        base,
    ];
    let r = sweep(&db, &cases, 1);
    assert_eq!(r.outcomes, oracle(&db, &cases));
    assert_eq!(r.fallbacks, 4);
    assert_eq!(r.outcomes[2].status, Status::Rejected);
}

/// Deep stacks cross the 1024 limit exactly where REVM says they do.
#[test]
fn stack_limit_matches() {
    for n in [1023usize, 1024, 1025] {
        let db = db_with([0x5f].repeat(n).into());
        let cases = vec![Case { gas_limit: 100_000, ..Default::default() }; 8];
        let r = sweep(&db, &cases, 1).outcomes;
        assert_eq!(r, oracle(&db, &cases));
        assert_eq!(r[0].status == Status::Success, n <= 1024);
    }
}
