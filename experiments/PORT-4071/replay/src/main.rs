//! Line-oriented bridge to the shipped guillotine-mini engine.
//!
//! `E code calldata caller value timestamp number k=v,k=v` runs one call.
//! `H hex` hashes with the established Keccak implementation used by REVM.
//! `F codeA codeB cases seed` is the baseline: dictionary-based differential fuzzing.
//! Empty byte strings and storage are written as `-`.
use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    context_interface::JournalTr,
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, hex, keccak256, Address, Bytes, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, MainContext,
};
use std::{
    collections::BTreeMap,
    io::{BufRead, Write},
    time::Instant,
};

const CONTRACT: Address = address!("1000000000000000000000000000000000000000");
type Slots = BTreeMap<U256, U256>;

#[derive(Clone)]
struct Input {
    data: Vec<u8>,
    caller: Address,
    value: U256,
    time: u64,
    number: u64,
    storage: Slots,
}

type Logs = Vec<(Vec<String>, String)>;

#[derive(PartialEq, Debug)]
struct Seen {
    ok: bool,
    output: Vec<u8>,
    storage: Slots,
    logs: Logs,
}

fn run(code: &[u8], input: &Input) -> Seen {
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        CONTRACT,
        AccountInfo::default().with_code(Bytecode::new_raw(Bytes::copy_from_slice(code))),
    );
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .modify_block_chained(|block| {
            block.basefee = 0;
            block.timestamp = U256::from(input.time);
            block.number = U256::from(input.number);
        })
        .with_db(db);
    let mut evm = GuillotineMiniEvm::try_new(ctx).expect("engine");
    for (slot, value) in &input.storage {
        evm.ctx
            .journaled_state
            .db_mut()
            .insert_account_storage(CONTRACT, *slot, *value)
            .unwrap();
    }
    let tx = TxEnv::builder()
        .caller(input.caller)
        .kind(TxKind::Call(CONTRACT))
        .value(input.value)
        .data(Bytes::copy_from_slice(&input.data))
        .gas_limit(30_000_000)
        .build()
        .unwrap();
    let outcome = evm.transact(tx).expect("transact");
    let mut storage = input.storage.clone();
    for account in outcome.state.values() {
        for (slot, value) in &account.storage {
            storage.insert(*slot, value.present_value);
        }
    }
    storage.retain(|_, value| !value.is_zero());
    let logs = outcome
        .result
        .logs()
        .iter()
        .map(|log| {
            let topics = log.data.topics().iter().map(hex::encode).collect();
            (topics, hex::encode(&log.data.data))
        })
        .collect();
    Seen {
        ok: outcome.result.is_success(),
        output: outcome
            .result
            .output()
            .map(|o| o.to_vec())
            .unwrap_or_default(),
        storage,
        logs,
    }
}

fn bytes(text: &str) -> Vec<u8> {
    if text == "-" {
        Vec::new()
    } else {
        hex::decode(text).expect("hex")
    }
}

fn encode(data: &[u8]) -> String {
    if data.is_empty() {
        "-".into()
    } else {
        hex::encode(data)
    }
}

fn word(text: &str) -> U256 {
    U256::from_str_radix(text, 16).expect("word")
}

fn slots(text: &str) -> Slots {
    text.split(',')
        .filter(|pair| *pair != "-")
        .map(|pair| pair.split_once('=').expect("slot"))
        .map(|(slot, value)| (word(slot), word(value)))
        .collect()
}

fn show_slots(slots: &Slots) -> String {
    let text: Vec<_> = slots.iter().map(|(k, v)| format!("{k:x}={v:x}")).collect();
    if text.is_empty() {
        "-".into()
    } else {
        text.join(",")
    }
}

fn show_logs(logs: &Logs) -> String {
    let text: Vec<_> = logs
        .iter()
        .map(|(topics, data)| format!("{}:{data}", topics.join("+")))
        .collect();
    if text.is_empty() {
        "-".into()
    } else {
        text.join(",")
    }
}

