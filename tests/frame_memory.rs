//! Check what a nested frame costs and what it leaves behind.
//!
//! Starting a frame must not copy the slots and accounts that the transaction
//! has touched, and a frame's scratch memory must not leak into a later one.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    context_interface::result::ExecutionResult,
    database::InMemoryDB,
    primitives::{hardfork::SpecId, Address, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, ExecuteEvm, MainBuilder, MainContext,
};

const CALLER: Address = Address::repeat_byte(0x33);
const CALLEE: Address = Address::repeat_byte(0x55);

/// Run the caller's code and return the result that both engines share.
fn compare(code: Vec<u8>, callee: Vec<u8>) -> ExecutionResult {
    let mut db = InMemoryDB::default();
    for (address, code) in [(CALLER, code), (CALLEE, callee)] {
        let code = Bytecode::new_legacy(code.into());
        db.insert_account_info(address, AccountInfo::default().with_code(code));
    }
    let make = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .with_db(db.clone())
    };
    let tx = TxEnv {
        kind: TxKind::Call(CALLER),
        gas_limit: 29_000_000,
        ..Default::default()
    };
    let want = make().build_mainnet().transact(tx.clone()).unwrap().result;
    let got = GuillotineMiniEvm::try_new(make())
        .unwrap()
        .transact_with_accounting(tx)
        .unwrap()
        .result;
    assert_eq!(want, got);
    got
}

/// Repeat `body` with a counter that runs from `count` down to one.
fn repeat(code: &mut Vec<u8>, count: u16, body: &[u8]) {
    code.push(0x61);
    code.extend(count.to_be_bytes());
    let start = u16::try_from(code.len()).unwrap().to_be_bytes();
    code.push(0x5b);
    code.extend(body);
    code.extend([
        0x60, 1, 0x90, 0x03, 0x80, 0x61, start[0], start[1], 0x57, 0x50,
    ]);
}

/// CALL the callee with `input` bytes and drop the success flag.
fn call(input: [u8; 3]) -> Vec<u8> {
    let mut code = vec![0x5f, 0x5f, 0x62];
    code.extend(input);
    code.extend([0x5f, 0x5f, 0x73]);
    code.extend(CALLEE.as_slice());
    code.extend([0x5a, 0xf1, 0x50]);
    code
}

fn peak_mib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmHWM"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib / 1024)
}

#[test]
fn nested_calls_use_bounded_memory() {
    // Load 2,000 slots, then make 4,000 calls. Copying the touched state on
    // every call used 2.3 GiB for these 4.9 million gas.
    let mut code = vec![];
    repeat(&mut code, 2_000, &[0x80, 0x54, 0x50]);
    repeat(&mut code, 4_000, &call([0, 0, 0]));
    assert!(compare(code, vec![]).is_success());

    // Pass 256 KiB of input to a contract 10,000 times. Each call costs a
    // warm access only, because the caller has already paid for its memory.
    let mut code = vec![0x5f, 0x62, 0x03, 0xff, 0xe0, 0x52];
    repeat(&mut code, 10_000, &call([0x04, 0, 0]));
    assert!(compare(code, vec![0x5b, 0x00]).is_success());

    if let Some(peak) = peak_mib() {
        assert!(peak < 256, "peak memory {peak} MiB");
    }
}

#[test]
fn init_code_in_reused_memory_gets_its_own_jump_destinations() {
    // Both constructors jump to offset 4. It is a destination only in the
    // second one: PUSH1 4, JUMP, then PUSH1 0x5b or INVALID, JUMPDEST.
    let mut code = vec![];
    for init in [[0x60, 4, 0x56, 0x60, 0x5b], [0x60, 4, 0x56, 0xfe, 0x5b]] {
        code.push(0x64);
        code.extend(init);
        code.extend([0x5f, 0x52]); // Bytes 27 to 31 hold the init code.
        code.extend([0x60, 5, 0x60, 27, 0x5f, 0xf0]);
    }
    // Return whether each creation succeeded.
    code.extend([0x15, 0x15, 0x60, 32, 0x52, 0x15, 0x15, 0x5f, 0x52]);
    code.extend([0x60, 64, 0x5f, 0xf3]);
    let result = compare(code, vec![]);
    let words = result.output().unwrap().as_chunks::<32>().0;
    let words: Vec<_> = words
        .iter()
        .map(|word| U256::from_be_bytes(*word))
        .collect();
    assert_eq!(words, [U256::ZERO, U256::from(1)]);
}

#[test]
fn a_new_frame_starts_with_empty_memory() {
    // The callee returns its first memory word, then fills it. The second
    // call runs at the same depth and must read zero again.
    let callee = vec![
        0x5f, 0x51, 0x60, 32, 0x52, // copy word 0 to word 1
        0x5f, 0x19, 0x5f, 0x52, // set every bit of word 0
        0x60, 32, 0x60, 32, 0xf3,
    ];
    let mut code = vec![];
    repeat(&mut code, 2, &call([0, 0, 0]));
    code.extend([0x3d, 0x5f, 0x5f, 0x3e, 0x3d, 0x5f, 0xf3]);
    let result = compare(code, callee);
    assert_eq!(result.output().unwrap().as_ref(), [0; 32]);
}

#[test]
fn data_from_a_reverted_creation_outlives_the_frame() {
    // Init code: store 0x2a and revert with that word.
    let init = [0x60, 0x2a, 0x5f, 0x52, 0x60, 32, 0x5f, 0xfd];
    let mut code = vec![0x67];
    code.extend(init);
    code.extend([0x5f, 0x52, 0x60, 8, 0x60, 24, 0x5f, 0xf0, 0x50]);
    code.extend([0x3d, 0x5f, 0x5f, 0x3e, 0x3d, 0x5f, 0xf3]);
    let result = compare(code, vec![]);
    assert_eq!(
        U256::from_be_slice(result.output().unwrap()),
        U256::from(0x2a)
    );
}

#[test]
fn overlapping_copies_and_unwritten_memory_match_revm() {
    // Write one word, move it over itself, read past the end and hash it all.
    for (dest, src, len) in [(1, 0, 64), (0, 7, 90), (200, 3, 33), (5, 300, 40)] {
        let mut code = vec![0x7f];
        code.extend(1..=32u8);
        code.extend([0x5f, 0x52]);
        for value in [len, src, dest] {
            code.push(0x61);
            code.extend(u16::to_be_bytes(value));
        }
        code.extend([0x5e, 0x59, 0x5f, 0x20, 0x5f, 0x52, 0x59, 0x5f, 0xf3]);
        assert!(compare(code, vec![]).is_success());
    }
}
