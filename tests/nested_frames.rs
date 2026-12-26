//! Nested call-frame semantics through the public adapter.
//!
//! Each scenario is checked twice: against literal values derived from the EVM
//! rules, and against REVM's own interpreter running the same transaction.

use std::collections::BTreeMap;

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::{result::ExecutionResult, TxEnv},
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, keccak256, Address, Bytes, TxKind, B256, U256},
    state::{AccountInfo, Bytecode, EvmState},
    Context, ExecuteEvm, MainBuilder, MainContext,
};

const SENDER: Address = address!("a94f5374fce5edbc8e2a8697c15331677e6ebf0b");
const PARENT: Address = address!("1000000000000000000000000000000000000000");
const CHILD: Address = address!("2000000000000000000000000000000000000000");
const GRANDCHILD: Address = address!("3000000000000000000000000000000000000000");

const STOP: u8 = 0x00;
const ADDRESS: u8 = 0x30;
const BALANCE: u8 = 0x31;
const ORIGIN: u8 = 0x32;
const CALLER: u8 = 0x33;
const CALLVALUE: u8 = 0x34;
const CALLDATASIZE: u8 = 0x36;
const RETURNDATASIZE: u8 = 0x3d;
const RETURNDATACOPY: u8 = 0x3e;
const COINBASE: u8 = 0x41;
const TIMESTAMP: u8 = 0x42;
const NUMBER: u8 = 0x43;
const PREVRANDAO: u8 = 0x44;
const GASLIMIT: u8 = 0x45;
const CHAINID: u8 = 0x46;
const SELFBALANCE: u8 = 0x47;
const BASEFEE: u8 = 0x48;
const BLOBBASEFEE: u8 = 0x4a;
const MSTORE: u8 = 0x52;
const SLOAD: u8 = 0x54;
const SSTORE: u8 = 0x55;
const JUMPI: u8 = 0x57;
const JUMPDEST: u8 = 0x5b;
const TLOAD: u8 = 0x5c;
const TSTORE: u8 = 0x5d;
const LOG0: u8 = 0xa0;
const CREATE: u8 = 0xf0;
const CALL: u8 = 0xf1;
const CALLCODE: u8 = 0xf2;
const RETURN: u8 = 0xf3;
const DELEGATECALL: u8 = 0xf4;
const CREATE2: u8 = 0xf5;
const STATICCALL: u8 = 0xfa;
const REVERT: u8 = 0xfd;
const INVALID: u8 = 0xfe;
const SELFDESTRUCT: u8 = 0xff;

/// Gas forwarded to every nested call.
const CHILD_GAS: u64 = 300_000;

/// Minimal bytecode builder. Operands are listed with the stack top last.
#[derive(Clone, Default)]
struct Asm(Vec<u8>);

impl Asm {
    fn op(mut self, op: u8) -> Self {
        self.0.push(op);
        self
    }

    fn push(mut self, value: U256) -> Self {
        let bytes = value.to_be_bytes_trimmed_vec();
        self.0.push(0x5f + bytes.len() as u8);
        self.0.extend_from_slice(&bytes);
        self
    }

    /// Store `value` at `slot` with `SSTORE` or `TSTORE`.
    fn store(self, op: u8, slot: u64, value: u64) -> Self {
        self.push(U256::from(value)).push(U256::from(slot)).op(op)
    }

    /// Store the stack top in 32-byte memory word `index`.
    fn save(self, index: u64) -> Self {
        self.push(U256::from(index * 32)).op(MSTORE)
    }

    /// Leave the success flag of a call that writes no memory on the stack.
    fn call(self, op: u8, to: Address, value: u64, input_len: u64) -> Self {
        self.call_with_gas(op, CHILD_GAS, to, value, input_len)
    }

    fn call_with_gas(self, op: u8, gas: u64, to: Address, value: u64, input_len: u64) -> Self {
        let asm = self
            .push(U256::ZERO)
            .push(U256::ZERO)
            .push(U256::from(input_len))
            .push(U256::ZERO);
        let asm = match op {
            CALL | CALLCODE => asm.push(U256::from(value)),
            _ => asm,
        };
        asm.push(U256::from_be_slice(to.as_slice()))
            .push(U256::from(gas))
            .op(op)
    }

    /// Copy one word of return data into memory word `index`.
    fn save_returned_word(self, index: u64) -> Self {
        self.push(U256::from(32))
            .push(U256::ZERO)
            .push(U256::from(index * 32))
            .op(RETURNDATACOPY)
    }

    /// Run `when_input` if there is calldata and `otherwise` if not.
    fn if_calldata(self, when_input: Asm, otherwise: Asm) -> Self {
        let mut asm = self.op(CALLDATASIZE);
        // PUSH2 keeps the destination width fixed.
        let dest = asm.0.len() + 4 + otherwise.0.len();
        asm.0.push(0x61);
        asm.0.extend_from_slice(&(dest as u16).to_be_bytes());
        asm.0.push(JUMPI);
        asm.0.extend_from_slice(&otherwise.0);
        asm.0.push(JUMPDEST);
        asm.0.extend_from_slice(&when_input.0);
        asm
    }

    fn finish(self, op: u8, words: u64) -> Self {
        self.push(U256::from(words * 32)).push(U256::ZERO).op(op)
    }
}

fn word(value: u64) -> U256 {
    U256::from(value)
}

fn address_word(address: Address) -> U256 {
    U256::from_be_slice(address.as_slice())
}

type Storage = BTreeMap<(Address, U256), U256>;

fn changed_storage(state: &EvmState) -> Storage {
    state
        .iter()
        .flat_map(|(address, account)| {
            account
                .changed_storage_slots()
                .map(|(slot, value)| ((*address, *slot), value.present_value))
        })
        .collect()
}

fn database(contracts: &[(Address, u64, &Asm)]) -> InMemoryDB {
    let mut db = InMemoryDB::default();
    db.insert_account_info(SENDER, AccountInfo::from_balance(word(1_000_000)));
    for (address, balance, code) in contracts {
        db.insert_account_info(
            *address,
            AccountInfo {
                balance: word(*balance),
                nonce: 1,
                ..Default::default()
            }
            .with_code(Bytecode::new_raw(code.0.clone().into())),
        );
    }
    db
}

struct Outcome {
    words: Vec<U256>,
    storage: Storage,
}

/// Run `PARENT` on both engines, require agreement, and return the native outcome.
fn run(label: &str, db: InMemoryDB, value: u64) -> Outcome {
    run_at(SpecId::CANCUN, label, db, value)
}

fn run_at(spec: SpecId, label: &str, db: InMemoryDB, value: u64) -> Outcome {
    run_at_height(spec, label, db, value, 0)
}

fn run_at_height(spec: SpecId, label: &str, db: InMemoryDB, value: u64, height: u64) -> Outcome {
    run_with_limit(spec, label, db, value, height, 2_000_000)
}

fn run_with_limit(
    spec: SpecId,
    label: &str,
    db: InMemoryDB,
    value: u64,
    height: u64,
    limit: u64,
) -> Outcome {
    let ctx = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .modify_block_chained(|block| {
                block.basefee = 0;
                block.number = word(height);
            })
            .with_db(db.clone())
    };
    let tx = TxEnv::builder()
        .caller(SENDER)
        .kind(TxKind::Call(PARENT))
        .value(word(value))
        .gas_limit(limit)
        .gas_price(0)
        .build()
        .unwrap();
    let expected = ctx().build_mainnet().transact(tx.clone()).unwrap();
    let mut tx = tx;
    tx.gas_limit -= 21_000;
    let actual = GuillotineMiniEvm::try_new(ctx())
        .unwrap()
        .transact(tx)
        .unwrap();

    let ExecutionResult::Success {
        gas_used,
        gas_refunded,
        output,
        logs,
        ..
    } = &actual.result
    else {
        panic!("{label}: {:?}", actual.result);
    };
    let ExecutionResult::Success {
        gas_used: expected_gas,
        gas_refunded: expected_refund,
        output: expected_output,
        logs: expected_logs,
        ..
    } = &expected.result
    else {
        panic!("{label}: REVM {:?}", expected.result);
    };
    assert_eq!(output.data(), expected_output.data(), "{label}: output");
    assert_eq!(logs, expected_logs, "{label}: logs");
    assert_eq!(gas_refunded, expected_refund, "{label}: refund");
    // The adapter reports execution gas before the intrinsic charge and refund.
    assert_eq!(
        gas_used + 21_000 - gas_refunded,
        *expected_gas,
        "{label}: gas"
    );
    // With gas price zero, compare the balance delta set independently of
    // fee/nonce bookkeeping. This also checks value-only child accounts.
    let balances = |state: &EvmState| {
        state
            .iter()
            .filter_map(|(address, account)| {
                let before = db
                    .cache
                    .accounts
                    .get(address)
                    .map(|a| a.info.balance)
                    .unwrap_or_default();
                (before != account.info.balance).then_some((*address, account.info.balance))
            })
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(
        balances(&actual.state),
        balances(&expected.state),
        "{label}: balances"
    );
    for account in actual.state.values() {
        assert!(account.is_touched(), "{label}: missing touch flag");
    }
    let storage = changed_storage(&actual.state);
    assert_eq!(
        storage,
        changed_storage(&expected.state),
        "{label}: storage"
    );
    Outcome {
        words: output
            .data()
            .chunks(32)
            .map(U256::from_be_slice)
            .collect::<Vec<_>>(),
        storage,
    }
}