/// Constants pushed by either program, as mature fuzzers harvest them.
fn dictionary(codes: [&[u8]; 2]) -> (Vec<U256>, Vec<[u8; 4]>) {
    let (mut words, mut selectors) = (Vec::new(), Vec::new());
    for code in codes {
        let mut pc = 0;
        while pc < code.len() {
            let op = code[pc];
            pc += 1;
            if (0x60..=0x7f).contains(&op) {
                let end = (pc + usize::from(op - 0x5f)).min(code.len());
                let constant = U256::from_be_slice(&code[pc..end]);
                words.extend([constant, constant.wrapping_add(U256::from(1))]);
                words.push(constant.wrapping_sub(U256::from(1)));
                if op == 0x63 && end - pc == 4 {
                    selectors.push(code[pc..end].try_into().unwrap());
                }
                pc = end;
            }
        }
    }
    words.extend((0..256).map(|bit| U256::from(1) << bit));
    words.extend([U256::ZERO, U256::MAX, U256::MAX >> 1]);
    words.sort();
    words.dedup();
    (words, selectors)
}

/// SplitMix64, enough to draw reproducible test inputs.
struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn word(&mut self, dict: &[U256]) -> U256 {
        match self.below(4) {
            0 | 1 => dict[self.below(dict.len())],
            2 => U256::from(self.next() % 1000),
            _ => U256::from_limbs(std::array::from_fn(|_| self.next())) >> self.below(256),
        }
    }
}

fn fuzz(a: &[u8], b: &[u8], cases: usize, seed: u64) -> String {
    let (words, selectors) = dictionary([a, b]);
    let mut random = Random(seed);
    let start = Instant::now();
    for case in 1..=cases {
        let caller = Address::from_word(random.word(&words).into());
        let mut data = Vec::new();
        if !selectors.is_empty() {
            data.extend(selectors[random.below(selectors.len())]);
        }
        let mut keys = vec![caller.into_word()];
        for _ in 0..random.below(6) {
            // Repeating the caller as an argument reaches self-referential calls.
            let argument = if random.below(8) == 0 {
                caller.into_word()
            } else {
                random.word(&words).into()
            };
            data.extend(argument);
            keys.push(argument);
        }
        // Plain slots, and mapping entries for the caller and every argument.
        let mut storage = Slots::new();
        for slot in 0..4 {
            storage.insert(U256::from(slot), random.word(&words));
            for key in &keys {
                let entry = keccak256([key.0, U256::from(slot).to_be_bytes()].concat());
                storage.insert(entry.into(), random.word(&words));
            }
        }
        let input = Input {
            data,
            caller,
            value: if random.below(8) == 0 {
                random.word(&words)
            } else {
                U256::ZERO
            },
            time: random.next() >> random.below(64),
            number: random.next() >> random.below(64),
            storage,
        };
        if run(a, &input) != run(b, &input) {
            return format!("DIFF {case} {}", start.elapsed().as_secs_f64());
        }
    }
    format!("NODIFF {cases} {}", start.elapsed().as_secs_f64())
}

fn main() {
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let part: Vec<_> = line.split_whitespace().collect();
        let reply = match part[0] {
            "E" => {
                let seen = run(
                    &bytes(part[1]),
                    &Input {
                        data: bytes(part[2]),
                        caller: Address::from_word(word(part[3]).into()),
                        value: word(part[4]),
                        time: part[5].parse().unwrap(),
                        number: part[6].parse().unwrap(),
                        storage: slots(part[7]),
                    },
                );
                format!(
                    "{} {} {} {}",
                    u8::from(seen.ok),
                    encode(&seen.output),
                    show_slots(&seen.storage),
                    show_logs(&seen.logs)
                )
            }
            "H" => hex::encode(keccak256(bytes(part[1]))),
            "F" => fuzz(
                &bytes(part[1]),
                &bytes(part[2]),
                part[3].parse().unwrap(),
                part[4].parse().unwrap(),
            ),
            other => panic!("unknown request {other}"),
        };
        writeln!(out, "{reply}").unwrap();
        out.flush().unwrap();
    }
}

#[test]
fn push32_dictionary_wraps_at_word_boundaries() {
    let mut code = vec![0x7f];
    code.extend([0xff; 32]);
    let (words, _) = dictionary([&code, &[0x60, 0]]);
    assert!(words.contains(&U256::ZERO));
    assert!(words.contains(&(U256::MAX - U256::from(1))));
}
