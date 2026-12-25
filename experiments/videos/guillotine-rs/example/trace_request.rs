//! Engineering evidence: record every REVM `Database` call that one adapter
//! request makes, and measure how lazy loading scales. Copy into `examples/`.
use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    context_interface::transaction::{AccessList, AccessListItem},
    database::InMemoryDB,
    database_interface::Database,
    primitives::{address, hardfork::SpecId, Address, Bytes, TxKind, B256, U256},
    state::{AccountInfo, Bytecode},
    Context, MainContext,
};
use std::{cell::RefCell, rc::Rc};

type Calls = Rc<RefCell<Vec<String>>>;

struct Recorder {
    inner: InMemoryDB,
    calls: Calls,
}

impl Database for Recorder {
    type Error = <InMemoryDB as Database>::Error;
    fn basic(&mut self, a: Address) -> Result<Option<AccountInfo>, Self::Error> {
        self.calls.borrow_mut().push(format!("basic {a}"));
        self.inner.basic(a)
    }
    fn code_by_hash(&mut self, h: B256) -> Result<Bytecode, Self::Error> {
        self.calls.borrow_mut().push("code_by_hash".into());
        self.inner.code_by_hash(h)
    }
    fn storage(&mut self, a: Address, s: U256) -> Result<U256, Self::Error> {
        self.calls
            .borrow_mut()
            .push(format!("storage {a} slot {s}"));
        self.inner.storage(a, s)
    }
    fn block_hash(&mut self, n: u64) -> Result<B256, Self::Error> {
        self.calls.borrow_mut().push(format!("block_hash {n}"));
        self.inner.block_hash(n)
    }
}

const TARGET: Address = address!("1000000000000000000000000000000000000000");

fn run(code: Vec<u8>, slots: u64, warm: bool) -> (u64, U256, Vec<String>) {
    let mut inner = InMemoryDB::default();
    let code = Bytecode::new_raw(Bytes::from(code));
    inner.insert_account_info(TARGET, AccountInfo::default().with_code(code));
    for s in 0..slots {
        inner
            .insert_account_storage(TARGET, U256::from(s), U256::from(41 + s))
            .unwrap();
    }
    let calls = Calls::default();
    let db = Recorder {
        inner,
        calls: calls.clone(),
    };
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db);
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    let mut tx = TxEnv::builder()
        .kind(TxKind::Call(TARGET))
        .gas_limit(1_000_000);
    if warm {
        tx = tx.access_list(AccessList(vec![AccessListItem {
            address: TARGET,
            storage_keys: vec![B256::ZERO],
        }]));
    }
    let out = evm.transact(tx.build().unwrap()).unwrap();
    assert!(out.result.is_success());
    let word = U256::from_be_slice(out.result.output().unwrap());
    let calls = calls.borrow().clone();
    (out.result.gas_used(), word, calls)
}

fn main() {
    // slot0 = SLOAD(0) + 1; return slot0
    let counter = vec![
        0x5f, 0x54, 0x60, 0x01, 0x01, 0x80, 0x5f, 0x55, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3,
    ];
    let (gas, word, calls) = run(counter.clone(), 1, false);
    println!("counter: output {word}, gas {gas}");
    for (i, call) in calls.iter().enumerate() {
        println!("  db call {}: {call}", i + 1);
    }
    let (warm_gas, _, _) = run(counter, 1, true);
    println!("counter with slot 0 in access list: gas {warm_gas}");

    // Read the first n of 256 populated slots; count database storage calls.
    for n in [1u8, 4, 16, 64] {
        let mut code = vec![0x5f]; // running sum
        for s in 0..n {
            code.extend([0x60, s, 0x54, 0x01]);
        }
        code.extend([0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3]);
        let (gas, _, calls) = run(code, 256, false);
        let reads = calls.iter().filter(|c| c.starts_with("storage")).count();
        println!("reads {n} of 256 slots: {reads} storage calls, gas {gas}");
    }
}
