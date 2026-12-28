//! Run random contract programs through the adapter and REVM on each hardfork.
//!
//! Seeds are deterministic. Set `PROGRAM_CASES` to run more and
//! `PROGRAM_SEED` to start at a reported seed.
//!
//! Constantinople is left out. EIP-1013 activates CREATE2 there, but REVM
//! waits for Petersburg.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    database::InMemoryDB,
    primitives::{hardfork::SpecId, Address, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, DatabaseCommit, DatabaseRef, ExecuteEvm, MainBuilder, MainContext,
};
const OWNER: Address = Address::repeat_byte(0x11);
const MINER: Address = Address::repeat_byte(0x44);
const FORKS: [SpecId; 14] = [
    SpecId::FRONTIER,
    SpecId::HOMESTEAD,
    SpecId::TANGERINE,
    SpecId::SPURIOUS_DRAGON,
    SpecId::BYZANTIUM,
    SpecId::PETERSBURG,
    SpecId::ISTANBUL,
    SpecId::BERLIN,
    SpecId::LONDON,
    SpecId::MERGE,
    SpecId::SHANGHAI,
    SpecId::CANCUN,
    SpecId::PRAGUE,
    SpecId::OSAKA,
];
/// A small xorshift generator, so a seed always builds the same case.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545F4914F6CDD1D) >> 8
    }
    fn below(&mut self, limit: u64) -> u64 {
        self.next() % limit
    }
}
fn contract(i: u64) -> Address {
    Address::repeat_byte(0x60 + i as u8)
}
/// Mostly contracts from this case, plus plain, absent and precompile accounts.
fn address(r: &mut Rng) -> Address {
    match r.below(12) {
        0..=6 => contract(r.below(4)),
        7 => OWNER,
        8 => MINER,
        9 => Address::repeat_byte(0x99),
        10 => Address::with_last_byte(r.below(18) as u8),
        _ => Address::repeat_byte(0x70),
    }
}
/// Push a value that often sits near zero or the 256-bit limit.
fn push(r: &mut Rng, code: &mut Vec<u8>) {
    match r.below(14) {
        0..=5 => code.extend([0x60, r.below(70) as u8]),
        6 => code.extend([0x61, r.below(4) as u8, r.next() as u8]),
        7 => {
            code.push(0x7f);
            for _ in 0..32 {
                code.push(if r.below(3) == 0 {
                    0xff
                } else {
                    r.next() as u8
                })
            }
        }
        8 => {
            code.push(0x7f);
            code.extend([0xff; 32])
        }
        9 | 10 => {
            code.push(0x73);
            code.extend_from_slice(address(r).as_slice())
        }
        11 => {
            code.push(0x67);
            code.extend((r.next()).to_be_bytes())
        }
        _ => code.extend([0x60, 0]),
    }
}
fn small(r: &mut Rng, code: &mut Vec<u8>) {
    code.extend([0x60, r.below(100) as u8]);
}
/// Build steps that supply their own operands, so most programs run far.
fn program(r: &mut Rng, len: u64) -> Vec<u8> {
    let mut code = Vec::new();
    for _ in 0..len {
        match r.below(32) {
            0..=8 => {
                // pure ops with fresh operands
                for _ in 0..3 {
                    push(r, &mut code)
                }
                let ops = [
                    0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x10, 0x11,
                    0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e,
                ];
                code.push(ops[r.below(26) as usize]);
            }
            9 | 10 => {
                let ops = [
                    0x30u8, 0x32, 0x33, 0x34, 0x36, 0x38, 0x3a, 0x3d, 0x41, 0x42, 0x43, 0x44, 0x45,
                    0x46, 0x47, 0x48, 0x4a, 0x58, 0x59, 0x5a, 0x5f,
                ];
                code.push(ops[r.below(21) as usize]);
            }
            11 | 12 => {
                small(r, &mut code);
                code.push([0x54u8, 0x5c, 0x51, 0x35, 0x40, 0x49][r.below(6) as usize]);
            }
            13 | 14 => {
                push(r, &mut code);
                code.extend([
                    0x60,
                    r.below(4) as u8,
                    if r.below(4) == 0 { 0x5d } else { 0x55 },
                ]);
            }
            15 => {
                push(r, &mut code);
                small(r, &mut code);
                code.push(if r.below(2) == 0 { 0x52 } else { 0x53 });
            }
            16 => {
                code.push(0x73);
                code.extend_from_slice(address(r).as_slice());
                code.push([0x31u8, 0x3b, 0x3f][r.below(3) as usize]);
            }
            17 => {
                for _ in 0..3 {
                    small(r, &mut code)
                }
                code.push([0x37u8, 0x39, 0x3e, 0x5e][r.below(4) as usize]);
            }
            18 => {
                for _ in 0..3 {
                    small(r, &mut code)
                }
                code.push(0x73);
                code.extend_from_slice(address(r).as_slice());
                code.push(0x3c);
            }
            19 => {
                let t = r.below(5);
                for _ in 0..t + 2 {
                    small(r, &mut code)
                }
                code.push(0xa0 + t as u8);
            }
            20 => {
                small(r, &mut code);
                small(r, &mut code);
                code.push(0x20);
            }
            21..=26 => {
                for _ in 0..4 {
                    small(r, &mut code)
                }
                let op = [0xf1u8, 0xf1, 0xf2, 0xf4, 0xfa][r.below(5) as usize];
                if matches!(op, 0xf1 | 0xf2) {
                    code.extend([
                        0x60,
                        if r.below(2) == 0 {
                            0
                        } else {
                            r.below(40) as u8
                        },
                    ]);
                }
                code.push(0x73);
                code.extend_from_slice(address(r).as_slice());
                if r.below(5) == 0 {
                    push(r, &mut code)
                } else {
                    code.extend([0x62, r.below(3) as u8, r.next() as u8, r.next() as u8])
                }
                code.push(op);
                if r.below(2) == 0 {
                    code.extend([0x60, r.below(4) as u8, 0x55])
                }
            }
            27 | 28 => {
                // create from a short init code in memory
                let two = r.below(2) == 0;
                let n = 1 + r.below(20);
                let mut init: Vec<u8> = (0..n).map(|_| r.next() as u8).collect();
                match r.below(4) {
                    0 => init = vec![0x60, r.below(90) as u8, 0x5f, 0xf3],
                    1 => init = vec![0x60, 0xef, 0x60, 0, 0x53, 0x60, 1, 0x60, 0, 0xf3],
                    2 => init = vec![0x60, 1, 0x60, 0, 0x55, 0x33, 0xff],
                    _ => {}
                }
                init.resize(32, 0);
                code.push(0x7f);
                code.extend_from_slice(&init);
                code.extend([0x60, 0, 0x52]);
                if two {
                    small(r, &mut code)
                }
                code.extend([
                    0x60,
                    32,
                    0x60,
                    0,
                    0x60,
                    r.below(3) as u8,
                    if two { 0xf5 } else { 0xf0 },
                ]);
                if r.below(2) == 0 {
                    code.extend([0x3b, 0x60, r.below(4) as u8, 0x55])
                } else if r.below(2) == 0 {
                    code.extend([0x5f, 0x5f, 0x5f, 0x5f, 0x5f, 0x85, 0x5a, 0xf1])
                }
            }
            29 => match r.below(6) {
                0 => {
                    code.push(0x73);
                    code.extend_from_slice(address(r).as_slice());
                    code.push(0xff)
                }
                1 => {
                    small(r, &mut code);
                    small(r, &mut code);
                    code.push(0xfd)
                }
                2 => {
                    small(r, &mut code);
                    small(r, &mut code);
                    code.push(0xf3)
                }
                3 => code.push(r.next() as u8),
                _ => code.push(0x5b),
            },
            30 => code.push(0x80 + r.below(20) as u8),
            _ => {
                code.push(0x5b);
                if r.below(3) == 0 {
                    let t = code.len() as u64 + 4;
                    code.extend([0x61, (t >> 8) as u8, t as u8, 0x56, 0x5b])
                }
            }
        }
    }
    code
}
/// Return a description of the first difference from REVM.
fn case(seed: u64) -> Result<(), String> {
    let mut r = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
    for _ in 0..4 {
        r.next();
    }
    let spec = FORKS[r.below(14) as usize];
    let mut db = InMemoryDB::default();
    let put = |db: &mut InMemoryDB, a, b: u64, n, code: Bytecode| {
        let mut i = AccountInfo::default().with_code(code);
        i.balance = U256::from(b);
        i.nonce = n;
        db.insert_account_info(a, i)
    };
    put(&mut db, OWNER, 1 << 60, 3, Bytecode::default());
    if r.below(2) == 0 {
        put(&mut db, MINER, 5, 0, Bytecode::default())
    }
    for i in 0..4 {
        let n = 1 + r.below(14);
        let p = program(&mut r, n);
        let code = if spec >= SpecId::PRAGUE && r.below(5) == 0 {
            Bytecode::new_eip7702(address(&mut r))
        } else {
            Bytecode::new_legacy(p.into())
        };
        put(&mut db, contract(i), r.below(60), 1, code);
        for s in 0..4u64 {
            if r.below(2) == 0 {
                db.insert_account_storage(contract(i), U256::from(s), U256::from(r.below(3)))
                    .unwrap()
            }
        }
    }
    let create = r.below(8) == 0;
    let n = 1 + r.below(14);
    let data = if create {
        program(&mut r, n)
    } else {
        (0..r.below(70)).map(|_| r.next() as u8).collect()
    };
    let london = spec >= SpecId::LONDON;
    let mut tx = TxEnv {
        caller: OWNER,
        nonce: 3,
        gas_price: 11,
        value: U256::from(r.below(3)),
        data: data.into(),
        ..Default::default()
    };
    tx.kind = if create {
        TxKind::Create
    } else {
        TxKind::Call(contract(0))
    };
    tx.gas_limit = match r.below(3) {
        0 => 22_000 + r.below(60_000),
        1 => 60_000 + r.below(200_000),
        _ => 1_000_000,
    };
    let make = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .modify_block_chained(|b| {
                b.gas_limit = 30_000_000;
                b.basefee = if london { 7 } else { 0 };
                b.beneficiary = MINER;
                b.number = U256::from(300);
                b.timestamp = U256::from(1000);
                b.difficulty = U256::from(77);
            })
            .with_db(db.clone())
    };
    let want = make().build_mainnet().transact(tx.clone());
    let got = GuillotineMiniEvm::try_new(make())
        .unwrap()
        .transact_with_accounting(tx.clone());
    let (want, got) = match (want, got) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(a), Err(b)) if format!("{a:?}") == format!("{b:?}") => return Ok(()),
        (a, b) => return Err(format!("{seed} {spec:?} err want {a:?} got {b:?}")),
    };
    let codes = || {
        (0..4)
            .map(|i| {
                let x = db.basic_ref(contract(i)).unwrap().unwrap();
                format!(
                    "\n c{i} bal {} {}",
                    x.balance,
                    revm::primitives::hex::encode(x.code.unwrap().original_bytes())
                )
            })
            .collect::<String>()
            + &format!("\n tx {tx:?}")
    };
    if want.result != got.result {
        return Err(format!(
            "{seed} {spec:?} RESULT\n want {:?}\n got  {:?}{}",
            want.result,
            got.result,
            codes()
        ));
    }
    let keys: std::collections::BTreeSet<Address> =
        want.state.keys().chain(got.state.keys()).copied().collect();
    let (mut a, mut b) = (db.clone(), db.clone());
    let slots: Vec<(Address, U256)> = want
        .state
        .iter()
        .chain(got.state.iter())
        .flat_map(|(k, v)| v.storage.keys().map(|s| (*k, *s)).collect::<Vec<_>>())
        .collect();
    a.commit(want.state);
    b.commit(got.state);
    let read = |d: &InMemoryDB, k| {
        d.basic_ref(k)
            .unwrap()
            .filter(|i| spec < SpecId::SPURIOUS_DRAGON || !i.is_empty())
            .map(|i| (i.balance, i.nonce, i.code_hash))
    };
    for k in keys {
        if read(&a, k) != read(&b, k) {
            return Err(format!(
                "{seed} {spec:?} ACCOUNT {k} want {:?} got {:?}{}",
                read(&a, k),
                read(&b, k),
                codes()
            ));
        }
    }
    for (k, s) in slots {
        let (x, y) = (a.storage_ref(k, s).unwrap(), b.storage_ref(k, s).unwrap());
        if x != y {
            return Err(format!(
                "{seed} {spec:?} SLOT {k} {s} want {x} got {y}{}",
                codes()
            ));
        }
    }
    Ok(())
}
#[test]
fn random_programs_match_revm() {
    let setting = |name, default| {
        std::env::var(name).map_or(default, |value| value.parse().expect("a whole number"))
    };
    let first = setting("PROGRAM_SEED", 1u64);
    for seed in first..first + setting("PROGRAM_CASES", 4_000) {
        if let Err(difference) = case(seed) {
            panic!("seed {difference}");
        }
    }
}