/// A failed child must undo everything below it, including a grandchild that
/// succeeded and a reentrant write to a slot its parent had already changed,
/// while the parent's own earlier writes survive.
#[test]
fn failed_child_rolls_back_its_whole_subtree_and_nothing_else() {
    // Reentered with calldata, the parent overwrites what it wrote earlier.
    let parent = Asm::default().if_calldata(
        Asm::default()
            .store(SSTORE, 0, 0xbad)
            .store(TSTORE, 0, 0xbad)
            .op(STOP),
        Asm::default()
            .store(SSTORE, 0, 0xa1)
            .store(TSTORE, 0, 0xa2)
            .call(CALL, CHILD, 5, 0)
            .save(0)
            .op(RETURNDATASIZE)
            .save(1)
            .push(U256::ZERO)
            .op(SLOAD)
            .save(2)
            .push(U256::ZERO)
            .op(TLOAD)
            .save(3)
            .op(SELFBALANCE)
            .save(4)
            .push(address_word(CHILD))
            .op(BALANCE)
            .save(5)
            .push(address_word(GRANDCHILD))
            .op(BALANCE)
            .save(6)
            // Ask the child for its own slot 1 after the first frame has ended.
            .call(STATICCALL, CHILD, 0, 1)
            .op(0x50)
            .save_returned_word(7)
            .store(SSTORE, 3, 0xa3)
            .finish(RETURN, 8),
    );
    // A LOG0 from a successful grandchild must disappear when its parent fails.
    let grandchild = Asm::default()
        .store(SSTORE, 7, 0x77)
        .push(U256::ZERO)
        .push(U256::ZERO)
        .op(0xa0)
        .op(STOP);
    let child = |ending: u8| {
        Asm::default().if_calldata(
            Asm::default()
                .push(word(1))
                .op(SLOAD)
                .save(0)
                .finish(RETURN, 1),
            Asm::default()
                .store(SSTORE, 1, 0x22)
                .store(SSTORE, 2, 0) // Clears a nonzero slot and earns a refund.
                .call(CALL, GRANDCHILD, 3, 0)
                .op(0x50)
                .call(CALL, PARENT, 0, 1)
                .op(0x50)
                .push(word(0xdead))
                .save(0)
                .finish(ending, 1),
        )
    };

    for (label, ending, returned) in [("revert", REVERT, 32), ("exceptional halt", INVALID, 0)] {
        let child = child(ending);
        let mut db = database(&[
            (PARENT, 100, &parent),
            (CHILD, 10, &child),
            (GRANDCHILD, 1, &grandchild),
        ]);
        db.insert_account_storage(CHILD, word(1), word(0x11))
            .unwrap();
        db.insert_account_storage(CHILD, word(2), word(0x55))
            .unwrap();
        let outcome = run(label, db, 0);
        assert_eq!(
            outcome.words,
            [0, returned, 0xa1, 0xa2, 100, 10, 1, 0x11].map(word),
            "{label}"
        );
        assert_eq!(
            outcome.storage,
            Storage::from([
                ((PARENT, word(0)), word(0xa1)),
                ((PARENT, word(3)), word(0xa3)),
            ]),
            "{label}"
        );
    }

    // Control: the same child returning normally commits every one of those effects.
    let child = child(RETURN);
    let mut db = database(&[
        (PARENT, 100, &parent),
        (CHILD, 10, &child),
        (GRANDCHILD, 1, &grandchild),
    ]);
    db.insert_account_storage(CHILD, word(1), word(0x11))
        .unwrap();
    db.insert_account_storage(CHILD, word(2), word(0x55))
        .unwrap();
    let outcome = run("success", db, 0);
    assert_eq!(
        outcome.words,
        [1, 32, 0xbad, 0xbad, 95, 12, 4, 0x22].map(word)
    );
    assert_eq!(
        outcome.storage,
        Storage::from([
            ((PARENT, word(0)), word(0xbad)),
            ((PARENT, word(3)), word(0xa3)),
            ((CHILD, word(1)), word(0x22)),
            ((CHILD, word(2)), U256::ZERO),
            ((GRANDCHILD, word(7)), word(0x77)),
        ])
    );
}

/// The call kind decides whose storage is written and which caller, address
/// and value the callee observes. Proxies depend on the DELEGATECALL row.
#[test]
fn call_kinds_select_storage_owner_caller_and_value() {
    // Record CALLER, ADDRESS and CALLVALUE in slots 1..=3.
    let recorder = [CALLER, ADDRESS, CALLVALUE]
        .into_iter()
        .zip(1u64..)
        .fold(Asm::default(), |asm, (op, slot)| {
            asm.op(op).push(word(slot)).op(SSTORE)
        })
        .op(STOP);

    for (label, op, tx_value, owner, caller, value) in [
        ("CALL", CALL, 9, CHILD, PARENT, 4),
        ("CALLCODE", CALLCODE, 9, PARENT, PARENT, 4),
        ("DELEGATECALL", DELEGATECALL, 9, PARENT, SENDER, 9),
    ] {
        let parent = Asm::default()
            .call(op, CHILD, 4, 0)
            .save(0)
            .finish(RETURN, 1);
        let db = database(&[(PARENT, 100, &parent), (CHILD, 0, &recorder)]);
        let outcome = run(label, db, tx_value);
        assert_eq!(outcome.words, [word(1)], "{label}");
        let expected = Storage::from([
            ((owner, word(1)), address_word(caller)),
            ((owner, word(2)), address_word(owner)),
            ((owner, word(3)), word(value)),
        ]);
        assert_eq!(outcome.storage, expected, "{label}");
    }
}

/// STATICCALL protection must reach frames opened by an ordinary CALL or
/// DELEGATECALL further down, for every state-changing instruction.
#[test]
fn static_context_blocks_every_state_change_in_nested_frames() {
    let writes = [
        ("SSTORE", Asm::default().store(SSTORE, 0, 1)),
        ("TSTORE", Asm::default().store(TSTORE, 0, 1)),
        ("LOG0", Asm::default().finish(LOG0, 0)),
        (
            "CREATE",
            Asm::default()
                .push(U256::ZERO)
                .push(U256::ZERO)
                .push(U256::ZERO)
                .op(CREATE),
        ),
        (
            "CREATE2",
            Asm::default()
                .push(U256::ZERO)
                .push(U256::ZERO)
                .push(U256::ZERO)
                .push(U256::ZERO)
                .op(CREATE2),
        ),
        (
            "SELFDESTRUCT",
            Asm::default().push(address_word(PARENT)).op(SELFDESTRUCT),
        ),
        (
            "CALL with value",
            Asm::default().call(
                CALL,
                address!("00000000000000000000000000000000000000ff"),
                1,
                0,
            ),
        ),
    ];
    for (name, write) in writes {
        for inner in [CALL, DELEGATECALL] {
            for (outer, allowed) in [(STATICCALL, 0), (CALL, 1)] {
                let label = format!("{name} via {outer:#x} -> {inner:#x}");
                // Forward less gas inward so the child can still report after
                // the grandchild burns its whole allowance.
                let child = Asm::default().call_with_gas(inner, 100_000, GRANDCHILD, 0, 0);
                let child = child.save(0).finish(RETURN, 1);
                let parent = Asm::default()
                    .call(outer, CHILD, 0, 0)
                    .save(0)
                    .save_returned_word(1)
                    .finish(RETURN, 2);
                let grandchild = write.clone().op(STOP);
                let db = database(&[
                    (PARENT, 100, &parent),
                    (CHILD, 100, &child),
                    (GRANDCHILD, 100, &grandchild),
                ]);
                let outcome = run(&label, db, 0);
                // The child itself completes; only the writing frame fails.
                assert_eq!(outcome.words, [1, allowed].map(word), "{label}");
                let writer = if inner == CALL { GRANDCHILD } else { CHILD };
                let expected = if name == "SSTORE" && allowed == 1 {
                    Storage::from([((writer, U256::ZERO), word(1))])
                } else {
                    Storage::new()
                };
                assert_eq!(outcome.storage, expected, "{label}");
            }
        }
    }
}

