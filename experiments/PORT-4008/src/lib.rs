//! PORT-4008 experiment: answer thousands of "what if" transactions against one
//! contract and one frozen state, with the same results REVM would give.
//!
//! [`Sweep`] compiles the contract once and runs cases 64 at a time in lockstep.
//! Anything it does not model (calls, value transfer, creation, ...) and any sweep
//! too small to share work runs on REVM, so every case gets a complete answer.
//! Cancun rules only.

pub mod asm;
// The unchecked register file and slot cache belong to one plan and one
// frozen database. Only Sweep constructs jobs and owns their worker lifetime.
mod exec;
pub mod plan;
pub mod word;
pub mod workloads;

pub use exec::Stats;
use exec::{Exit, Job, Machine};
use plan::{Fixed, Plan};
use revm::{
    context::{
        result::{EVMError, ExecutionResult, ResultAndState},
        BlockEnv, TxEnv,
    },
    context_interface::Block,
    database_interface::{DatabaseRef, WrapDatabaseRef},
    primitives::{hardfork::SpecId, Address, Bytes, Log, TxKind, KECCAK_EMPTY, U256},
    Context, ExecuteEvm, MainBuilder, MainContext,
};
use std::sync::{
    atomic::{AtomicUsize, Ordering::Relaxed},
    Mutex, OnceLock,
};

/// Sweeps below this size go straight to REVM: there is nothing to share.
pub const MIN_CASES: usize = 4;

/// One hypothetical transaction. Sender nonce is taken as 0, as in REVM's `TxEnv` default.
#[derive(Clone, Debug, Default)]
pub struct Case {
    pub caller: Address,
    pub data: Bytes,
    pub value: U256,
    pub gas_limit: u64,
    pub gas_price: u128,
}

impl Case {
    pub fn tx(&self, to: Address) -> TxEnv {
        TxEnv::builder()
            .caller(self.caller)
            .kind(TxKind::Call(to))
            .data(self.data.clone())
            .value(self.value)
            .gas_limit(self.gas_limit)
            .gas_price(self.gas_price)
            .build()
            .expect("valid legacy transaction")
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Success,
    Revert,
    /// Exceptional halt. The reason is not reported.
    Halt,
    /// Not executable at all, for example a gas limit below the intrinsic cost.
    Rejected,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Outcome {
    pub status: Status,
    /// Full transaction gas: intrinsic, execution, and capped refund.
    pub gas_used: u64,
    pub output: Bytes,
    pub logs: Vec<Log>,
    /// Changed slots of the target contract as `(slot, before, after)`, sorted.
    pub writes: Vec<(U256, U256, U256)>,
}

impl Outcome {
    pub fn rejected() -> Self {
        Outcome { status: Status::Rejected, gas_used: 0, output: Bytes::new(), logs: vec![], writes: vec![] }
    }
}

/// What one thread keeps between chunks.
struct Worker<'a, DB: DatabaseRef> {
    machine: Option<Machine>,
    fallback: Option<Reference<'a, DB>>,
    /// Last sender looked up, and whether it is a plain account.
    sender: Option<(Address, bool)>,
    done: Vec<(u32, Outcome)>,
    fallbacks: usize,
}

/// Outcomes in case order plus how they were obtained.
pub struct Report {
    pub outcomes: Vec<Outcome>,
    /// Cases answered by REVM instead of the lockstep engine.
    pub fallbacks: usize,
    pub stats: Stats,
}

pub struct Sweep<'a, DB> {
    db: &'a DB,
    block: BlockEnv,
    contract: Address,
    code: Bytes,
    fixed: Fixed,
    plan: OnceLock<Plan>,
    /// False when the target itself is outside the model (precompile, no code, delegated).
    native: bool,
}

fn selector(case: &Case) -> u32 {
    case.data.get(..4).map_or(0, |s| u32::from_be_bytes(s.try_into().unwrap()))
}

pub fn intrinsic_gas(data: &[u8]) -> u64 {
    data.iter().map(|&b| if b == 0 { 4 } else { 16 }).sum::<u64>() + 21_000
}

