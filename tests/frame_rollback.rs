//! A failed CALL, CREATE or CREATE2 frame must undo every state change it made.
//!
//! Each case runs the same transaction through REVM and compares the output,
//! logs, changed storage slots and gas. Later frames in the same transaction
//! make leaked nonces, code and transient storage visible in those results.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::{
        result::{ExecutionResult, ResultAndState},
        TxEnv,
    },
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, Address, Bytes, Log, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, ExecuteEvm, MainBuilder, MainContext,
};
use std::collections::BTreeMap;

const SENDER: Address = address!("a94f5374fce5edbc8e2a8697c15331677e6ebf0b");
/// Runs the failing frame twice and returns what it observes.
const OUTER: Address = address!("1000000000000000000000000000000000000000");
/// Holds the failing code when the frame is a CALL.
const CHILD: Address = address!("2000000000000000000000000000000000000000");
/// Applies the effect when the failing frame reaches it through a nested call.
const HELPER: Address = address!("3000000000000000000000000000000000000000");

const INTRINSIC_GAS: u64 = 21_000;

/// Everything both engines report, with gas in transaction terms.
#[derive(Debug, PartialEq)]
struct Outcome {
    output: Option<Bytes>,
    logs: Vec<Log>,
    storage: BTreeMap<(Address, U256), U256>,
    deleted: std::collections::BTreeSet<Address>,
    gas_used: u64,
    gas_refunded: u64,
}

fn outcome(ResultAndState { result, state }: ResultAndState, base_gas: u64) -> Outcome {
    let refund = match result {
        ExecutionResult::Success { gas_refunded, .. } => gas_refunded,
        _ => 0,
    };
    // The adapter reports execution gas before the refund and the refund before its cap.
    let (gas_used, gas_refunded) = if base_gas == 0 {
        (result.gas_used(), refund)
    } else {
        let spent = result.gas_used() + base_gas;
        let refund = refund.min(spent / 5);
        (spent - refund, refund)
    };
    Outcome {
        output: result.output().cloned(),
        logs: result.logs().to_vec(),
        deleted: state
            .iter()
            .filter(|(_, a)| a.is_selfdestructed())
            .map(|(addr, _)| *addr)
            .collect(),
        storage: state
            .iter()
            .flat_map(|(address, account)| {
                account
                    .changed_storage_slots()
                    .map(|(slot, value)| ((*address, *slot), value.present_value))
            })
            .collect(),
        gas_used,
        gas_refunded,
    }
}

/// Call `OUTER` in both engines. Returns the REVM outcome, then the adapter's.
/// Every account holds 100 wei. A contract also has 5 in storage slot 0, so a slot that
/// is wrongly reported as cleared differs. One without code was only funded.
fn run(spec: SpecId, gas_limit: u64, contracts: &[(Address, Vec<u8>)]) -> (Outcome, Outcome) {
    let mut db = InMemoryDB::default();
    let funds = AccountInfo::from_balance(U256::from(10).pow(U256::from(18)));
    db.insert_account_info(SENDER, funds);
    for (address, code) in contracts {
        let is_contract = !code.is_empty();
        let info = AccountInfo {
            balance: U256::from(100),
            nonce: u64::from(is_contract),
            ..Default::default()
        };
        let code = Bytecode::new_raw(code.clone().into());
        db.insert_account_info(*address, info.with_code(code));
        if is_contract {
            db.insert_account_storage(*address, U256::ZERO, U256::from(5))
                .unwrap();
        }
    }
    let context = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .with_db(db.clone())
    };
    let tx = |gas_limit| {
        TxEnv::builder()
            .caller(SENDER)
            .kind(TxKind::Call(OUTER))
            .gas_limit(gas_limit)
            .build()
            .unwrap()
    };
    let expected = context().build_mainnet().transact(tx(gas_limit)).unwrap();
    assert!(expected.result.is_success(), "{:?}", expected.result);
    let actual = GuillotineMiniEvm::new(context())
        .transact(tx(gas_limit - INTRINSIC_GAS))
        .unwrap();
    (outcome(expected, 0), outcome(actual, INTRINSIC_GAS))
}