/// Contracts deployed during a call get the protocol-defined address, run
/// their constructor in their own storage, and are callable afterwards. A
/// reverting constructor leaves only its payload and the spent nonce behind.
#[test]
fn factory_deploys_callable_contracts_and_discards_failed_constructors() {
    const SALT: u64 = 0x5a17;
    // Runtime: return ADDRESS.
    let runtime = Asm::default().op(ADDRESS).save(0).finish(RETURN, 1).0;
    let returns_runtime = |ending: u8| {
        Asm::default()
            .push(U256::from_be_slice(&runtime))
            .save(0)
            .push(word(runtime.len() as u64))
            .push(word(32 - runtime.len() as u64))
            .op(ending)
            .0
    };
    let reverting = returns_runtime(REVERT);
    // Constructor: SSTORE(0, CALLVALUE), then return the runtime.
    let mut deploying = Asm::default().op(CALLVALUE).push(U256::ZERO).op(SSTORE).0;
    deploying.extend(returns_runtime(RETURN));

    // Nonce 0x7f is the largest one that RLP encodes as a bare byte.
    for (label, op, nonce) in [
        ("CREATE", CREATE, 1),
        ("CREATE at nonce 0x7f", CREATE, 0x7e),
        ("CREATE at nonce 0x80", CREATE, 0x7f),
        ("CREATE at nonce 0x100", CREATE, 0xff),
        ("CREATE at nonce 0x10000", CREATE, 0xffff),
        ("CREATE2", CREATE2, 1),
    ] {
        let deploy = |asm: Asm, code: &[u8]| {
            assert!(code.len() <= 32);
            let asm = asm.push(U256::from_be_slice(code)).save(9);
            let asm = if op == CREATE2 {
                asm.push(word(SALT))
            } else {
                asm
            };
            asm.push(word(code.len() as u64))
                .push(word(9 * 32 + 32 - code.len() as u64))
                .push(word(6))
                .op(op)
        };
        let parent = deploy(Asm::default(), &reverting)
            .save(0)
            .op(RETURNDATASIZE)
            .save(1);
        let parent = deploy(parent, &deploying)
            .save(2)
            .op(RETURNDATASIZE)
            .save(3)
            .op(SELFBALANCE)
            .save(4);
        // STATICCALL(gas, memory word 2, 0, 0, 0, 0)
        let parent = (0..4)
            .fold(parent, |asm, _| asm.push(U256::ZERO))
            .push(word(64))
            .op(0x51)
            .push(word(CHILD_GAS))
            .op(STATICCALL)
            .save(5)
            .save_returned_word(6)
            .finish(RETURN, 7);

        // The failed CREATE consumes the parent's starting nonce.
        let created = if op == CREATE {
            PARENT.create(nonce + 1)
        } else {
            PARENT.create2(B256::from(word(SALT)), keccak256(&deploying))
        };
        let mut db = database(&[(PARENT, 100, &parent)]);
        db.cache.accounts.get_mut(&PARENT).unwrap().info.nonce = nonce;
        let outcome = run(label, db, 0);
        assert_eq!(
            outcome.words,
            [
                U256::ZERO,
                word(runtime.len() as u64),
                address_word(created),
                U256::ZERO,
                word(94),
                word(1),
                address_word(created),
            ],
            "{label}"
        );
        assert_eq!(
            outcome.storage,
            Storage::from([((created, U256::ZERO), word(6))]),
            "{label}"
        );
    }
}

/// Every block field reaches its own opcode, in nested frames as well. Distinct
/// values make a swapped or truncated FFI argument visible.
#[test]
fn block_environment_opcodes_match_the_revm_context_in_a_nested_frame() {
    let coinbase = address!("c01bba5ec01bba5ec01bba5ec01bba5ec01bba5e");
    let prevrandao = B256::repeat_byte(0xa7);
    let ctx = || {
        let child = [
            COINBASE,
            TIMESTAMP,
            NUMBER,
            PREVRANDAO,
            GASLIMIT,
            CHAINID,
            BASEFEE,
            BLOBBASEFEE,
        ]
        .into_iter()
        .zip(0u64..)
        .fold(Asm::default(), |asm, (op, index)| asm.op(op).save(index))
        .finish(RETURN, 8);
        let parent = Asm::default()
            .call(STATICCALL, CHILD, 0, 0)
            .op(0x50)
            .push(word(8 * 32))
            .push(U256::ZERO)
            .push(U256::ZERO)
            .op(RETURNDATACOPY)
            .finish(RETURN, 8);
        Context::mainnet()
            .modify_cfg_chained(|cfg| {
                cfg.spec = SpecId::CANCUN;
                cfg.chain_id = 0x1234_5678_9abc;
            })
            .modify_block_chained(|block| {
                block.beneficiary = coinbase;
                block.timestamp = word(0x1_0000_0002);
                block.number = word(0x2_0000_0003);
                block.prevrandao = Some(prevrandao);
                block.difficulty = word(0xd1ff);
                block.gas_limit = 0x3_0000_0004;
                block.basefee = 0x4_0000_0005;
                // Three update fractions above zero: floor(e^3) = 20.
                block.set_blob_excess_gas_and_price(3 * 3_338_477, 3_338_477);
            })
            .with_db(database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]))
    };
    let tx = |gas_price: u128| {
        TxEnv::builder()
            .caller(SENDER)
            .kind(TxKind::Call(PARENT))
            .chain_id(Some(0x1234_5678_9abc))
            .gas_limit(200_000)
            .gas_price(gas_price)
            .build()
            .unwrap()
    };
    let actual = GuillotineMiniEvm::try_new(ctx())
        .unwrap()
        .transact(tx(0x4_0000_0005))
        .unwrap();
    let words = [
        address_word(coinbase),
        word(0x1_0000_0002),
        word(0x2_0000_0003),
        U256::from_be_bytes(prevrandao.0),
        word(0x3_0000_0004),
        word(0x1234_5678_9abc),
        word(0x4_0000_0005),
        word(20),
    ];
    let expected: Bytes = words
        .iter()
        .flat_map(|word| word.to_be_bytes::<32>())
        .collect::<Vec<_>>()
        .into();
    assert!(actual.result.is_success(), "{:?}", actual.result);
    assert_eq!(actual.result.output(), Some(&expected));

    // REVM agrees once its fee validation is satisfied.
    let mut funded = ctx();
    funded
        .journaled_state
        .database
        .insert_account_info(SENDER, AccountInfo::from_balance(U256::MAX >> 1));
    let reference = funded.build_mainnet().transact(tx(0x4_0000_0005)).unwrap();
    assert_eq!(reference.result.output(), Some(&expected));
}

/// Save ORIGIN and CALLER in memory words 0 and 1.
fn save_origin_and_caller(asm: Asm) -> Asm {
    asm.op(ORIGIN).save(0).op(CALLER).save(1)
}

/// Return this frame's ORIGIN, CALLER and call success flag, followed by the
/// `words` returned by `to`. ORIGIN is read after the nested frame returns.
fn origin_relay(op: u8, to: Address, words: u64) -> Asm {
    save_origin_and_caller(Asm::default().call(op, to, 0, 0).save(2))
        .push(word(words * 32))
        .push(U256::ZERO)
        .push(word(3 * 32))
        .op(RETURNDATACOPY)
        .finish(RETURN, 3 + words)
}

/// ORIGIN is the transaction sender in both frames for every call kind.
#[test]
fn origin_is_the_transaction_sender_through_every_call_kind() {
    let leaf = save_origin_and_caller(Asm::default()).finish(RETURN, 2);
    let origin = address_word(SENDER);

    for (label, op, caller) in [
        ("CALL", CALL, PARENT),
        ("STATICCALL", STATICCALL, PARENT),
        ("CALLCODE", CALLCODE, PARENT),
        ("DELEGATECALL", DELEGATECALL, SENDER),
    ] {
        let parent = origin_relay(op, CHILD, 2);
        let db = database(&[(PARENT, 0, &parent), (CHILD, 0, &leaf)]);
        let outcome = run(label, db, 0);
        let expected = [origin, origin, word(1), origin, address_word(caller)];
        assert_eq!(outcome.words, expected, "{label}");
    }
}

/// Two hops down, the immediate CALLER is a contract for every call kind,
/// including DELEGATECALL, so ORIGIN cannot be confused with CALLER.
#[test]
fn origin_differs_from_the_immediate_caller_after_two_hops() {
    let leaf = save_origin_and_caller(Asm::default()).finish(RETURN, 2);
    let parent = origin_relay(CALL, CHILD, 5);
    let origin = address_word(SENDER);

    for (kind, op, caller) in [
        ("CALL", CALL, CHILD),
        ("STATICCALL", STATICCALL, CHILD),
        ("CALLCODE", CALLCODE, CHILD),
        ("DELEGATECALL", DELEGATECALL, PARENT),
    ] {
        let label = format!("CALL then {kind}");
        let child = origin_relay(op, GRANDCHILD, 2);
        let db = database(&[
            (PARENT, 0, &parent),
            (CHILD, 0, &child),
            (GRANDCHILD, 0, &leaf),
        ]);
        let outcome = run(&label, db, 0);
        let expected = [
            origin,
            origin,
            word(1),
            origin,
            address_word(PARENT),
            word(1),
            origin,
            address_word(caller),
        ];
        assert_eq!(outcome.words, expected, "{label}");
    }
}

const EXTCODESIZE: u8 = 0x3b;
const EXTCODECOPY: u8 = 0x3c;

