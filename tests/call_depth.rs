//! Nest frames down to the protocol limit, on a default 2 MiB thread stack and on
//! the 8 MiB stack that lets the adapter run in place.
//!
//! The outer frame has depth 0 and a frame may start up to depth 1,024, so a
//! transaction can hold 1,025 frames. The next call returns zero and keeps
//! the forwarded gas.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    context_interface::result::{ExecutionResult, ResultAndState},
    database::InMemoryDB,
    primitives::{hardfork::SpecId, Address, Bytes, TxKind, B256, U256},
    state::{AccountInfo, Bytecode},
    Context, Database, ExecuteEvm, MainBuilder, MainContext,
};
use std::convert::Infallible;

const FRAMES: usize = 1_025;
const OWNER: Address = Address::repeat_byte(0x11);
const LOOP: Address = Address::repeat_byte(0x33);

/// The stack size a Rust thread gets by default.
const DEFAULT_STACK: usize = 2 << 20;
/// The stack size that the README recommends for worker threads.
const IN_PLACE_STACK: usize = 8 << 20;

fn on_stack<T: Send>(size: usize, run: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(size)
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
    for stack in [DEFAULT_STACK, IN_PLACE_STACK] {
        for opcode in [0xf1, 0xf2, 0xf4, 0xfa] {
            let got = on_stack(stack, || {
                compare(
                    &counting_call(opcode),
                    transaction(TxKind::Call(LOOP), vec![]),
                )
            });
            let depth = U256::from_be_slice(got.result.output().unwrap());
            assert_eq!(depth, U256::from(FRAMES), "opcode {opcode:#x}");
        }
    }
}

#[test]
fn creations_nest_to_the_protocol_limit() {
    for stack in [DEFAULT_STACK, IN_PLACE_STACK] {
        for opcode in [0xf0, 0xf5] {
            let got = on_stack(stack, || {
                compare(&[], transaction(TxKind::Create, nested_creation(opcode)))
            });
            assert!(matches!(got.result, ExecutionResult::Success { .. }));
            let created = got.state.values().filter(|account| account.is_created());
            assert_eq!(created.count(), FRAMES, "opcode {opcode:#x}");
        }
    }
}

/// Records the stack address at which the engine reads storage.
struct StackProbe {
    db: InMemoryDB,
    storage_read_at: usize,
}

impl Database for StackProbe {
    type Error = Infallible;

    fn basic(&mut self, address: Address) -> Result<Option<AccountInfo>, Infallible> {
        self.db.basic(address)
    }

    fn code_by_hash(&mut self, hash: B256) -> Result<Bytecode, Infallible> {
        self.db.code_by_hash(hash)
    }

    fn storage(&mut self, address: Address, slot: U256) -> Result<U256, Infallible> {
        let local = 0u8;
        self.storage_read_at = (&raw const local).addr();
        self.db.storage(address, slot)
    }

    fn block_hash(&mut self, number: u64) -> Result<B256, Infallible> {
        self.db.block_hash(number)
    }
}

/// Mapping a temporary stack costs several times more than a small transaction.
#[test]
fn a_large_enough_stack_runs_the_transaction_in_place() {
    for (stack, in_place) in [(DEFAULT_STACK, false), (IN_PLACE_STACK, true)] {
        let moved = on_stack(stack, || {
            let mut db = InMemoryDB::default();
            // PUSH0, SLOAD, STOP
            let code = Bytecode::new_legacy(Bytes::from_static(&[0x5f, 0x54, 0x00]));
            db.insert_account_info(LOOP, AccountInfo::default().with_code(code));
            let mut probe = StackProbe {
                db,
                storage_read_at: 0,
            };
            let context = Context::mainnet()
                .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
                .with_db(&mut probe);
            let mut tx = transaction(TxKind::Call(LOOP), vec![]);
            tx.gas_limit = 100_000;
            let got = GuillotineMiniEvm::try_new(context).unwrap().transact(tx);
            assert!(got.unwrap().result.is_success());
            let local = 0u8;
            (&raw const local).addr().abs_diff(probe.storage_read_at)
        });
        // This transaction uses far less than 1 MiB. Another stack starts further away.
        assert_eq!(moved < 1 << 20, in_place, "{stack} byte stack");
    }
}