fn push_address(address: Address) -> Vec<u8> {
    [&[0x73], address.as_slice()].concat()
}

/// `CALL(gas, to, 0, 0, input_len, 0, 32)`, leaving the status on the stack.
fn call(to: Address, input_len: u8) -> Vec<u8> {
    [
        &[0x60, 32, 0x5f, 0x60, input_len, 0x5f, 0x5f][..],
        &push_address(to),
        &[0x5a, 0xf1],
    ]
    .concat()
}

/// Return the word on top of the stack.
const RETURN_TOP: [u8; 6] = [0x5f, 0x52, 0x60, 32, 0x5f, 0xf3];

/// State changes that leave one word on the stack.
fn effects() -> [(&'static str, Vec<u8>); 6] {
    [
        // SSTORE(0, SLOAD(0) + 1)
        ("storage", vec![0x5f, 0x54, 0x60, 1, 1, 0x80, 0x5f, 0x55]),
        // TSTORE(0, TLOAD(0) + 1)
        ("transient", vec![0x5f, 0x5c, 0x60, 1, 1, 0x80, 0x5f, 0x5d]),
        // LOG0(0, 0)
        ("log", vec![0x5f, 0x5f, 0xa0, 0x5f]),
        // SSTORE(1, 1), SSTORE(1, 0)
        (
            "refund",
            vec![0x60, 1, 0x60, 1, 0x55, 0x5f, 0x60, 1, 0x55, 0x5f],
        ),
        // CREATE a contract with one byte of code, which also bumps the creator's nonce.
        // Leaked code or nonces make the second run collide or use another address.
        (
            "creation",
            vec![
                0x63, 0x60, 1, 0x5f, 0xf3, 0x5f, 0x52, 0x60, 4, 0x60, 28, 0x5f, 0xf0,
            ],
        ),
        // CALL(0, OUTER, 1, 0, 0, 0, 0), SELFBALANCE. The stipend pays for OUTER's early STOP.
        (
            "balance",
            [
                &[0x5f, 0x5f, 0x5f, 0x5f, 0x60, 1][..],
                &push_address(OUTER),
                &[0x5f, 0xf1, 0x50, 0x47],
            ]
            .concat(),
        ),
    ]
}

#[derive(Clone, Copy, Debug)]
enum Frame {
    Call,
    Create,
    Create2,
}

/// Outer contract: apply the effect through HELPER, run the failing frame twice, then
/// return HELPER's word, both statuses, the last return data and SELFBALANCE.
fn outer(frame: Frame, init_code: &[u8]) -> Vec<u8> {
    // Accept transfers from the frames below without running the rest again.
    let mut code = [
        &[0x33][..],
        &push_address(SENDER),
        &[0x14, 0x60, 27, 0x57, 0x00, 0x5b],
    ]
    .concat();
    assert_eq!(code.len(), 28);
    // MSTORE(128, 0). The native engine also charges a zero-length RETURNDATACOPY for
    // memory expansion. That difference is not under test, so expand memory up front.
    code.extend([0x5f, 0x60, 128, 0x52]);
    code.extend(call(HELPER, 0));
    code.push(0x50);
    for (run, status) in [(0_u8, 32_u8), (1, 64)] {
        match frame {
            // Only the second call has input, which makes CHILD succeed.
            Frame::Call => {
                code.extend([0x5f, 0x5f, 0x60, run, 0x5f, 0x60, 5]);
                code.extend(push_address(CHILD));
                code.extend([0x5a, 0xf1]);
            }
            Frame::Create | Frame::Create2 => {
                let len = u16::try_from(init_code.len()).unwrap().to_be_bytes();
                // The init code follows this contract at offset 256.
                code.extend([0x61, len[0], len[1], 0x61, 1, 0, 0x60, 128, 0x39]);
                if matches!(frame, Frame::Create2) {
                    code.extend([0x60, 7]);
                }
                code.extend([0x61, len[0], len[1], 0x60, 128, 0x60, 5]);
                code.push(if matches!(frame, Frame::Create) {
                    0xf0
                } else {
                    0xf5
                });
            }
        }
        code.extend([0x60, status, 0x52]);
        // RETURNDATACOPY(96, 0, RETURNDATASIZE)
        code.extend([0x3d, 0x5f, 0x60, 96, 0x3e]);
    }
    code.extend([0x47, 0x60, 128, 0x52, 0x60, 160, 0x5f, 0xf3]);
    assert!(code.len() <= 256, "outer contract is {} bytes", code.len());
    code.resize(256, 0);
    code.extend_from_slice(init_code);
    code
}

#[test]
fn failed_frames_undo_every_state_change() {
    // Each ending consumes the effect's word. RETURN(0, n) deploys n zero bytes.
    let revert = (
        "REVERT",
        vec![0x5f, 0x52, 0x60, 32, 0x5f, 0xfd],
        100_000_000,
    );
    let halt = ("INVALID", vec![0xfe], 100_000_000);
    let deposit = (
        "code deposit out of gas",
        vec![0x50, 0x61, 0x60, 0, 0x5f, 0xf3],
        4_000_000,
    );
    let oversized = (
        "oversized code",
        vec![0x50, 0x61, 0x60, 1, 0x5f, 0xf3],
        100_000_000,
    );

    let mut leaks = Vec::new();
    for frame in [Frame::Call, Frame::Create, Frame::Create2] {
        let endings = match frame {
            Frame::Call => vec![&revert, &halt],
            _ => vec![&revert, &halt, &deposit, &oversized],
        };
        for (ending, failure, gas_limit) in endings {
            for (effect, body) in effects() {
                let helper = [&body[..], &RETURN_TOP].concat();
                // CALL HELPER, then load the word it returned.
                let nested = [&call(HELPER, 0)[..], &[0x50, 0x5f, 0x51]].concat();
                for (place, body) in [("own", &body), ("nested", &nested)] {
                    // Succeed only when called with input. Init code never has any.
                    let target = u8::try_from(body.len() + 4 + failure.len()).unwrap();
                    let child = [
                        &body[..],
                        &[0x36, 0x60, target, 0x57],
                        failure,
                        &[0x5b],
                        &RETURN_TOP,
                    ]
                    .concat();
                    let (expected, actual) = run(
                        SpecId::CANCUN,
                        *gas_limit,
                        &[
                            (OUTER, outer(frame, &child)),
                            (CHILD, child),
                            (HELPER, helper.clone()),
                        ],
                    );
                    if actual != expected {
                        leaks.push(format!(
                            "{frame:?} / {ending} / {place} {effect}\n  revm {expected:?}\n  mini {actual:?}"
                        ));
                    }
                }
            }
        }
    }
    assert!(
        leaks.is_empty(),
        "{} failed frames leaked state:\n{}",
        leaks.len(),
        leaks.join("\n")
    );
}

#[test]
fn slot_written_only_by_a_failed_frame_is_unchanged() {
    // SSTORE(0, 1), REVERT(0, 0)
    let child = vec![0x60, 1, 0x5f, 0x55, 0x5f, 0x5f, 0xfd];
    let code = [&call(CHILD, 0)[..], &RETURN_TOP].concat();
    let (expected, actual) = run(SpecId::CANCUN, 1_000_000, &[(OUTER, code), (CHILD, child)]);
    assert!(expected.storage.is_empty());
    assert_eq!(actual, expected);
}

#[test]
fn halted_frames_cancel_selfdestructs() {
    // Without input HELPER writes storage, with input it destroys itself.
    let helper = [
        &[0x36, 0x60, 9, 0x57, 0x60, 1, 0x5f, 0x55, 0x00, 0x5b][..],
        &push_address(OUTER),
        &[0xff],
    ]
    .concat();
    let child = [&call(HELPER, 1)[..], &[0xfe]].concat();
    for frame in [Frame::Call, Frame::Create, Frame::Create2] {
        let (expected, actual) = run(
            SpecId::SHANGHAI,
            100_000_000,
            &[
                (OUTER, outer(frame, &child)),
                (CHILD, child.clone()),
                (HELPER, helper.clone()),
            ],
        );
        assert_eq!(expected.storage.len(), 1);
        assert_eq!(actual, expected, "{frame:?}");
    }
}

#[test]
fn failed_precompile_call_returns_its_value() {
    // BLAKE2F rejects empty input.
    let blake2f = address!("0000000000000000000000000000000000000009");
    let code = [
        &[0x5f, 0x5f, 0x5f, 0x5f, 0x60, 5][..],
        &push_address(blake2f),
        &[0x61, 0xff, 0xff, 0xf1, 0x50, 0x47],
        &RETURN_TOP,
    ]
    .concat();
    let (expected, actual) = run(
        SpecId::CANCUN,
        1_000_000,
        &[(OUTER, code), (blake2f, vec![])],
    );
    assert_eq!(actual, expected);
}

#[test]
fn failed_creation_keeps_the_balance_of_a_funded_address() {
    // The init code calls its own address, so native state holds the account's
    // code but not the balance and nonce that the rollback discards.
    let init_code = [
        0x5f, 0x5f, 0x5f, 0x5f, 0x5f, 0x30, 0x5a, 0xf1, 0x5f, 0x5f, 0xfd,
    ];
    let created = OUTER.create(1);
    let code = [
        // CREATE(5, 21, 11) from the word at 0
        &[0x6a][..],
        &init_code,
        &[0x5f, 0x52, 0x60, 11, 0x60, 21, 0x60, 5, 0xf0, 0x50],
        // CALL(gas, created, 1, 0, 0, 0, 0)
        &[0x5f, 0x5f, 0x5f, 0x5f, 0x60, 1],
        &push_address(created),
        &[0x5a, 0xf1, 0x50],
        &push_address(created),
        &[0x31],
        &RETURN_TOP,
    ]
    .concat();
    let (expected, actual) = run(
        SpecId::CANCUN,
        1_000_000,
        &[(OUTER, code), (created, vec![])],
    );
    assert_eq!(
        expected.output,
        Some(U256::from(101).to_be_bytes::<32>().into())
    );
    assert_eq!(actual, expected);
}

#[test]
fn creation_reads_a_funded_target_before_adding_its_endowment() {
    // CREATE(5, 28, 4) runs SELFBALANCE, PUSH0, SSTORE, STOP.
    let created = OUTER.create(1);
    let code = [
        &[
            0x63, 0x47, 0x5f, 0x55, 0x00, 0x5f, 0x52, 0x60, 4, 0x60, 28, 0x60, 5, 0xf0, 0x31,
        ][..],
        &RETURN_TOP,
    ]
    .concat();
    let (expected, actual) = run(
        SpecId::CANCUN,
        1_000_000,
        &[(OUTER, code), (created, vec![])],
    );
    assert_eq!(
        expected.output,
        Some(U256::from(105).to_be_bytes::<32>().into())
    );
    assert_eq!(actual, expected);
}

#[test]
fn creation_refuses_an_occupied_target_loaded_from_the_database() {
    let created = OUTER.create(1);
    let code = [&[0x5f, 0x5f, 0x5f, 0xf0][..], &RETURN_TOP].concat();
    let (expected, actual) = run(
        SpecId::CANCUN,
        1_000_000,
        &[(OUTER, code), (created, vec![0])],
    );
    assert_eq!(expected.output, Some(U256::ZERO.to_be_bytes::<32>().into()));
    assert_eq!(actual, expected);
}