#[test]
fn first_touch_reads_balance_without_calling_the_account() {
    let mut parent = Asm::default();
    for (i, who) in [CHILD, GRANDCHILD, CHILD].into_iter().enumerate() {
        parent = parent.push(address_word(who)).op(BALANCE).save(i as u64);
    }
    let parent = parent.finish(RETURN, 3);
    let db = database(&[(PARENT, 0, &parent), (CHILD, 73, &Asm::default())]);
    assert_eq!(
        run("cold balance", db, 0).words,
        [word(73), word(0), word(73)]
    );
}

#[test]
fn first_touch_code_size_distinguishes_contracts_and_empty_accounts() {
    let mut parent = Asm::default();
    for (i, who) in [CHILD, GRANDCHILD, SENDER, PARENT].into_iter().enumerate() {
        parent = parent
            .push(address_word(who))
            .op(EXTCODESIZE)
            .save(i as u64);
    }
    let parent = parent.finish(RETURN, 4);
    let child = Asm(vec![0x60, 0x42, STOP]);
    let db = database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]);
    assert_eq!(
        run("raw lengths", db, 0).words,
        [word(3), word(0), word(0), word(parent.0.len() as u64)]
    );
}

#[test]
fn first_touch_code_copy_reads_a_slice_and_zero_fills_the_rest() {
    let child = Asm(vec![0x60, 0x42, 0x60, 0x05, STOP]);
    for (address, offset, prefix) in [
        (CHILD, 0, 0x6042600500_u64),
        (CHILD, 1, 0x4260050000),
        (CHILD, 5, 0),
        (GRANDCHILD, 0, 0),
    ] {
        // Fill the destination first so omitted zero padding is observable.
        let parent = Asm::default()
            .push(U256::MAX)
            .save(0)
            .push(word(32))
            .push(word(offset))
            .push(word(0))
            .push(address_word(address))
            .op(EXTCODECOPY)
            .finish(RETURN, 1);
        let db = database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]);
        assert_eq!(
            run("cold code copy", db, 0).words,
            [word(prefix) << 216usize]
        );
    }
}

#[test]
fn first_touch_in_nested_call_preserves_balance_changes_and_reads_raw_code() {
    // STOP first, so it is callable. The truncated PUSH2 exposes any adapter
    // that returns REVM's padded bytecode instead of the original five bytes.
    let target = Asm(vec![STOP, 0xfe, 0xab, 0x61, 0x02]);
    let balance_of = |who, index| {
        Asm::default()
            .push(address_word(who))
            .op(BALANCE)
            .save(index)
    };
    let probes = [
        balance_of(GRANDCHILD, 0),
        Asm::default()
            .push(address_word(GRANDCHILD))
            .op(EXTCODESIZE)
            .save(1),
        // Copy 32 bytes from code offset 1 into word 2: 4 code bytes, 28 zeros.
        Asm::default()
            .push(word(32))
            .push(word(1))
            .push(word(64))
            .push(address_word(GRANDCHILD))
            .op(EXTCODECOPY),
    ];

    // Output area is 7 words but the child returns 6: word 6 must survive.
    let parent = Asm::default()
        .push(U256::MAX)
        .save(6)
        .push(word(7 * 32))
        .push(U256::ZERO)
        .push(U256::ZERO)
        .push(U256::ZERO)
        .push(word(3))
        .push(address_word(CHILD))
        .push(word(CHILD_GAS))
        .op(CALL)
        .save(7)
        .finish(RETURN, 8);

    for (first, name) in ["BALANCE", "EXTCODESIZE", "EXTCODECOPY"].iter().enumerate() {
        // Dirty word 2 so missing EXTCODECOPY zero-fill is visible.
        let mut child = Asm::default().push(U256::MAX).save(2);
        for i in 0..probes.len() {
            child
                .0
                .extend_from_slice(&probes[(first + i) % probes.len()].0);
        }
        child.0.extend_from_slice(&balance_of(PARENT, 3).0);
        child = child.call(CALL, GRANDCHILD, 5, 0).save(4);
        child.0.extend_from_slice(&balance_of(GRANDCHILD, 5).0);
        let child = child.finish(RETURN, 6);

        let db = database(&[
            (PARENT, 100, &parent),
            (CHILD, 50, &child),
            (GRANDCHILD, 1234, &target),
        ]);
        let outcome = run(&format!("cold {name} first"), db, 0);

        assert_eq!(
            outcome.words,
            vec![
                word(1234),              // cold balance
                word(5),                 // original code length
                word(0xfeab6102) << 224, // raw code bytes, zero-padded
                word(97),                // PARENT: 100 - 3
                word(1),                 // GRANDCHILD call succeeded
                word(1239),              // modified balance: 1234 + 5
                U256::MAX,               // untouched output tail
                word(1),                 // CHILD call succeeded
            ],
            "cold {name} first"
        );
    }
}

#[test]
fn first_touch_code_copy_with_large_source_offset_returns_zeros() {
    let child = Asm(vec![0x60, 0x42, STOP]);
    for offset in [word(1) << 32usize, U256::MAX] {
        let parent = Asm::default()
            .push(U256::MAX)
            .save(0)
            .push(word(32))
            .push(offset)
            .push(word(0))
            .push(address_word(CHILD))
            .op(EXTCODECOPY)
            .finish(RETURN, 1);
        let db = database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]);
        assert_eq!(run("large source offset", db, 0).words, [word(0)]);
    }
}

#[test]
fn prague_inspection_returns_the_designator_instead_of_the_delegate_code() {
    // PARENT is already loaded. Its executable code differs from CHILD's
    // stored designator in both length and content.
    let mut marker = vec![0xef, 0x01, 0x00];
    marker.extend_from_slice(PARENT.as_slice());
    let child = Asm(marker);
    let parent = Asm::default()
        .push(address_word(CHILD))
        .op(EXTCODESIZE)
        .save(0)
        .push(word(32))
        .push(word(0))
        .push(word(32))
        .push(address_word(CHILD))
        .op(EXTCODECOPY)
        .finish(RETURN, 2);
    assert_ne!(parent.0.len(), child.0.len());
    let db = database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]);
    let output = run_at(SpecId::PRAGUE, "stored designator", db, 0);
    let mut expected = [0u8; 32];
    expected[..23].copy_from_slice(&child.0);
    assert_eq!(output.words, [word(23), U256::from_be_bytes(expected)]);
}

#[test]
fn top_level_value_is_visible_to_selfbalance_and_sender_balance() {
    let parent = Asm::default()
        .op(CALLVALUE)
        .save(0)
        .op(SELFBALANCE)
        .save(1)
        .push(address_word(PARENT))
        .op(BALANCE)
        .save(2)
        .push(address_word(SENDER))
        .op(BALANCE)
        .save(3)
        .op(SELFBALANCE)
        .push(U256::ZERO)
        .op(SSTORE)
        .finish(RETURN, 4);

    let outcome = run("top-level value", database(&[(PARENT, 100, &parent)]), 7);

    assert_eq!(
        outcome.words,
        vec![word(7), word(107), word(107), word(999_993)]
    );
    assert_eq!(
        outcome.storage,
        Storage::from([((PARENT, U256::ZERO), word(107))])
    );
}

#[test]
fn parent_can_forward_only_freshly_received_value() {
    let child = Asm::default()
        .op(SELFBALANCE)
        .save(0)
        .push(address_word(PARENT))
        .op(BALANCE)
        .save(1)
        .push(address_word(SENDER))
        .op(BALANCE)
        .save(2)
        .op(SELFBALANCE)
        .push(U256::ZERO)
        .op(SSTORE)
        .finish(RETURN, 3);
    // PARENT starts empty, so the call succeeds only if value arrived first.
    let parent = Asm::default()
        .call(CALL, CHILD, 7, 0)
        .save(0)
        .push(word(96))
        .push(U256::ZERO)
        .push(word(32))
        .op(RETURNDATACOPY)
        .op(SELFBALANCE)
        .save(4)
        .push(address_word(CHILD))
        .op(BALANCE)
        .save(5)
        .finish(RETURN, 6);

    let outcome = run(
        "forward fresh value",
        database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]),
        7,
    );

    assert_eq!(
        outcome.words,
        vec![
            word(1),       // call succeeded
            word(7),       // CHILD SELFBALANCE
            word(0),       // PARENT, seen by CHILD
            word(999_993), // SENDER, seen by CHILD
            word(0),       // PARENT SELFBALANCE after the call
            word(7),       // CHILD, seen by PARENT
        ]
    );
    assert_eq!(
        outcome.storage,
        Storage::from([((CHILD, U256::ZERO), word(7))])
    );
}

