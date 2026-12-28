//! Lockstep executor: up to 64 transactions advance through one plan together.
//!
//! Lanes that sit at the same block and stack height form a group. A branch splits
//! a group. The group that has spent the least gas runs next, so stragglers catch up
//! and merge with the others at loop heads and join points; exits run last.

use crate::{
    plan::{Bin, Block, Copy_, End, Env, Op, Plan, Src},
    word::{self, lanes, map1, map2, Limbs, Slot, View, W},
    Case,
};
use revm::primitives::{keccak256, Address, Bytes, HashMap, Log, LogData, B256, U256};

const STACK_LIMIT: usize = 1024;
/// Entries in the direct-mapped caches: hashes of 64-byte preimages (the shape of every
/// Solidity mapping access) and pre-state slots. Bounded, so unrelated lanes cost nothing.
const CACHE: usize = 256;

fn cache_index(limbs: &[u64]) -> usize {
    let mix = |h: u64, &l: &u64| {
        let h = (h ^ l).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        h ^ h >> 32
    };
    limbs.iter().fold(0, mix) as usize % CACHE
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Exit {
    Running,
    Success,
    Revert,
    Halt,
    Escape,
}

#[derive(Clone, Copy)]
struct Cell {
    slot: U256,
    original: U256,
    present: U256,
}

/// Small insertion-ordered map: linear while short, hashed once it grows.
#[derive(Default)]
struct Cells {
    list: Vec<Cell>,
    index: HashMap<U256, u32>,
}

impl Cells {
    const LINEAR: usize = 12;
    fn clear(&mut self) {
        self.list.clear();
        self.index.clear();
    }
    #[inline]
    fn find(&self, slot: U256) -> Option<usize> {
        if self.index.is_empty() {
            self.list.iter().position(|c| c.slot == slot)
        } else {
            self.index.get(&slot).map(|&i| i as usize)
        }
    }
    fn insert(&mut self, slot: U256, value: U256) -> usize {
        let at = self.list.len();
        self.list.push(Cell { slot, original: value, present: value });
        if !self.index.is_empty() {
            self.index.insert(slot, at as u32);
        } else if self.list.len() > Self::LINEAR {
            self.index.extend(self.list.iter().enumerate().map(|(i, c)| (c.slot, i as u32)));
        }
        at
    }
}

pub struct Lane {
    pub gas: i64,
    start: i64,
    pub refund: i64,
    pub exit: Exit,
    pub output: Vec<u8>,
    pub logs: Vec<Log>,
    mem: Vec<u8>,
    storage: Cells,
    transient: Cells,
}

impl Lane {
    fn new() -> Self {
        Lane {
            gas: 0, start: 0, refund: 0, exit: Exit::Running, output: vec![], logs: vec![], mem: vec![],
            storage: Cells::default(), transient: Cells::default(),
        }
    }
    fn reset(&mut self, gas: i64) {
        self.gas = gas;
        self.start = gas;
        self.refund = 0;
        self.exit = Exit::Running;
        self.output = vec![];
        self.logs = vec![];
        self.mem.clear();
        self.storage.clear();
        self.transient.clear();
    }
    /// Changed slots as `(slot, original, present)`.
    pub fn writes(&self) -> impl Iterator<Item = (U256, U256, U256)> + '_ {
        let changed = self.storage.list.iter().filter(|c| c.original != c.present);
        changed.map(|c| (c.slot, c.original, c.present))
    }
    #[inline(always)]
    fn pay(&mut self, cost: u64) -> bool {
        // Costs are far below i64::MAX: offsets and lengths are limited to 32 bits.
        self.gas -= cost as i64;
        self.gas >= 0
    }
    /// Resolve a memory range, paying for and performing any expansion.
    #[inline(always)]
    fn range(&mut self, off: Limbs, len: Limbs) -> Option<(usize, usize)> {
        let len = word::small(len)?;
        if len == 0 {
            return Some((0, 0));
        }
        let off = word::small(off)?;
        let end = off.checked_add(len)?;
        if end > self.mem.len() {
            self.expand(end)?;
        }
        Some((off, len))
    }
    #[cold]
    #[inline(never)]
    fn expand(&mut self, end: usize) -> Option<()> {
        let cost = |w: u64| 3 * w + w * w / 512;
        let words = end.div_ceil(32);
        if !self.pay(cost(words as u64) - cost(self.mem.len() as u64 / 32)) {
            return None;
        }
        self.mem.resize(words.checked_mul(32)?, 0);
        Some(())
    }
}

