//! Nest frames down to the protocol limit on a default 2 MiB thread stack.
//!
//! The outer frame has depth 0 and a frame may start up to depth 1,024, so a
//! transaction can hold 1,025 frames. The next call returns zero and keeps
//! the forwarded gas.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    context_interface::result::{ExecutionResult, ResultAndState},
    database::InMemoryDB,
    primitives::{hardfork::SpecId, Address, Bytes, TxKind, U256},
    state::{AccountInfo, Bytecode},
    Context, ExecuteEvm, MainBuilder, MainContext,
};

const FRAMES: usize = 1_025;
const OWNER: Address = Address::repeat_byte(0x11);
const LOOP: Address = Address::repeat_byte(0x33);

/// Run on a new thread with the stack size a Rust thread gets by default.
fn on_default_stack<T: Send>(run: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn_scoped(scope, run)
            .unwrap()
            .join()
            .unwrap()
    })
}

fn compare(code: &[u8], tx: TxEnv) -> ResultAndState {
    let mut db = InMemoryDB::default();
    let funds = AccountInfo::from_balance(U256::from(1));
    db.insert_account_info(OWNER, funds);
    let code = Bytecode::new_legacy(Bytes::copy_from_slice(code));
    db.insert_account_info(LOOP, AccountInfo::default().with_code(code));
    let make = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| {
                cfg.spec = SpecId::CANCUN;
                // Each level keeps 1/64 of its gas, so 1,025 levels need a large budget.
                cfg.tx_gas_limit_cap = Some(u64::MAX);
            })
            .modify_block_chained(|block| block.gas_limit = u64::MAX)
            .with_db(db.clone())
    };
    let want = make().build_mainnet().transact(tx.clone()).unwrap();
    let got = GuillotineMiniEvm::try_new(make())
        .unwrap()
        .transact_with_accounting(tx)
        .unwrap();
    assert_eq!(want.result, got.result);
    let live = |out: &ResultAndState| {
        let state = out.state.iter();
        let state = state.filter(|(_, account)| !account.info.is_empty());
        state
            .map(|(address, account)| (*address, (account.info.nonce, account.info.code_hash)))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(live(&want), live(&got));
    got
}

fn transaction(kind: TxKind, data: Vec<u8>) -> TxEnv {
    TxEnv {
        caller: OWNER,
        kind,
        data: data.into(),
        gas_limit: 1 << 46,
        ..Default::default()
    }
}

/// Call this account with all gas, then return the callee's count plus one.
fn counting_call(opcode: u8) -> Vec<u8> {
    let mut code = vec![0x60, 32, 0x5f, 0x5f, 0x5f];
    if matches!(opcode, 0xf1 | 0xf2) {
        code.push(0x5f); // value
    }
    code.extend([0x30, 0x5a, opcode, 0x50]);
    code.extend([0x5f, 0x51, 0x60, 1, 0x01, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3]);
    code
}

/// Deploy a child from a copy of the running constructor.
fn nested_creation(opcode: u8) -> Vec<u8> {
    let mut code = vec![0x38, 0x5f, 0x5f, 0x39];
    if opcode == 0xf5 {
        code.push(0x5f); // salt
    }
    code.extend([0x38, 0x5f, 0x5f, opcode, 0x00]);
    code
}

#[test]
fn calls_nest_to_the_protocol_limit() {
    for opcode in [0xf1, 0xf2, 0xf4, 0xfa] {
        let got = on_default_stack(|| {
            compare(
                &counting_call(opcode),
                transaction(TxKind::Call(LOOP), vec![]),
            )
        });
        let depth = U256::from_be_slice(got.result.output().unwrap());
        assert_eq!(depth, U256::from(FRAMES), "opcode {opcode:#x}");
    }
}

#[test]
fn creations_nest_to_the_protocol_limit() {
    for opcode in [0xf0, 0xf5] {
        let got =
            on_default_stack(|| compare(&[], transaction(TxKind::Create, nested_creation(opcode))));
        assert!(matches!(got.result, ExecutionResult::Success { .. }));
        let created = got.state.values().filter(|account| account.is_created());
        assert_eq!(created.count(), FRAMES, "opcode {opcode:#x}");
    }
}