#[test]
fn failed_inner_call_keeps_top_level_value() {
    // REVERT returns SELFBALANCE bytes, exposing the balance CHILD saw.
    let reverting = Asm::default()
        .store(SSTORE, 0, 1)
        .op(SELFBALANCE)
        .push(U256::ZERO)
        .op(REVERT);
    let halting = Asm::default().store(SSTORE, 0, 1).op(INVALID);

    for (label, child, forwarded, returned_len) in [
        ("inner revert", &reverting, 5, 5),
        ("inner halt", &halting, 5, 0),
        ("insufficient balance", &reverting, 8, 0),
    ] {
        let parent = Asm::default()
            .call(CALL, CHILD, forwarded, 0)
            .save(0)
            .op(RETURNDATASIZE)
            .save(1)
            .op(SELFBALANCE)
            .save(2)
            .push(address_word(CHILD))
            .op(BALANCE)
            .save(3)
            .push(address_word(SENDER))
            .op(BALANCE)
            .save(4)
            .op(SELFBALANCE)
            .push(U256::ZERO)
            .op(SSTORE)
            .finish(RETURN, 5);

        let outcome = run(
            label,
            database(&[(PARENT, 0, &parent), (CHILD, 0, child)]),
            7,
        );

        assert_eq!(
            outcome.words,
            vec![word(0), word(returned_len), word(7), word(0), word(999_993),],
            "{label}"
        );
        // CHILD's write is rolled back; PARENT's later write remains.
        assert_eq!(
            outcome.storage,
            Storage::from([((PARENT, U256::ZERO), word(7))]),
            "{label}"
        );
    }
}

#[test]
fn value_only_transfer_creates_a_balance_delta_for_an_empty_recipient() {
    run("empty destination", database(&[]), 7);
}

#[test]
fn value_changes_merge_with_storage_and_preserve_existing_account_metadata() {
    let parent = Asm::default().store(SSTORE, 1, 7).op(STOP);
    let db = database(&[(PARENT, 100, &parent)]);
    let code_hash = db.cache.accounts[&PARENT].info.code_hash;
    let ctx = Context::mainnet().with_db(db);
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
    for value in [7, 0, 9] {
        let tx = TxEnv::builder()
            .caller(SENDER)
            .kind(TxKind::Call(PARENT))
            .value(word(value))
            .gas_limit(200_000)
            .build()
            .unwrap();
        let outcome = evm.transact(tx).unwrap();
        assert!(outcome.result.is_success());
        let account = &outcome.state[&PARENT];
        assert_eq!(account.info.balance, word(100 + value));
        assert_eq!(account.info.nonce, 1);
        assert_eq!(account.info.code_hash, code_hash);
        assert_eq!(account.storage[&word(1)].present_value, word(7));
        assert_eq!(outcome.state.contains_key(&SENDER), value != 0);
        if value != 0 {
            assert_eq!(outcome.state[&SENDER].info.balance, word(1_000_000 - value));
        }
    }
}

#[test]
fn value_failure_does_not_publish_accounts_or_writes() {
    let start = Asm::default().call(CALL, CHILD, 7, 0).store(SSTORE, 1, 7);
    for (exit, value) in [(REVERT, 7), (INVALID, 7), (STOP, 1_000_001)] {
        let parent = if exit == REVERT {
            start.clone().finish(REVERT, 0)
        } else {
            start.clone().op(exit)
        };
        let db = database(&[(PARENT, 0, &parent), (CHILD, 1, &Asm::default().op(STOP))]);
        let ctx = Context::mainnet().with_db(db);
        let tx = TxEnv::builder()
            .caller(SENDER)
            .kind(TxKind::Call(PARENT))
            .gas_limit(200_000)
            .value(word(value))
            .build()
            .unwrap();
        let outcome = GuillotineMiniEvm::try_new(ctx)
            .unwrap()
            .transact(tx)
            .unwrap();
        assert!(!outcome.result.is_success());
        assert!(outcome.state.is_empty());
    }
}

#[test]
fn self_transfer_and_recipient_overflow_do_not_wrap_balances() {
    for target in [SENDER, PARENT] {
        let mut db = database(&[]);
        for address in [SENDER, PARENT] {
            db.insert_account_info(address, AccountInfo::from_balance(U256::MAX));
        }
        let ctx = Context::mainnet().with_db(db);
        let tx = TxEnv::builder()
            .caller(SENDER)
            .kind(TxKind::Call(target))
            .gas_limit(200_000)
            .value(word(1))
            .build()
            .unwrap();
        let outcome = GuillotineMiniEvm::try_new(ctx)
            .unwrap()
            .transact(tx)
            .unwrap();
        assert_eq!(outcome.result.is_success(), target == SENDER);
        assert!(outcome.state.is_empty());
    }
}

const BLOCKHASH: u8 = 0x40;

/// Arbitrary full-width bytes, distinct per block. Not a real hash.
fn stored_hash(block: u64) -> U256 {
    U256::from_limbs([
        !block,
        block ^ 0x0123_4567_89ab_cdef,
        !block.rotate_left(20),
        !block,
    ])
}

/// Run BLOCKHASH over `cases` (input, in range) in a nested frame at block `current`.
fn check_nested_blockhash(current: u64, cases: &[(U256, bool)]) {
    let len = cases.len() as u64;
    let child = cases
        .iter()
        .zip(0u64..)
        .fold(Asm::default(), |asm, ((input, _), index)| {
            asm.push(*input).op(BLOCKHASH).save(index)
        })
        .finish(RETURN, len);
    let expected = cases
        .iter()
        .map(|(input, valid)| {
            if *valid {
                stored_hash(input.as_limbs()[0])
            } else {
                U256::ZERO
            }
        })
        .collect::<Vec<_>>();

    for op in [CALL, DELEGATECALL, STATICCALL] {
        let parent = Asm::default()
            .call(op, CHILD, 0, 0)
            .op(0x50)
            .push(word(len * 32))
            .push(U256::ZERO)
            .push(U256::ZERO)
            .op(RETURNDATACOPY)
            .finish(RETURN, len);
        let mut db = database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]);
        // Store a value for rejected inputs too, at their low 64 bits, so a
        // missing guard or a truncated input returns nonzero.
        for (input, _) in cases {
            let block = input.as_limbs()[0];
            db.cache
                .block_hashes
                .insert(word(block), B256::new(stored_hash(block).to_be_bytes()));
        }
        let label = format!("nested blockhash {op:#x} at {current}");
        let out = run_at_height(SpecId::CANCUN, &label, db, 0, current);
        assert_eq!(out.words, expected, "{label}");
    }
}

#[test]
fn nested_blockhash_reads_stored_values_only_within_the_previous_256_blocks() {
    let current = 0x2_0000_0003u64; // Wider than 32 bits.
    check_nested_blockhash(
        current,
        &[
            (word(current - 1), true),
            (word(current - 128), true),
            (word(current - 256), true),
            (word(current - 257), false),
            (word(current), false),
            (word(current + 1), false),
            (U256::ZERO, false),
            (U256::from_limbs([current - 1, 1, 0, 0]), false),
            (U256::from_limbs([current - 1, 0, 0, 1]), false),
            (U256::MAX, false),
        ],
    );
}

#[test]
fn nested_blockhash_handles_the_first_257_blocks() {
    check_nested_blockhash(u64::MAX, &[(word(u64::MAX - 1), true), (U256::MAX, false)]);
    check_nested_blockhash(0, &[(word(0), false), (word(1), false)]);
    check_nested_blockhash(1, &[(word(0), true), (word(1), false)]);
    check_nested_blockhash(
        256,
        &[(word(0), true), (word(255), true), (word(256), false)],
    );
    check_nested_blockhash(257, &[(word(0), false), (word(1), true), (word(256), true)]);
}

#[test]
fn pre_berlin_call_access_costs() {
    const SUB: u8 = 0x03;
    const POST_CALL_GAS: u64 = 2;
    const GAS: u8 = 0x5a;
    const PUSH1: u8 = 0x60;
    const SWAP1: u8 = 0x90;

    // `Asm::push(0)` emits PUSH0, so spell zero as PUSH1 0x00.
    let zero = |asm: Asm| asm.op(PUSH1).op(0);
    let child = Asm::default().op(STOP);

    // (opcode, name, operand count, first fork that has the opcode)
    let ops = [
        (CALL, "CALL", 7, SpecId::FRONTIER),
        (CALLCODE, "CALLCODE", 7, SpecId::FRONTIER),
        (DELEGATECALL, "DELEGATECALL", 6, SpecId::HOMESTEAD),
        (STATICCALL, "STATICCALL", 6, SpecId::BYZANTIUM),
    ];
    // EIP-150 (Tangerine Whistle) raised the base cost from 40 to 700.
    let forks = [
        (SpecId::FRONTIER, 40),
        (SpecId::FRONTIER_THAWING, 40),
        (SpecId::HOMESTEAD, 40),
        (SpecId::DAO_FORK, 40),
        (SpecId::TANGERINE, 700),
        (SpecId::SPURIOUS_DRAGON, 700),
        (SpecId::BYZANTIUM, 700),
        (SpecId::PETERSBURG, 700),
        (SpecId::ISTANBUL, 700),
    ];

    for (op, name, operands, introduced) in ops {
        // Zero-filled ranges and value, then address, gas, and the call.
        let asm = (0..operands - 2).fold(Asm::default().op(GAS), |asm, _| zero(asm));
        let asm = asm
            .push(address_word(CHILD))
            .push(word(CHILD_GAS))
            .op(op)
            .op(GAS)
            .op(SWAP1)
            .save(1) // success flag
            .op(SWAP1)
            .op(SUB); // gas before - gas after
        let parent = zero(zero(asm).op(MSTORE).push(word(64))).op(RETURN);

        for (spec, access) in forks {
            if spec < introduced {
                continue;
            }
            let label = format!("{name} at {spec:?}");
            let db = database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]);
            let outcome = run_at(spec, &label, db, 0);
            let expected = 3 * operands + access + POST_CALL_GAS;
            assert_eq!(outcome.words, [word(expected), word(1)], "{label}");
        }
    }
}