/// Copy `src[off..off + len]` into `dst`, padding with zeros past the end.
fn copy_padded(dst: &mut [u8], src: &[u8], off: Limbs) {
    let off = word::small(off).unwrap_or(usize::MAX).min(src.len());
    let n = dst.len().min(src.len() - off);
    dst[..n].copy_from_slice(&src[off..off + n]);
    dst[n..].fill(0);
}

#[derive(Clone, Copy)]
struct Group {
    block: u32,
    height: u32,
    mask: u64,
}

/// Counters that show how much work was actually shared.
#[derive(Clone, Copy, Default, Debug)]
pub struct Stats {
    pub block_runs: u64,
    pub lane_block_runs: u64,
}

/// Reusable per-thread machine.
pub struct Machine {
    file: Vec<Slot>,
    pub lanes: Vec<Lane>,
    pending: Vec<Group>,
    base: Vec<Option<(U256, U256)>>,
    memo: Vec<([u8; 64], B256)>,
    stack_at: usize,
    /// Selector whose lanes mostly escaped; not worth starting again.
    pub avoid: Option<u32>,
    pub stats: Stats,
}

pub struct Job<'a> {
    pub plan: &'a Plan,
    pub code: &'a [u8],
    pub address: Address,
}

impl Machine {
    pub fn new(plan: &Plan) -> Self {
        Machine {
            // The stack part grows on demand: few contracts get near 1024 entries.
            file: vec![Slot::ZERO; plan.temps + 32],
            lanes: (0..W).map(|_| Lane::new()).collect(),
            pending: vec![],
            base: vec![None; CACHE],
            memo: vec![],
            stack_at: plan.temps,
            avoid: None,
            stats: Stats::default(),
        }
    }