impl<'a, DB: DatabaseRef + Sync> Sweep<'a, DB>
where
    DB::Error: Send,
{
    pub fn new(db: &'a DB, block: BlockEnv, contract: Address) -> Result<Self, DB::Error> {
        let info = db.basic_ref(contract)?.unwrap_or_default();
        let code = match info.code {
            Some(code) => code.original_bytes(),
            None if info.code_hash != KECCAK_EMPTY => db.code_by_hash_ref(info.code_hash)?.original_bytes(),
            None => Bytes::new(),
        };
        let word = |a: Address| U256::from_be_slice(a.as_slice());
        let fixed = Fixed {
            address: word(contract),
            self_balance: info.balance,
            coinbase: word(block.beneficiary()),
            timestamp: block.timestamp(),
            number: block.number(),
            prevrandao: block.prevrandao().unwrap_or_default().into(),
            gas_limit: U256::from(block.gas_limit()),
            chain_id: U256::from(1),
            basefee: U256::from(block.basefee()),
            blob_basefee: U256::from(block.blob_gasprice().unwrap_or_default()),
        };
        let precompile = contract.as_slice()[..19] == [0; 19];
        let native = !precompile && !code.is_empty() && code[0] != 0xef;
        Ok(Sweep { db, block, contract, fixed, plan: OnceLock::new(), code, native })
    }

    /// Evaluate every case independently against the same state.
    pub fn run(&self, cases: &[Case], threads: usize) -> Result<Report, DB::Error> {
        // Cases with the same selector take similar paths, so put them side by side.
        let mut order: Vec<u32> = (0..cases.len() as u32).collect();
        let key = |i: &u32| selector(&cases[*i as usize]);
        if !order.is_sorted_by_key(key) {
            order.sort_by_key(key);
        }
        let chunks: Vec<&[u32]> = order.chunks(word::W).collect();
        let next = AtomicUsize::new(0);
        let merged = Mutex::new((vec![None; cases.len()], 0, Stats::default()));
        let work = || -> Result<(), DB::Error> {
            let mut w =
                Worker { machine: None, fallback: None, sender: None, done: vec![], fallbacks: 0 };
            while let Some(chunk) = chunks.get(next.fetch_add(1, Relaxed)) {
                self.chunk(chunk, cases, &mut w)?;
            }
            let mut m = merged.lock().unwrap();
            w.done.into_iter().for_each(|(i, o)| m.0[i as usize] = Some(o));
            m.1 += w.fallbacks;
            if let Some(machine) = w.machine {
                m.2.block_runs += machine.stats.block_runs;
                m.2.lane_block_runs += machine.stats.lane_block_runs;
            }
            Ok(())
        };
        let threads = threads.clamp(1, chunks.len().max(1));
        if threads == 1 {
            work()?;
        } else {
            std::thread::scope(|s| {
                let handles: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
                handles.into_iter().try_for_each(|h| h.join().unwrap())
            })?;
        }
        let (outcomes, fallbacks, stats) = merged.into_inner().unwrap();
        Ok(Report { outcomes: outcomes.into_iter().map(Option::unwrap).collect(), fallbacks, stats })
    }

    fn chunk(
        &self,
        chunk: &[u32],
        cases: &[Case],
        w: &mut Worker<'a, DB>,
    ) -> Result<(), DB::Error> {
        let (mut ids, mut batch, mut gas, mut slow) = (vec![], vec![], vec![], vec![]);
        // Cases are sorted by selector, so the first one speaks for the chunk.
        let kind = selector(&cases[chunk[0] as usize]);
        let avoid = w.machine.as_ref().is_some_and(|m| m.avoid == Some(kind));
        let lockstep = self.native && cases.len() >= MIN_CASES && !avoid;
        for &id in chunk {
            let case = &cases[id as usize];
            let budget = case.gas_limit.checked_sub(intrinsic_gas(&case.data));
            match budget.and_then(|g| i64::try_from(g).ok()) {
                // Fees and value change balances and need sender checks: leave those to REVM.
                Some(g) if lockstep && case.value.is_zero() && case.gas_price == 0
                    && self.block.basefee() == 0 && case.caller != self.contract
                    && case.gas_limit <= self.block.gas_limit() && self.plain_sender(case.caller, &mut w.sender)? =>
                {
                    ids.push(id);
                    batch.push(case);
                    gas.push(g);
                }
                _ => slow.push(id),
            }
        }
        if !batch.is_empty() {
            let plan = self.plan.get_or_init(|| Plan::compile(&self.code, &self.fixed));
            let m = w.machine.get_or_insert_with(|| Machine::new(plan));
            let job = Job { plan, code: &self.code, address: self.contract };
            m.run(&job, &batch, &gas, &mut |slot| self.db.storage_ref(self.contract, slot))?;
            let escaped = m.lanes[..batch.len()].iter().filter(|l| l.exit == Exit::Escape).count();
            m.avoid = (escaped * 2 > batch.len()).then_some(kind);
            for ((lane, &id), case) in m.lanes.iter_mut().zip(&ids).zip(&batch) {
                let left = lane.gas.max(0) as u64;
                let spent = case.gas_limit - left;
                let mut out = Outcome { status: Status::Success, gas_used: spent, ..Outcome::rejected() };
                match lane.exit {
                    Exit::Success => {
                        out.gas_used -= (lane.refund.max(0) as u64).min(spent / 5);
                        out.logs = std::mem::take(&mut lane.logs);
                        out.writes = lane.writes().collect();
                        out.writes.sort_unstable();
                    }
                    Exit::Revert => out.status = Status::Revert,
                    Exit::Halt => {
                        out.status = Status::Halt;
                        out.gas_used = case.gas_limit;
                    }
                    Exit::Escape => {
                        slow.push(id);
                        continue;
                    }
                    Exit::Running => unreachable!("every lane exits"),
                }
                out.output = std::mem::take(&mut lane.output).into();
                w.done.push((id, out));
            }
        }
        w.fallbacks += slow.len();
        for id in slow {
            let new = || Reference::new(self.db, self.block.clone(), self.contract);
            let evm = w.fallback.get_or_insert_with(new);
            w.done.push((id, evm.run(&cases[id as usize])?));
        }
        Ok(())
    }

    /// REVM rejects senders with code or a used nonce. An absent account is fine.
    fn plain_sender(
        &self,
        sender: Address,
        last: &mut Option<(Address, bool)>,
    ) -> Result<bool, DB::Error> {
        if let Some((_, plain)) = last.filter(|l| l.0 == sender) {
            return Ok(plain);
        }
        let info = self.db.basic_ref(sender)?;
        let plain = info.is_none_or(|i| i.nonce == 0 && i.code_hash == KECCAK_EMPTY);
        *last = Some((sender, plain));
        Ok(plain)
    }
}