/// CALL and CALLCODE check value against the executing account's balance;
/// DELEGATECALL has no value operand and never checks it.
#[test]
fn callcode_value_is_bounded_by_executing_balance() {
    const ADD: u8 = 0x01;
    const SUB: u8 = 0x03;
    const GAS: u8 = 0x5a;
    const SWAP1: u8 = 0x90;
    const VALUE: u64 = 4;

    // SSTORE(1, CALLVALUE + 1), then return one zero word. The +1 keeps the
    // write observable, and its gas constant, when CALLVALUE is zero.
    let child = Asm::default()
        .push(word(1))
        .op(CALLVALUE)
        .op(ADD)
        .push(word(1))
        .op(SSTORE)
        .finish(RETURN, 1);

    // (name, PARENT balance before the transaction, transaction value)
    for (case, before, tx_value) in [
        ("short", 3, 0),
        ("exact", 4, 0),
        ("funded exact", 0, 4),
        ("funded short", 0, 3),
    ] {
        let available = before + tx_value;
        for (name, op) in [
            ("CALL", CALL),
            ("CALLCODE", CALLCODE),
            ("DELEGATECALL", DELEGATECALL),
        ] {
            let label = format!("{name} {case}");
            let parent = Asm::default()
                .op(GAS)
                .call(op, CHILD, VALUE, 0)
                .op(GAS)
                .op(SWAP1)
                .save(1) // success flag
                .op(SWAP1)
                .op(SUB)
                .save(0) // gas before - gas after
                .op(RETURNDATASIZE)
                .save(2)
                .op(SELFBALANCE)
                .save(3)
                .push(address_word(CHILD))
                .op(BALANCE)
                .save(4)
                .finish(RETURN, 5);
            let db = database(&[(PARENT, before, &parent), (CHILD, 0, &child)]);
            let outcome = run(&label, db, tx_value);

            let succeeds = op == DELEGATECALL || available >= VALUE;
            // Pushes + closing GAS + cold access + value cost - stipend + child.
            let gas = match (op, succeeds) {
                (DELEGATECALL, _) => 14 + 2 + 2_600 + 22_119,
                (_, true) => 17 + 2 + 2_600 + 9_000 - 2_300 + 22_119,
                (_, false) => 17 + 2 + 2_600 + 9_000 - 2_300,
            };
            let moved = if op == CALL && succeeds { VALUE } else { 0 };
            assert_eq!(
                outcome.words,
                [
                    word(gas),
                    word(u64::from(succeeds)),
                    word(if succeeds { 32 } else { 0 }),
                    word(available - moved),
                    word(moved),
                ],
                "{label}"
            );

            let mut storage = Storage::new();
            if succeeds {
                let owner = if op == CALL { CHILD } else { PARENT };
                let seen = if op == DELEGATECALL { tx_value } else { VALUE };
                storage.insert((owner, word(1)), word(seen + 1));
            }
            assert_eq!(outcome.storage, storage, "{label}");
        }
    }
}

/// The bytecode size ceiling begins at Spurious Dragon. Use PUSH1 for
/// zero on older forks and enough gas to pay for the full deposit.
#[test]
fn create_runtime_size_limit_activates_at_spurious_dragon() {
    const PUSH1: u8 = 0x60;
    for spec in [SpecId::TANGERINE, SpecId::SPURIOUS_DRAGON, SpecId::CANCUN] {
        for size in [24575, 24576, 24577] {
            // Constructor returns size bytes of zero-initialized memory.
            let init = Asm::default().push(word(size)).op(PUSH1).op(0).op(RETURN).0;
            let parent = Asm::default()
                .push(U256::from_be_slice(&init))
                .op(PUSH1)
                .op(0)
                .op(MSTORE)
                .push(word(init.len() as u64))
                .push(word(32 - init.len() as u64))
                .op(PUSH1)
                .op(0)
                .op(CREATE)
                .op(PUSH1)
                .op(0)
                .op(MSTORE)
                .push(word(32))
                .op(PUSH1)
                .op(0)
                .op(RETURN);
            let label = format!("CREATE {size} at {spec:?}");
            let db = database(&[(PARENT, 0, &parent)]);
            let outcome = run_with_limit(spec, &label, db, 0, 0, 8_000_000);
            let expected = if size <= 24576 || spec < SpecId::SPURIOUS_DRAGON {
                address_word(PARENT.create(1))
            } else {
                U256::ZERO
            };
            assert_eq!(outcome.words, [expected], "{label}");
        }
    }
}

/// Deploy a small constructor on a pre-PUSH0 fork. Return the address
/// and the size actually deposited at that address.
fn probe_creation(init: &[u8], opcode: u8, value: u8) -> Asm {
    const PUSH1: u8 = 0x60;
    const DUP1: u8 = 0x80;
    const EXTCODESIZE: u8 = 0x3b;
    assert!(init.len() < 32);
    let mut parent = Asm::default()
        .push(U256::from_be_slice(init))
        .op(PUSH1)
        .op(0)
        .op(MSTORE);
    if opcode == CREATE2 {
        parent = parent.push(word(9));
    }
    parent
        .push(word(init.len() as u64))
        .push(word(32 - init.len() as u64))
        .op(PUSH1)
        .op(value)
        .op(opcode)
        .op(DUP1)
        .op(PUSH1)
        .op(0)
        .op(MSTORE)
        .op(EXTCODESIZE)
        .save(1)
        .push(word(64))
        .op(PUSH1)
        .op(0)
        .op(RETURN)
}

#[test]
fn frontier_insufficient_code_deposit_keeps_the_empty_account() {
    // RETURN(0,1024) requires 204800 gas for deposit alone.
    let init = [0x61, 0x04, 0x00, 0x60, 0, RETURN];
    let parent = probe_creation(&init, CREATE, 1);
    for (spec, limit, created, size) in [
        (SpecId::FRONTIER, 150_000, true, 0),
        (SpecId::FRONTIER, 400_000, true, 1024),
        (SpecId::HOMESTEAD, 400_000, true, 1024),
        (SpecId::TANGERINE, 150_000, false, 0),
        (SpecId::TANGERINE, 400_000, true, 1024),
    ] {
        let label = format!("CREATE deposit {spec:?} limit {limit}");
        let outcome = run_with_limit(spec, &label, database(&[(PARENT, 5, &parent)]), 0, 0, limit);
        let expected = if created {
            address_word(PARENT.create(1))
        } else {
            U256::ZERO
        };
        assert_eq!(outcome.words, [expected, word(size)], "{label}");
    }
}

#[test]
fn london_reserved_code_prefix_reverts_constructor_side_effects() {
    const PUSH1: u8 = 0x60;
    for spec in [SpecId::BERLIN, SpecId::LONDON, SpecId::CANCUN] {
        for opcode in [CREATE, CREATE2] {
            for prefix in [0xee, 0xef, 0xf0] {
                // Write slot 1, emit a log, then return one byte of runtime code.
                let init = [
                    PUSH1, 7, PUSH1, 1, SSTORE, PUSH1, 0, PUSH1, 0, LOG0, PUSH1, prefix, PUSH1, 0,
                    MSTORE, PUSH1, 1, PUSH1, 31, RETURN,
                ];
                let parent = probe_creation(&init, opcode, 1);
                let label = format!("deposit {prefix:x} via {opcode:x} at {spec:?}");
                let result = run_at(spec, &label, database(&[(PARENT, 5, &parent)]), 0);
                let rejected = spec >= SpecId::LONDON && prefix == 0xef;
                assert_eq!(result.words[0].is_zero(), rejected, "{label}");
                assert_eq!(result.words[1], word(u64::from(!rejected)), "{label}");
                assert_eq!(result.storage.is_empty(), rejected, "{label}");
            }
        }
    }
}