    /// Run up to 64 cases. `gas` is the budget after intrinsic gas. Results are in `lanes`.
    pub fn run<E>(
        &mut self,
        job: &Job,
        cases: &[&Case],
        gas: &[i64],
        load: &mut dyn FnMut(U256) -> Result<U256, E>,
    ) -> Result<(), E> {
        assert!(!cases.is_empty() && cases.len() <= W);
        assert_eq!(gas.len(), cases.len());
        for (lane, &g) in self.lanes.iter_mut().zip(gas) {
            lane.reset(g);
        }
        self.pending.clear();
        self.pending.push(Group { block: 0, height: 0, mask: u64::MAX >> (W - cases.len()) });
        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2")
            && std::is_x86_feature_detected!("bmi1")
            && std::is_x86_feature_detected!("bmi2")
            && std::is_x86_feature_detected!("lzcnt")
        {
            // SAFETY: the required CPU features were detected.
            return unsafe { self.run_avx2(job, cases, load) };
        }
        self.run_loop(job, cases, load)
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt")]
    fn run_avx2<E>(
        &mut self,
        job: &Job,
        cases: &[&Case],
        load: &mut dyn FnMut(U256) -> Result<U256, E>,
    ) -> Result<(), E> {
        self.run_loop(job, cases, load)
    }

    #[inline(always)]
    fn run_loop<E>(
        &mut self,
        job: &Job,
        cases: &[&Case],
        load: &mut dyn FnMut(U256) -> Result<U256, E>,
    ) -> Result<(), E> {
        while let Some(at) = (0..self.pending.len()).min_by_key(|&i| self.clock(job, i)) {
            let g = self.pending.swap_remove(at);
            self.block(job, &job.plan.blocks[g.block as usize], g, cases, load)?;
        }
        Ok(())
    }

    /// Scheduling key of a pending group: gas spent, or last for a block that exits.
    #[inline(always)]
    fn clock(&self, job: &Job, group: usize) -> i64 {
        let g = &self.pending[group];
        if job.plan.blocks[g.block as usize].exits() {
            return i64::MAX;
        }
        let lane = &self.lanes[g.mask.trailing_zeros() as usize];
        lane.start - lane.gas
    }

    fn join(&mut self, block: u32, height: u32, mask: u64) {
        if mask == 0 {
            return;
        }
        let same = |g: &&mut Group| g.block == block && g.height == height;
        match self.pending.iter_mut().find(same) {
            Some(g) => g.mask |= mask,
            None => self.pending.push(Group { block, height, mask }),
        }
    }

    fn stop(&mut self, mask: u64, exit: Exit) {
        lanes(mask).for_each(|i| self.lanes[i].exit = exit);
    }

    fn keccak(memo: &mut Vec<([u8; 64], B256)>, data: &[u8]) -> B256 {
        let Ok(key) = <&[u8; 64]>::try_from(data) else {
            return keccak256(data);
        };
        if memo.is_empty() {
            memo.resize(CACHE, ([0; 64], keccak256([0u8; 64])));
        }
        let limbs: [u64; 8] = std::array::from_fn(|i| u64::from_le_bytes(key.as_chunks::<8>().0[i]));
        let entry = &mut memo[cache_index(&limbs)];
        if entry.0 != *key {
            *entry = (*key, keccak256(key));
        }
        entry.1
    }

    /// Find or load a slot in lane `i`; returns its index and whether it was cold.
    #[inline(always)]
    fn touch<E>(
        &mut self,
        i: usize,
        slot: U256,
        load: &mut dyn FnMut(U256) -> Result<U256, E>,
    ) -> Result<(usize, bool), E> {
        if let Some(at) = self.lanes[i].storage.find(slot) {
            return Ok((at, false));
        }
        let cached = &mut self.base[cache_index(slot.as_limbs())];
        let value = match cached {
            Some((s, v)) if *s == slot => *v,
            _ => {
                let v = load(slot)?;
                *cached = Some((slot, v));
                v
            }
        };
        Ok((self.lanes[i].storage.insert(slot, value), true))
    }

    #[inline(always)]
    fn block<E>(
        &mut self,
        job: &Job,
        block: &Block,
        g: Group,
        cases: &[&Case],
        load: &mut dyn FnMut(U256) -> Result<U256, E>,
    ) -> Result<(), E> {
        let mut mask = g.mask;
        let height = g.height as usize;
        self.stats.block_runs += 1;
        self.stats.lane_block_runs += mask.count_ones() as u64;
        // Any stack fault inside the block halts the lane, and a halt discards every
        // effect and all gas, so checking at entry is indistinguishable.
        if height < block.need || height + block.grow > STACK_LIMIT {
            self.stop(mask, Exit::Halt);
            return Ok(());
        }
        let top = self.stack_at + height;
        if top + block.grow > self.file.len() {
            self.file.resize((top + block.grow).next_power_of_two(), Slot::ZERO);
        }
        let file = self.file.as_mut_ptr();
        let size = self.file.len();
        let locate = |s: Src| -> Result<usize, Limbs> {
            match s {
                Src::Const(k) => Err(k),
                Src::Temp(t) => Ok(t as usize),
                Src::Stack(r) => Ok((top as isize + r as isize) as usize),
            }
        };
        // SAFETY (for `view` and `slot`): `file` is not resized while a block runs and
        // every index is below `size`. `slot` is only given a temporary that differs
        // from all sources of the same op (see `plan::allocate`), or a stack slot in
        // `Op::Store`, whose source `Builder::finish` moved out of the written range.
        let view = |s: Src| match locate(s) {
            Ok(at) => {
                debug_assert!(at < size);
                View::Lanes(unsafe { &*file.add(at) })
            }
            Err(k) => View::Const(k),
        };
        let slot = |at: usize| {
            debug_assert!(at < size);
            unsafe { &mut *file.add(at) }
        };
        // Drop lane `$i` from the group with the given exit.
        macro_rules! fault {
            ($i:expr, $exit:expr) => {{
                self.lanes[$i].exit = $exit;
                mask &= !(1u64 << $i);
                continue;
            }};
        }
        macro_rules! some {
            ($i:expr, $e:expr) => {
                match $e {
                    Some(v) => v,
                    None => fault!($i, Exit::Halt),
                }
            };
        }
        macro_rules! pay {
            ($i:expr, $cost:expr) => {
                if !self.lanes[$i].pay($cost) {
                    fault!($i, Exit::Halt)
                }
            };
        }

        for op in &block.ops {
            if mask == 0 {
                return Ok(());
            }
            match *op {
                Op::Charge(cost) => {
                    for i in lanes(mask) {
                        pay!(i, cost);
                    }
                }
                Op::IsZero(d, a) => map1(slot(d as usize), view(a), mask, |a| word::eq(a, [0; 4])),
                Op::Not(d, a) => map1(slot(d as usize), view(a), mask, |a| [!a[0], !a[1], !a[2], !a[3]]),
                Op::Bin(op, d, a, b) => binary(op, slot(d as usize), view(a), view(b), mask),
                Op::ModOp(is_mul, d, a, b, m) => {
                    let (d, a, b, m) = (slot(d as usize), view(a), view(b), view(m));
                    for i in lanes(mask) {
                        let [a, b, m] = [a, b, m].map(|v| U256::from_limbs(v.get(i)));
                        let r = if is_mul { a.mul_mod(b, m) } else { a.add_mod(b, m) };
                        d.set(i, r.into_limbs());
                    }
                }
                Op::Exp(d, a, e) => {
                    let (d, a, e) = (slot(d as usize), view(a), view(e));
                    for i in lanes(mask) {
                        let (a, e) = (U256::from_limbs(a.get(i)), U256::from_limbs(e.get(i)));
                        pay!(i, 50 * e.byte_len() as u64);
                        d.set(i, a.wrapping_pow(e).into_limbs());
                    }
                }
                Op::Env(kind, d) => {
                    let d = slot(d as usize);
                    for i in lanes(mask) {
                        let (case, lane) = (cases[i], &self.lanes[i]);
                        d.set(i, match kind {
                            Env::Caller => U256::from_be_slice(case.caller.as_slice()).into_limbs(),
                            Env::CalldataSize => [case.data.len() as u64, 0, 0, 0],
                            Env::GasPrice => [case.gas_price as u64, (case.gas_price >> 64) as u64, 0, 0],
                            Env::Msize => [lane.mem.len() as u64, 0, 0, 0],
                            Env::Gas => [lane.gas as u64, 0, 0, 0],
                        });
                    }
                }
                Op::CalldataLoad(d, a) => {
                    let (d, a) = (slot(d as usize), view(a));
                    for i in lanes(mask) {
                        let mut word = [0u8; 32];
                        copy_padded(&mut word, &cases[i].data, a.get(i));
                        d.set(i, U256::from_be_bytes(word).into_limbs());
                    }
                }
                Op::Mload(d, a) => {
                    let (d, a) = (slot(d as usize), view(a));
                    for i in lanes(mask) {
                        let (o, _) = some!(i, self.lanes[i].range(a.get(i), [32, 0, 0, 0]));
                        let bytes = self.lanes[i].mem[o..o + 32].try_into().unwrap();
                        d.set(i, U256::from_be_bytes::<32>(bytes).into_limbs());
                    }
                }
                Op::Mstore(a, v) => {
                    let (a, v) = (view(a), view(v));
                    for i in lanes(mask) {
                        let (o, _) = some!(i, self.lanes[i].range(a.get(i), [32, 0, 0, 0]));
                        let bytes = U256::from_limbs(v.get(i)).to_be_bytes::<32>();
                        self.lanes[i].mem[o..o + 32].copy_from_slice(&bytes);
                    }
                }
                Op::Mstore8(a, v) => {
                    let (a, v) = (view(a), view(v));
                    for i in lanes(mask) {
                        let (o, _) = some!(i, self.lanes[i].range(a.get(i), [1, 0, 0, 0]));
                        self.lanes[i].mem[o] = v.get(i)[0] as u8;
                    }
                }
                Op::Copy(kind, dst, src, len) => {
                    let (dst, src, len) = (view(dst), view(src), view(len));
                    for i in lanes(mask) {
                        let n = some!(i, word::small(len.get(i)));
                        pay!(i, 3 * n.div_ceil(32) as u64);
                        let (o, n) = some!(i, self.lanes[i].range(dst.get(i), len.get(i)));
                        if n == 0 {
                            continue;
                        }
                        match kind {
                            Copy_::Memory => {
                                let (s, _) = some!(i, self.lanes[i].range(src.get(i), len.get(i)));
                                self.lanes[i].mem.copy_within(s..s + n, o);
                            }
                            Copy_::Calldata => {
                                copy_padded(&mut self.lanes[i].mem[o..o + n], &cases[i].data, src.get(i))
                            }
                            Copy_::Code => {
                                copy_padded(&mut self.lanes[i].mem[o..o + n], job.code, src.get(i))
                            }
                        }
                    }
                }
                Op::ReturndataCopy(s, n) => {
                    let (s, n) = (view(s), view(n));
                    for i in lanes(mask) {
                        if word::truthy(s.get(i)) || word::truthy(n.get(i)) {
                            fault!(i, Exit::Halt);
                        }
                    }
                }
                Op::Keccak(d, a, n) => {
                    let (d, a, n) = (slot(d as usize), view(a), view(n));
                    for i in lanes(mask) {
                        let len = some!(i, word::small(n.get(i)));
                        pay!(i, 6 * len.div_ceil(32) as u64);
                        let (o, len) = some!(i, self.lanes[i].range(a.get(i), n.get(i)));
                        let hash = Self::keccak(&mut self.memo, &self.lanes[i].mem[o..o + len]);
                        d.set(i, U256::from_be_bytes(hash.0).into_limbs());
                    }
                }
                Op::Sload(d, a) => {
                    let (d, a) = (slot(d as usize), view(a));
                    for i in lanes(mask) {
                        let (at, cold) = self.touch(i, U256::from_limbs(a.get(i)), load)?;
                        pay!(i, if cold { 2100 } else { 100 });
                        d.set(i, self.lanes[i].storage.list[at].present.into_limbs());
                    }
                }
                Op::Sstore(a, v) => {
                    let (a, v) = (view(a), view(v));
                    for i in lanes(mask) {
                        if self.lanes[i].gas <= 2300 {
                            fault!(i, Exit::Halt);
                        }
                        let (at, cold) = self.touch(i, U256::from_limbs(a.get(i)), load)?;
                        let new = U256::from_limbs(v.get(i));
                        let lane = &mut self.lanes[i];
                        let c = &mut lane.storage.list[at];
                        let (cost, refund) = sstore(c.original, c.present, new);
                        c.present = new;
                        lane.refund += refund;
                        pay!(i, cost + if cold { 2100 } else { 0 });
                    }
                }
                Op::Tload(d, a) => {
                    let (d, a) = (slot(d as usize), view(a));
                    for i in lanes(mask) {
                        let t = &self.lanes[i].transient;
                        let at = t.find(U256::from_limbs(a.get(i)));
                        d.set(i, at.map_or([0; 4], |at| t.list[at].present.into_limbs()));
                    }
                }
                Op::Tstore(a, v) => {
                    let (a, v) = (view(a), view(v));
                    for i in lanes(mask) {
                        let t = &mut self.lanes[i].transient;
                        let slot = U256::from_limbs(a.get(i));
                        let at = t.find(slot).unwrap_or_else(|| t.insert(slot, U256::ZERO));
                        t.list[at].present = U256::from_limbs(v.get(i));
                    }
                }
                Op::Log(n, a, len, topics) => {
                    let (a, len) = (view(a), view(len));
                    for i in lanes(mask) {
                        let bytes = some!(i, word::small(len.get(i)));
                        pay!(i, 8 * bytes as u64);
                        let (o, len) = some!(i, self.lanes[i].range(a.get(i), len.get(i)));
                        let topics = topics[..n as usize].iter();
                        let topics = topics.map(|&t| U256::from_limbs(view(t).get(i)).into());
                        let data = Bytes::copy_from_slice(&self.lanes[i].mem[o..o + len]);
                        let data = LogData::new_unchecked(topics.collect(), data);
                        self.lanes[i].logs.push(Log { address: job.address, data });
                    }
                }
                Op::Move(d, a) => map1(slot(d as usize), view(a), mask, |a| a),
                Op::Store(rel, a) => {
                    let d = slot((top as isize + rel as isize) as usize);
                    let a = view(a);
                    if mask == u64::MAX {
                        map1(d, a, mask, |a| a);
                    } else {
                        // Lanes outside the group may keep live values in this slot.
                        lanes(mask).for_each(|i| d.set(i, a.get(i)));
                    }
                }
            }
        }

        let height = (height as i32 + block.delta) as u32;
        match block.end {
            End::Goto(next) => self.join(next, height, mask),
            End::Stop => self.stop(mask, Exit::Success),
            End::Halt => self.stop(mask, Exit::Halt),
            End::Escape => self.stop(mask, Exit::Escape),
            End::Jump(dest) => self.jump(job.plan, view(dest), height, mask),
            End::JumpIf { dest, cond, next } => {
                let cond = view(cond);
                let mut taken = 0u64;
                for i in 0..W {
                    taken |= (word::truthy(cond.get(i)) as u64) << i;
                }
                self.join(next, height, mask & !taken);
                self.jump(job.plan, view(dest), height, mask & taken);
            }
            End::Return(a, n) | End::Revert(a, n) => {
                let (a, n) = (view(a), view(n));
                let ok = matches!(block.end, End::Return(..));
                for i in lanes(mask) {
                    let lane = &mut self.lanes[i];
                    lane.exit = match lane.range(a.get(i), n.get(i)) {
                        Some((o, n)) => {
                            lane.output = lane.mem[o..o + n].to_vec();
                            if ok { Exit::Success } else { Exit::Revert }
                        }
                        None => Exit::Halt,
                    };
                }
            }
        }
        Ok(())
    }

    #[inline(always)]
    fn jump(&mut self, plan: &Plan, dest: View, height: u32, mask: u64) {
        let find = |v: Limbs| word::small(v).and_then(|pc| plan.dests.get(&pc).copied());
        let mut rest = mask;
        while rest != 0 {
            // Peel off all lanes that share the first remaining lane's destination.
            let v = dest.get(rest.trailing_zeros() as usize);
            let same = match dest {
                View::Const(_) => rest,
                View::Lanes(_) => lanes(rest).filter(|&i| dest.get(i) == v).fold(0, |m, i| m | 1 << i),
            };
            match find(v) {
                Some(block) => self.join(block, height, same),
                None => self.stop(same, Exit::Halt),
            }
            rest &= !same;
        }
    }
}

/// Cancun SSTORE cost without the cold surcharge, and refund change (EIP-2200, 2929, 3529).
fn sstore(original: U256, present: U256, new: U256) -> (u64, i64) {
    const CLEAR: i64 = 4800;
    if new == present {
        return (100, 0);
    }
    if original == present {
        if original.is_zero() {
            return (20_000, 0);
        }
        return (2900, if new.is_zero() { CLEAR } else { 0 });
    }
    let mut refund = 0;
    if !original.is_zero() {
        if present.is_zero() {
            refund -= CLEAR;
        } else if new.is_zero() {
            refund += CLEAR;
        }
    }
    if original == new {
        refund += if original.is_zero() { 19_900 } else { 2800 };
    }
    (100, refund)
}

#[inline(always)]
fn binary(op: Bin, d: &mut Slot, a: View, b: View, mask: u64) {
    match op {
        Bin::Add => map2(d, a, b, mask, word::add),
        Bin::Sub => map2(d, a, b, mask, word::sub),
        Bin::Mul => map2(d, a, b, mask, word::mul),
        Bin::Lt => map2(d, a, b, mask, word::lt),
        Bin::Gt => map2(d, b, a, mask, word::lt),
        Bin::Slt => map2(d, a, b, mask, word::slt),
        Bin::Sgt => map2(d, b, a, mask, word::slt),
        Bin::Eq => map2(d, a, b, mask, word::eq),
        Bin::And => map2(d, a, b, mask, |a, b| [a[0] & b[0], a[1] & b[1], a[2] & b[2], a[3] & b[3]]),
        Bin::Or => map2(d, a, b, mask, |a, b| [a[0] | b[0], a[1] | b[1], a[2] | b[2], a[3] | b[3]]),
        Bin::Xor => map2(d, a, b, mask, |a, b| [a[0] ^ b[0], a[1] ^ b[1], a[2] ^ b[2], a[3] ^ b[3]]),
        Bin::Shl | Bin::Shr => {
            if let (View::Const(k), View::Lanes(v)) = (a, b) {
                let by = word::small(k).unwrap_or(256).min(256);
                return word::shift_const(d, v, by, op == Bin::Shl);
            }
            scalar(op, d, a, b, mask)
        }
        _ => scalar(op, d, a, b, mask),
    }
}

#[inline(never)]
fn scalar(op: Bin, d: &mut Slot, a: View, b: View, mask: u64) {
    lanes(mask).for_each(|i| d.set(i, crate::plan::eval(op, a.get(i), b.get(i))));
}