type RefEvm<'a, DB> = revm::MainnetEvm<
    revm::handler::MainnetContext<WrapDatabaseRef<&'a DB>>,
>;

/// Plain REVM behind the same types: fallback engine, oracle and baseline.
pub struct Reference<'a, DB: DatabaseRef> {
    evm: RefEvm<'a, DB>,
    contract: Address,
}

impl<'a, DB: DatabaseRef> Reference<'a, DB> {
    pub fn new(db: &'a DB, block: BlockEnv, contract: Address) -> Self {
        let evm = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .with_block(block)
            .with_db(WrapDatabaseRef(db))
            .build_mainnet();
        Reference { evm, contract }
    }

    pub fn run(&mut self, case: &Case) -> Result<Outcome, DB::Error> {
        let result = self.raw(case)?;
        Ok(result.map_or_else(Outcome::rejected, |r| outcome(r.result, r.state.get(&self.contract))))
    }

    /// REVM's own result without conversion; `None` for a rejected transaction.
    pub fn raw(&mut self, case: &Case) -> Result<Option<ResultAndState>, DB::Error> {
        match self.evm.transact(case.tx(self.contract)) {
            Ok(r) => Ok(Some(r)),
            Err(EVMError::Database(e)) => Err(e),
            Err(_) => Ok(None),
        }
    }
}

/// Convert REVM result types. `Halt` keeps no reason.
pub fn outcome(result: ExecutionResult, account: Option<&revm::state::Account>) -> Outcome {
    let gas_used = result.gas_used();
    let status = match &result {
        ExecutionResult::Success { .. } => Status::Success,
        ExecutionResult::Revert { .. } => Status::Revert,
        ExecutionResult::Halt { .. } => Status::Halt,
    };
    let output = result.output().cloned().unwrap_or_default();
    let mut writes: Vec<_> = account
        .into_iter()
        .flat_map(|a| a.storage.iter())
        .filter(|(_, s)| s.is_changed())
        .map(|(k, s)| (*k, s.original_value, s.present_value))
        .collect();
    writes.sort_unstable();
    Outcome { status, gas_used, output, logs: result.into_logs(), writes }
}