#[test]
fn homestead_deposit_failure_undoes_constructor_storage() {
    // Before EIP-150 the child can consume all remaining gas. End on
    // CREATE so that even the failing parent path needs no further gas.
    let init = [0x60, 7, 0x60, 1, SSTORE, 0x61, 4, 0, 0x60, 0, RETURN];
    let parent = Asm::default()
        .push(U256::from_be_slice(&init))
        .op(0x60)
        .op(0)
        .op(MSTORE)
        .push(word(init.len() as u64))
        .push(word(32 - init.len() as u64))
        .push(word(1))
        .op(CREATE);
    for spec in [SpecId::FRONTIER, SpecId::HOMESTEAD] {
        let outcome = run_with_limit(
            spec,
            "deposit rollback",
            database(&[(PARENT, 5, &parent)]),
            0,
            0,
            100_000,
        );
        assert_eq!(outcome.storage.is_empty(), spec == SpecId::HOMESTEAD);
    }
}

proptest::proptest! {
    #[test]
    fn runtime_prefix_checks_only_the_first_deployed_byte(
        prefix in proptest::prop_oneof![proptest::strategy::Just(0xefu8), proptest::prelude::any::<u8>()],
        suffix in proptest::prelude::any::<u8>(), len in 0u8..=2,
        modern in proptest::prelude::any::<bool>(), salted in proptest::prelude::any::<bool>()
    ) {
        let spec = if modern { SpecId::LONDON } else { SpecId::BERLIN };
        let opcode = if salted { CREATE2 } else { CREATE };
        let init = [0x61, prefix, suffix, 0x60, 0, MSTORE, 0x60, len, 0x60, 30, RETURN];
        let parent = probe_creation(&init,opcode,0);
        let outcome = run_at(spec,"prefix",database(&[(PARENT,0,&parent)]),0);
        let rejected = modern && len != 0 && prefix == 0xef;
        proptest::prop_assert_eq!(outcome.words[0].is_zero(), rejected);
        proptest::prop_assert_eq!(outcome.words[1], word(if rejected { 0 } else { len.into() }));
    }
}

#[test]
fn first_child_of_a_new_constructor_uses_the_fork_initial_nonce() {
    // CREATE(0,0,0), store the returned address in slot 1, then request
    // 1024 bytes of runtime code. Frontier keeps this write even if unpaid.
    let init = [
        0x60, 0, 0x60, 0, 0x60, 0, CREATE, 0x60, 1, SSTORE, 0x61, 4, 0, 0x60, 0, RETURN,
    ];
    let parent = probe_creation(&init, CREATE, 1);
    let outer = PARENT.create(1);
    for (spec, limit, nonce, size) in [
        (SpecId::FRONTIER, 150_000, 0, 0),
        (SpecId::HOMESTEAD, 400_000, 0, 1024),
        (SpecId::TANGERINE, 400_000, 0, 1024),
        (SpecId::SPURIOUS_DRAGON, 400_000, 1, 1024),
        (SpecId::CANCUN, 400_000, 1, 1024),
    ] {
        let label = format!("constructor nonce at {spec:?}");
        let outcome = run_with_limit(spec, &label, database(&[(PARENT, 5, &parent)]), 0, 0, limit);
        assert_eq!(outcome.words, [address_word(outer), word(size)], "{label}");
        assert_eq!(
            outcome.storage[&(outer, word(1))],
            address_word(outer.create(nonce)),
            "{label}"
        );
    }
}

/// Before Spurious Dragon, CALL charges 25,000 gas when the destination is
/// absent, whatever the value. A present empty account is not charged, and the
/// first call makes an absent one present. From Spurious Dragon (EIP-161), the
/// charge requires nonzero value and an empty destination.
#[test]
fn call_new_account_gas_distinguishes_missing_from_present_empty() {
    const SUB: u8 = 0x03;
    const GAS: u8 = 0x5a;
    const SWAP1: u8 = 0x90;
    const NEW_ACCOUNT: u64 = 25_000;
    const CALLS: u64 = 3;

    let forks = [
        (SpecId::FRONTIER, 40),
        (SpecId::FRONTIER_THAWING, 40),
        (SpecId::HOMESTEAD, 40),
        (SpecId::DAO_FORK, 40),
        (SpecId::TANGERINE, 700),
        (SpecId::SPURIOUS_DRAGON, 700),
        (SpecId::BYZANTIUM, 700),
    ];

    for value in [0u8, 1] {
        // Asm::push(0) emits PUSH0, which these forks lack. Use PUSH1 for
        // zeros and start memory output at word 1.
        let mut asm = Asm::default();
        for call in 0..CALLS {
            asm = legacy_call(asm.op(GAS), CHILD, value, CHILD_GAS)
                .op(GAS)
                .op(SWAP1)
                .save(2 * call + 2) // success flag
                .op(SWAP1)
                .op(SUB)
                .save(2 * call + 1); // gas before - gas after
        }
        let parent = asm.push(word(CALLS * 64)).push(word(32)).op(RETURN);

        for (spec, access) in forks {
            for present in [false, true] {
                let label = format!("{spec:?}, value={value}, present={present}");
                let mut db = database(&[(PARENT, CALLS, &parent)]);
                if present {
                    db.insert_account_info(CHILD, AccountInfo::default());
                }

                let first_call_charged = if spec < SpecId::SPURIOUS_DRAGON {
                    !present
                } else {
                    value != 0
                };
                // Codeless callees return the 2,300 stipend unused.
                let transfer = if value == 0 { 0 } else { 9_000 - 2_300 };
                // Seven pushes, CALL, and the closing GAS.
                let base = 7 * 3 + access + transfer + 2;
                let expected: Vec<U256> = (0..CALLS)
                    .flat_map(|call| {
                        let surcharge = if call == 0 && first_call_charged {
                            NEW_ACCOUNT
                        } else {
                            0
                        };
                        [word(base + surcharge), word(1)]
                    })
                    .collect();

                let outcome = run_at(spec, &label, db, 0);
                assert_eq!(outcome.words, expected, "{label}");
            }
        }
    }
}

fn legacy_call(mut parent: Asm, to: Address, value: u8, gas: u64) -> Asm {
    // Historical forks require PUSH1 0 in place of PUSH0.
    for _ in 0..4 {
        parent = parent.op(0x60).op(0);
    }
    parent
        .op(0x60)
        .op(value)
        .push(address_word(to))
        .push(word(gas))
        .op(CALL)
}

#[test]
fn failed_calls_do_not_make_missing_accounts_present() {
    let child = legacy_call(Asm::default(), GRANDCHILD, 0, 50_000).op(INVALID);
    for spec in [SpecId::FRONTIER, SpecId::TANGERINE] {
        for direct in [false, true] {
            let first = if direct {
                // Insufficient balance.
                legacy_call(Asm::default(), GRANDCHILD, 1, CHILD_GAS)
            } else {
                // Inner zero-value CALL succeeds but its parent fails.
                legacy_call(Asm::default(), CHILD, 0, CHILD_GAS)
            };
            let parent = legacy_call(first.save(1), GRANDCHILD, 0, CHILD_GAS)
                .save(2)
                .push(word(64))
                .push(word(32))
                .op(RETURN);
            let label = format!("{spec:?} direct={direct}");
            let db = database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]);
            assert_eq!(run_at(spec, &label, db, 0).words, [word(0), word(1)]);
        }
    }
}

#[test]
fn identity_call_charges_for_an_absent_destination() {
    let identity = address!("0000000000000000000000000000000000000004");
    for spec in [
        SpecId::FRONTIER,
        SpecId::HOMESTEAD,
        SpecId::DAO_FORK,
        SpecId::TANGERINE,
        SpecId::SPURIOUS_DRAGON,
        SpecId::BYZANTIUM,
        SpecId::CONSTANTINOPLE,
        SpecId::PETERSBURG,
        SpecId::ISTANBUL,
        SpecId::MUIR_GLACIER,
        SpecId::BERLIN,
        SpecId::LONDON,
        SpecId::ARROW_GLACIER,
        SpecId::GRAY_GLACIER,
        SpecId::MERGE,
        SpecId::SHANGHAI,
        SpecId::CANCUN,
        SpecId::PRAGUE,
        SpecId::OSAKA,
    ] {
        for value in [0, 1] {
            let parent = legacy_call(Asm::default(), identity, value, CHILD_GAS).op(STOP);
            let db = database(&[(PARENT, 1, &parent)]);
            run_at(spec, &format!("identity {spec:?} value={value}"), db, 0);
        }
    }
}

#[test]
fn legacy_empty_account_survives_commit_only_after_a_successful_touch() {
    use revm::{Database, DatabaseCommit};
    for spec in [SpecId::FRONTIER, SpecId::TANGERINE, SpecId::SPURIOUS_DRAGON] {
        for success in [false, true] {
            let parent = legacy_call(Asm::default(), CHILD, u8::from(!success), CHILD_GAS).op(STOP);
            let mut db = database(&[(PARENT, 0, &parent)]);
            let ctx = Context::mainnet()
                .modify_cfg_chained(|cfg| cfg.spec = spec)
                .with_db(db.clone());
            let tx = TxEnv::builder()
                .caller(SENDER)
                .kind(TxKind::Call(PARENT))
                .gas_limit(1_000_000)
                .build()
                .unwrap();
            let mut adapter = GuillotineMiniEvm::try_new(ctx).unwrap();
            let result = adapter.transact(tx.clone()).unwrap();
            assert!(result.result.is_success());
            db.commit(result.state);
            let present = success && spec < SpecId::SPURIOUS_DRAGON;
            assert_eq!(db.basic(CHILD).unwrap().is_some(), present, "{spec:?}");
            let again = adapter.transact(tx).unwrap();
            assert_eq!(result.result.gas_used(), again.result.gas_used());
        }
    }
}

#[test]
fn call_recognizes_a_new_zero_endowment_contract_before_spurious_dragon() {
    // CREATE with empty initcode followed by a CALL to the resulting address.
    let create = Asm(vec![0x60, 0, 0x60, 0, 0x60, 0, CREATE]);
    let parent = legacy_call(create, PARENT.create(1), 0, CHILD_GAS).op(STOP);
    for spec in [SpecId::HOMESTEAD, SpecId::TANGERINE] {
        let db = database(&[(PARENT, 0, &parent)]);
        run_at(spec, "empty deployed destination", db, 0);
    }
}

#[test]
fn empty_transaction_destination_is_touched_only_before_spurious_dragon() {
    for spec in [
        SpecId::HOMESTEAD,
        SpecId::TANGERINE,
        SpecId::SPURIOUS_DRAGON,
    ] {
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .with_db(database(&[]));
        let tx = TxEnv::builder()
            .caller(SENDER)
            .kind(TxKind::Call(PARENT))
            .gas_limit(1_000_000)
            .build()
            .unwrap();
        let expected = ctx.clone().build_mainnet().transact(tx.clone()).unwrap();
        let actual = GuillotineMiniEvm::try_new(ctx)
            .unwrap()
            .transact(tx)
            .unwrap();
        assert!(actual.result.is_success() && expected.result.is_success());
        let expected_present = expected
            .state
            .get(&PARENT)
            .is_some_and(|a| !a.state_clear_aware_is_empty(spec));
        assert_eq!(expected_present, spec < SpecId::SPURIOUS_DRAGON);
        assert_eq!(
            actual.state.contains_key(&PARENT),
            expected_present,
            "{spec:?}"
        );
    }
}

#[test]
fn a_legacy_constructor_that_destroys_itself_leaves_no_empty_account() {
    // Store CALLER SELFDESTRUCT in the last two bytes of word zero.
    let parent = Asm(vec![
        0x61,
        CALLER,
        SELFDESTRUCT,
        0x60,
        0,
        MSTORE,
        0x60,
        2,
        0x60,
        30,
        0x60,
        0,
        CREATE,
        STOP,
    ]);
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::HOMESTEAD)
        .with_db(database(&[(PARENT, 0, &parent)]));
    let tx = TxEnv::builder()
        .caller(SENDER)
        .kind(TxKind::Call(PARENT))
        .gas_limit(1_000_000)
        .build()
        .unwrap();
    let expected = ctx.clone().build_mainnet().transact(tx.clone()).unwrap();
    let actual = GuillotineMiniEvm::try_new(ctx)
        .unwrap()
        .transact(tx)
        .unwrap();
    let created = PARENT.create(1);
    assert!(expected.state[&created].is_selfdestructed());
    assert!(actual.result.is_success());
    assert_eq!(actual.state[&PARENT].info.nonce, 2);
    assert!(!actual.state.contains_key(&created));
}

#[test]
fn selfdestruct_preserves_an_unseen_beneficiary_balance() {
    let parent = Asm::default().push(address_word(CHILD)).op(SELFDESTRUCT);
    let db = database(&[(PARENT, 7, &parent), (CHILD, 11, &Asm::default())]);
    run_at(SpecId::CANCUN, "first transfer", db, 0);
}

#[test]
fn selfdestruct_checks_code_before_charging_for_an_empty_balance() {
    let parent = Asm::default().push(address_word(CHILD)).op(SELFDESTRUCT);
    let receiver = Asm::default().op(STOP);
    let mut db = database(&[(PARENT, 7, &parent)]);
    db.insert_account_info(
        CHILD,
        AccountInfo::default().with_code(Bytecode::new_raw(receiver.0.into())),
    );
    run_at(SpecId::CANCUN, "code only", db, 0);
}

#[test]
fn selfdestruct_recognizes_a_nonce_only_beneficiary() {
    let parent = Asm::default().push(address_word(CHILD)).op(SELFDESTRUCT);
    let db = database(&[(PARENT, 7, &parent), (CHILD, 0, &Asm::default())]);
    run_at(SpecId::CANCUN, "nonce only", db, 0);
}

proptest::proptest! {
    #[test]
    fn selfdestruct_accumulates_payments_in_one_frame(
        initial in 0u64..=u32::MAX as u64,
        first in 0u64..=u32::MAX as u64,
        second in 0u64..=u32::MAX as u64,
    ) {
        let child = Asm::default().push(address_word(GRANDCHILD)).op(SELFDESTRUCT);
        let parent = Asm::default()
            .call(CALL, CHILD, first, 0).save(0)
            .call(CALL, CHILD, second, 0).save(1)
            .push(address_word(GRANDCHILD)).op(BALANCE).save(2)
            .finish(RETURN, 3);
        let db = database(&[(PARENT, first + second, &parent), (CHILD, 0, &child), (GRANDCHILD, initial, &Asm::default())]);
        let result = run("repeated beneficiary", db, 0);
        proptest::prop_assert_eq!(result.words, vec![word(1), word(1), word(initial + first + second)]);
    }
}

proptest::proptest! {
    #[test]
    fn child_deletion_survives_commit_only_on_eligible_forks(
        initial in 0u64..=u32::MAX as u64,
        value in 0u64..=u32::MAX as u64,
        cancun in proptest::bool::ANY,
        rollback in proptest::bool::ANY,
    ) {
        use revm::{Database, DatabaseCommit};
        let spec = if cancun { SpecId::CANCUN } else { SpecId::SHANGHAI };
        let child = Asm::default().push(address_word(GRANDCHILD)).op(SELFDESTRUCT);
        let parent = Asm::default().call(CALL, CHILD, value, 0);
        let parent = if rollback { parent.push(word(0)).push(word(0)).op(REVERT) } else { parent.op(STOP) };
        let mut db = database(&[(PARENT, value, &parent), (CHILD, initial, &child)]);
        db.insert_account_storage(CHILD, word(55),word(91)).unwrap();
        let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = spec).with_db(db.clone());
        let tx = TxEnv::builder().caller(SENDER).kind(TxKind::Call(PARENT)).gas_limit(1_000_000).build().unwrap();
        let expected = ctx.clone().build_mainnet().transact(tx.clone()).unwrap();
        let mut adapter = GuillotineMiniEvm::try_new(ctx).unwrap();
        let actual = adapter.transact(tx).unwrap();
        proptest::prop_assert_eq!(actual.result.is_success(), !rollback);
        db.commit(expected.state);
        let committed = &mut adapter.ctx.journaled_state.database;
        committed.commit(actual.state);
        let account = db.basic(CHILD).unwrap();
        proptest::prop_assert_eq!(account.is_none(), !cancun && !rollback);
        proptest::prop_assert_eq!(committed.basic(CHILD).unwrap(), account);
        proptest::prop_assert_eq!(committed.storage(CHILD, word(55)).unwrap(), db.storage(CHILD, word(55)).unwrap());
        let balance = |db: &mut InMemoryDB| db.basic(GRANDCHILD).unwrap().unwrap_or_default().balance;
        proptest::prop_assert_eq!(balance(committed), balance(&mut db));
    }
}

proptest::proptest! {
    #[test]
    fn outer_completion_ignores_the_child_and_unreachable_suffix(
        tail in proptest::collection::vec(proptest::num::u8::ANY, 0..32),
        outer in 0u8..3,
        inner in 0u8..4,
    ) {
        use revm::context::result::SuccessReason;
        let end = |code: Asm, kind| match kind {
            0 => code.op(STOP),
            1 => code.push(word(0)).push(word(0)).op(RETURN),
            2 => code.op(CALLER).op(SELFDESTRUCT),
            _ => code.push(word(0)).push(word(0)).op(REVERT),
        };
        let child = end(Asm::default(), inner);
        let mut parent = end(Asm::default().call(CALL, CHILD, 0, 0), outer);
        parent.0.extend_from_slice(&tail);
        let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .with_db(database(&[(PARENT, 0, &parent), (CHILD, 0, &child)]));
        let tx = TxEnv::builder().caller(SENDER).kind(TxKind::Call(PARENT)).gas_limit(1_000_000).build().unwrap();
        let reference = ctx.clone().build_mainnet().transact(tx.clone()).unwrap();
        let actual = GuillotineMiniEvm::try_new(ctx).unwrap().transact(tx).unwrap();
        let expected = [SuccessReason::Stop, SuccessReason::Return, SuccessReason::SelfDestruct][outer as usize];
        for result in [reference.result, actual.result] {
            let ExecutionResult::Success {reason, ..} = result else {panic!("expected successful parent")};
            proptest::prop_assert_eq!(reason, expected);
        }
    }
}
