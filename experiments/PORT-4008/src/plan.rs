//! Compile legacy bytecode into basic blocks of register operations.
//!
//! PUSH, DUP, SWAP and POP disappear here: each block runs against a symbolic
//! stack and only writes back the slots it changed. Static gas and the stack
//! bounds are summed per block, and a call-constant value such as TIMESTAMP is an
//! ordinary constant that takes part in folding.

use crate::word::{self, Limbs};
use revm::primitives::U256;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Src {
    Const(Limbs),
    /// Block-local temporary, shared by every lane group.
    Temp(u32),
    /// Stack slot relative to the height on block entry (`-1` is the entry top).
    Stack(i32),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Bin {
    Add, Mul, Sub, Div, Sdiv, Mod, Smod, SignExtend,
    Lt, Gt, Slt, Sgt, Eq, And, Or, Xor, Byte, Shl, Shr, Sar,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Env { Caller, CalldataSize, GasPrice, Msize, Gas }

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Copy_ { Calldata, Code, Memory }

#[derive(Clone, Debug)]
pub enum Op {
    /// Static gas of the ops up to the next point that can observe gas.
    Charge(u64),
    IsZero(u32, Src),
    Not(u32, Src),
    Bin(Bin, u32, Src, Src),
    /// ADDMOD (`false`) or MULMOD (`true`).
    ModOp(bool, u32, Src, Src, Src),
    Exp(u32, Src, Src),
    Env(Env, u32),
    CalldataLoad(u32, Src),
    Mload(u32, Src),
    Mstore(Src, Src),
    Mstore8(Src, Src),
    Copy(Copy_, Src, Src, Src),
    /// RETURNDATACOPY without a prior call: any non-empty range halts.
    ReturndataCopy(Src, Src),
    Keccak(u32, Src, Src),
    Sload(u32, Src),
    Sstore(Src, Src),
    Tload(u32, Src),
    Tstore(Src, Src),
    Log(u8, Src, Src, [Src; 4]),
    Move(u32, Src),
    /// Masked write to a stack slot at block exit.
    Store(i32, Src),
}

#[derive(Clone, Debug)]
pub enum End {
    Goto(u32),
    Jump(Src),
    JumpIf { dest: Src, cond: Src, next: u32 },
    Return(Src, Src),
    Revert(Src, Src),
    Stop,
    Halt,
    /// The lane needs an operation this engine does not model.
    Escape,
}

#[derive(Debug)]
pub struct Block {
    pub ops: Vec<Op>,
    pub end: End,
    /// Entries required on the stack.
    pub need: usize,
    /// Highest growth over the entry height.
    pub grow: usize,
    /// Height change at exit.
    pub delta: i32,
}

impl Block {
    /// The block ends the transaction.
    pub fn exits(&self) -> bool {
        !matches!(self.end, End::Goto(_) | End::Jump(_) | End::JumpIf { .. })
    }
}

pub struct Plan {
    pub blocks: Vec<Block>,
    /// JUMPDEST program counter to block.
    pub dests: HashMap<usize, u32>,
    pub temps: usize,
}

/// Values that are the same for every transaction of a sweep.
#[derive(Clone, Default)]
pub struct Fixed {
    pub address: U256,
    pub self_balance: U256,
    pub coinbase: U256,
    pub timestamp: U256,
    pub number: U256,
    pub prevrandao: U256,
    pub gas_limit: U256,
    pub chain_id: U256,
    pub basefee: U256,
    pub blob_basefee: U256,
}

/// Scalar definition of every two-operand opcode, used for folding and slow lanes.
#[inline]
pub fn eval(op: Bin, a: Limbs, b: Limbs) -> Limbs {
    let (x, y) = (U256::from_limbs(a), U256::from_limbs(b));
    let neg = |v: U256| v.bit(255);
    let abs = |v: U256| if neg(v) { v.wrapping_neg() } else { v };
    let shift = || word::small(a).filter(|&s| s < 256);
    match op {
        Bin::Add => word::add(a, b),
        Bin::Mul => word::mul(a, b),
        Bin::Sub => word::sub(a, b),
        Bin::Div => word::div(a, b),
        Bin::Sdiv => {
            let q = abs(x).checked_div(abs(y)).unwrap_or_default();
            if neg(x) != neg(y) { q.wrapping_neg() } else { q }.into_limbs()
        }
        Bin::Mod => x.checked_rem(y).unwrap_or_default().into_limbs(),
        Bin::Smod => {
            let r = abs(x).checked_rem(abs(y)).unwrap_or_default();
            if neg(x) { r.wrapping_neg() } else { r }.into_limbs()
        }
        Bin::SignExtend => match word::small(a) {
            Some(k) if k < 31 => {
                let bit = 8 * k + 7;
                let mask = (U256::from(1) << (bit + 1)) - U256::from(1);
                if y.bit(bit) { y | !mask } else { y & mask }.into_limbs()
            }
            _ => b,
        },
        Bin::Lt => word::lt(a, b),
        Bin::Gt => word::lt(b, a),
        Bin::Slt => word::slt(a, b),
        Bin::Sgt => word::slt(b, a),
        Bin::Eq => word::eq(a, b),
        Bin::And => std::array::from_fn(|l| a[l] & b[l]),
        Bin::Or => std::array::from_fn(|l| a[l] | b[l]),
        Bin::Xor => std::array::from_fn(|l| a[l] ^ b[l]),
        Bin::Byte => match word::small(a) {
            Some(k) if k < 32 => [y.byte(31 - k) as u64, 0, 0, 0],
            _ => [0; 4],
        },
        Bin::Shl => shift().map_or([0; 4], |s| (y << s).into_limbs()),
        Bin::Shr => shift().map_or([0; 4], |s| (y >> s).into_limbs()),
        Bin::Sar => match shift() {
            Some(s) => y.arithmetic_shr(s).into_limbs(),
            None if neg(y) => [u64::MAX; 4],
            None => [0; 4],
        },
    }
}

/// Symbolic stack of one block under construction.
struct Builder {
    ops: Vec<Op>,
    sym: Vec<Src>,
    need: usize,
    grow: usize,
    next: u32,
    /// Index of the open `Charge`.
    charge: Option<usize>,
}

impl Builder {
    fn new() -> Self {
        Builder { ops: vec![], sym: vec![], need: 0, grow: 0, next: 0, charge: None }
    }
    /// Pull entry slots into the symbolic stack until it holds `n` values.
    fn ensure(&mut self, n: usize) {
        while self.sym.len() < n {
            self.need += 1;
            self.sym.insert(0, Src::Stack(-(self.need as i32)));
        }
    }
    fn pop(&mut self) -> Src {
        self.ensure(1);
        self.sym.pop().unwrap()
    }
    fn push(&mut self, v: Src) {
        self.sym.push(v);
        self.grow = self.grow.max(self.sym.len().saturating_sub(self.need));
    }
    fn temp(&mut self) -> u32 {
        self.next += 1;
        self.next - 1
    }
    fn gas(&mut self, g: u64) {
        match self.charge {
            Some(i) => {
                let Op::Charge(total) = &mut self.ops[i] else { unreachable!() };
                *total += g;
            }
            None => {
                self.charge = Some(self.ops.len());
                self.ops.push(Op::Charge(g));
            }
        }
    }
    fn emit(&mut self, f: impl FnOnce(u32) -> Op) {
        let t = self.temp();
        self.ops.push(f(t));
        self.push(Src::Temp(t));
    }
    fn bin(&mut self, op: Bin) {
        let (a, b) = (self.pop(), self.pop());
        if let (Src::Const(a), Src::Const(b)) = (a, b) {
            return self.push(Src::Const(eval(op, a, b)));
        }
        self.emit(|t| Op::Bin(op, t, a, b));
    }

    fn finish(mut self, mut end: End, temps: &mut usize) -> Block {
        // Slots whose content changed, as (relative position, new value).
        let base = -(self.need as i32);
        let mut stores: Vec<(i32, Src)> = self
            .sym
            .iter()
            .enumerate()
            .map(|(i, &v)| (base + i as i32, v))
            .filter(|&(pos, v)| v != Src::Stack(pos))
            .collect();
        // A value read from a slot that is about to be overwritten moves to a temporary first.
        let hit: Vec<i32> = stores.iter().map(|s| s.0).collect();
        let mut moved: HashMap<i32, u32> = HashMap::new();
        let (ops, next) = (&mut self.ops, &mut self.next);
        let mut fix = |v: &mut Src| {
            if let Src::Stack(p) = *v {
                if hit.contains(&p) {
                    let t = *moved.entry(p).or_insert_with(|| {
                        *next += 1;
                        ops.push(Op::Move(*next - 1, Src::Stack(p)));
                        *next - 1
                    });
                    *v = Src::Temp(t);
                }
            }
        };
        stores.iter_mut().for_each(|(_, v)| fix(v));
        end_sources(&mut end).into_iter().for_each(&mut fix);
        self.ops.extend(stores.into_iter().map(|(p, v)| Op::Store(p, v)));

        allocate(&mut self.ops, &mut end, self.next as usize, temps);
        Block {
            delta: self.sym.len() as i32 - self.need as i32,
            ops: self.ops,
            end,
            need: self.need,
            grow: self.grow,
        }
    }
}

fn end_sources(end: &mut End) -> Vec<&mut Src> {
    match end {
        End::Jump(a) => vec![a],
        End::JumpIf { dest, cond, .. } => vec![dest, cond],
        End::Return(a, b) | End::Revert(a, b) => vec![a, b],
        _ => vec![],
    }
}

/// Destination temporary and sources of an op.
fn operands(op: &mut Op) -> (Option<&mut u32>, Vec<&mut Src>) {
    match op {
        Op::Charge(_) => (None, vec![]),
        Op::Env(_, d) => (Some(d), vec![]),
        Op::IsZero(d, a) | Op::Not(d, a) | Op::CalldataLoad(d, a) | Op::Mload(d, a)
        | Op::Sload(d, a) | Op::Tload(d, a) | Op::Move(d, a) => (Some(d), vec![a]),
        Op::Bin(_, d, a, b) | Op::Exp(d, a, b) | Op::Keccak(d, a, b) => (Some(d), vec![a, b]),
        Op::ModOp(_, d, a, b, c) => (Some(d), vec![a, b, c]),
        Op::Mstore(a, b) | Op::Mstore8(a, b) | Op::Sstore(a, b) | Op::Tstore(a, b)
        | Op::ReturndataCopy(a, b) => (None, vec![a, b]),
        Op::Copy(_, a, b, c) => (None, vec![a, b, c]),
        Op::Log(n, a, b, t) => {
            let mut v = vec![a, b];
            v.extend(t.iter_mut().take(*n as usize));
            (None, v)
        }
        Op::Store(_, a) => (None, vec![a]),
    }
}

/// Drop unused pure ops and reuse temporaries, keeping the hot working set small.
/// A destination is chosen before its sources are released, so they never alias.
fn allocate(ops: &mut Vec<Op>, end: &mut End, count: usize, temps: &mut usize) {
    let mut last = vec![0usize; count];
    let mark = |last: &mut Vec<usize>, srcs: Vec<&mut Src>, at| {
        for s in srcs {
            if let Src::Temp(t) = s {
                last[*t as usize] = last[*t as usize].max(at);
            }
        }
    };
    mark(&mut last, end_sources(end), usize::MAX);
    let mut keep = vec![true; ops.len()];
    for i in (0..ops.len()).rev() {
        let pure = matches!(ops[i], Op::IsZero(..) | Op::Not(..) | Op::Bin(..) | Op::ModOp(..)
            | Op::Env(..) | Op::CalldataLoad(..) | Op::Move(..));
        let (d, srcs) = operands(&mut ops[i]);
        if pure && d.is_some_and(|d| last[*d as usize] == 0) {
            keep[i] = false;
            continue;
        }
        mark(&mut last, srcs, i + 1);
    }
    let mut free: Vec<u32> = vec![];
    let mut place = vec![u32::MAX; count];
    let mut used = 0;
    for i in 0..ops.len() {
        if !keep[i] {
            continue;
        }
        let (d, srcs) = operands(&mut ops[i]);
        let mut release = vec![];
        if let Some(d) = d {
            let t = *d as usize;
            place[t] = free.pop().unwrap_or_else(|| {
                used += 1;
                used - 1
            });
            *d = place[t];
            if last[t] == 0 {
                release.push(place[t]);
            }
        }
        for s in srcs {
            if let Src::Temp(t) = s {
                let old = *t as usize;
                *t = place[old];
                if last[old] == i + 1 && !release.contains(t) {
                    release.push(*t);
                }
            }
        }
        free.extend(release);
    }
    for s in end_sources(end) {
        if let Src::Temp(t) = s {
            *t = place[*t as usize];
        }
    }
    let mut it = keep.into_iter();
    ops.retain(|_| it.next().unwrap());
    *temps = (*temps).max(used as usize);
}

impl Plan {
    pub fn compile(code: &[u8], fixed: &Fixed) -> Plan {
        // Block leaders: entry, each JUMPDEST, and the op after each JUMPI.
        let mut leaders = vec![0usize];
        let mut pc = 0;
        while pc < code.len() {
            let op = code[pc];
            if op == 0x5b && pc != 0 {
                leaders.push(pc);
            }
            pc += 1 + if (0x60..=0x7f).contains(&op) { op as usize - 0x5f } else { 0 };
            if op == 0x57 && code.get(pc) != Some(&0x5b) {
                leaders.push(pc);
            }
        }
        let index: HashMap<usize, u32> =
            leaders.iter().enumerate().map(|(i, &pc)| (pc, i as u32)).collect();
        let dests = index.iter().filter(|(pc, _)| code.get(**pc) == Some(&0x5b));
        let mut plan = Plan { blocks: vec![], dests: dests.map(|(a, b)| (*a, *b)).collect(), temps: 1 };
        for &start in &leaders {
            let block = compile_block(code, start, &index, fixed, &mut plan.temps);
            plan.blocks.push(block);
        }
        plan
    }
}

fn compile_block(
    code: &[u8],
    start: usize,
    index: &HashMap<usize, u32>,
    fixed: &Fixed,
    temps: &mut usize,
) -> Block {
    let mut b = Builder::new();
    let mut pc = start;
    let k = |v: U256| Src::Const(v.into_limbs());
    let end = loop {
        if pc != start {
            if let Some(&next) = index.get(&pc) {
                break End::Goto(next);
            }
        }
        let Some(&op) = code.get(pc) else { break End::Stop };
        let at = pc;
        pc += 1;
        use Bin::*;
        match op {
            0x00 => break End::Stop,
            0x01 => { b.gas(3); b.bin(Add) }
            0x02 => { b.gas(5); b.bin(Mul) }
            0x03 => { b.gas(3); b.bin(Sub) }
            0x04 => { b.gas(5); b.bin(Div) }
            0x05 => { b.gas(5); b.bin(Sdiv) }
            0x06 => { b.gas(5); b.bin(Mod) }
            0x07 => { b.gas(5); b.bin(Smod) }
            0x08 | 0x09 => {
                b.gas(8);
                let (x, y, m) = (b.pop(), b.pop(), b.pop());
                b.emit(|t| Op::ModOp(op == 0x09, t, x, y, m));
            }
            0x0a => {
                b.gas(10);
                let (x, e) = (b.pop(), b.pop());
                b.emit(|t| Op::Exp(t, x, e));
            }
            0x0b => { b.gas(5); b.bin(SignExtend) }
            0x10 => { b.gas(3); b.bin(Lt) }
            0x11 => { b.gas(3); b.bin(Gt) }
            0x12 => { b.gas(3); b.bin(Slt) }
            0x13 => { b.gas(3); b.bin(Sgt) }
            0x14 => { b.gas(3); b.bin(Eq) }
            0x15 | 0x19 => {
                b.gas(3);
                match (b.pop(), op) {
                    (Src::Const(a), 0x15) => b.push(Src::Const([!word::truthy(a) as u64, 0, 0, 0])),
                    (Src::Const(a), _) => b.push(Src::Const(a.map(|x| !x))),
                    (a, 0x15) => b.emit(|t| Op::IsZero(t, a)),
                    (a, _) => b.emit(|t| Op::Not(t, a)),
                }
            }
            0x16 => { b.gas(3); b.bin(And) }
            0x17 => { b.gas(3); b.bin(Or) }
            0x18 => { b.gas(3); b.bin(Xor) }
            0x1a => { b.gas(3); b.bin(Byte) }
            0x1b => { b.gas(3); b.bin(Shl) }
            0x1c => { b.gas(3); b.bin(Shr) }
            0x1d => { b.gas(3); b.bin(Sar) }
            0x20 => {
                b.gas(30);
                let (off, len) = (b.pop(), b.pop());
                b.emit(|t| Op::Keccak(t, off, len));
            }
            0x30 => { b.gas(2); b.push(k(fixed.address)) }
            0x32 | 0x33 => { b.gas(2); b.emit(|t| Op::Env(Env::Caller, t)) }
            0x34 => { b.gas(2); b.push(k(U256::ZERO)) }
            0x35 => { b.gas(3); let a = b.pop(); b.emit(|t| Op::CalldataLoad(t, a)) }
            0x36 => { b.gas(2); b.emit(|t| Op::Env(Env::CalldataSize, t)) }
            0x37 | 0x39 | 0x5e => {
                b.gas(3);
                let (d, s, n) = (b.pop(), b.pop(), b.pop());
                let kind = match op { 0x37 => Copy_::Calldata, 0x39 => Copy_::Code, _ => Copy_::Memory };
                b.ops.push(Op::Copy(kind, d, s, n));
            }
            0x38 => { b.gas(2); b.push(k(U256::from(code.len()))) }
            0x3a => { b.gas(2); b.emit(|t| Op::Env(Env::GasPrice, t)) }
            0x3d => { b.gas(2); b.push(k(U256::ZERO)) }
            0x3e => {
                b.gas(3);
                let (_, s, n) = (b.pop(), b.pop(), b.pop());
                b.ops.push(Op::ReturndataCopy(s, n));
            }
            0x41 => { b.gas(2); b.push(k(fixed.coinbase)) }
            0x42 => { b.gas(2); b.push(k(fixed.timestamp)) }
            0x43 => { b.gas(2); b.push(k(fixed.number)) }
            0x44 => { b.gas(2); b.push(k(fixed.prevrandao)) }
            0x45 => { b.gas(2); b.push(k(fixed.gas_limit)) }
            0x46 => { b.gas(2); b.push(k(fixed.chain_id)) }
            0x47 => { b.gas(5); b.push(k(fixed.self_balance)) }
            0x48 => { b.gas(2); b.push(k(fixed.basefee)) }
            0x49 => { b.gas(3); b.pop(); b.push(k(U256::ZERO)) }
            0x4a => { b.gas(2); b.push(k(fixed.blob_basefee)) }
            0x50 => { b.gas(2); b.pop(); }
            0x51 => { b.gas(3); let a = b.pop(); b.emit(|t| Op::Mload(t, a)) }
            0x52 => { b.gas(3); let (a, v) = (b.pop(), b.pop()); b.ops.push(Op::Mstore(a, v)) }
            0x53 => { b.gas(3); let (a, v) = (b.pop(), b.pop()); b.ops.push(Op::Mstore8(a, v)) }
            0x54 => { let a = b.pop(); b.emit(|t| Op::Sload(t, a)) }
            0x55 => {
                // SSTORE inspects the remaining gas, so later costs must not be prepaid.
                let (a, v) = (b.pop(), b.pop());
                b.ops.push(Op::Sstore(a, v));
                b.charge = None;
            }
            0x56 => { b.gas(8); break End::Jump(b.pop()) }
            0x57 => {
                b.gas(10);
                let (dest, cond) = (b.pop(), b.pop());
                break End::JumpIf { dest, cond, next: index[&pc] };
            }
            0x58 => { b.gas(2); b.push(k(U256::from(at))) }
            0x59 => { b.gas(2); b.emit(|t| Op::Env(Env::Msize, t)) }
            0x5a => { b.gas(2); b.emit(|t| Op::Env(Env::Gas, t)); b.charge = None }
            0x5b => b.gas(1),
            0x5c => { b.gas(100); let a = b.pop(); b.emit(|t| Op::Tload(t, a)) }
            0x5d => { b.gas(100); let (a, v) = (b.pop(), b.pop()); b.ops.push(Op::Tstore(a, v)) }
            0x5f => { b.gas(2); b.push(k(U256::ZERO)) }
            0x60..=0x7f => {
                b.gas(3);
                let n = op as usize - 0x5f;
                let mut word = [0u8; 32];
                for (i, byte) in code[pc.min(code.len())..].iter().take(n).enumerate() {
                    word[32 - n + i] = *byte;
                }
                b.push(k(U256::from_be_bytes(word)));
                pc += n;
            }
            0x80..=0x8f => {
                b.gas(3);
                let n = op as usize - 0x7f;
                b.ensure(n);
                b.push(b.sym[b.sym.len() - n]);
            }
            0x90..=0x9f => {
                b.gas(3);
                let n = op as usize - 0x8f;
                b.ensure(n + 1);
                let top = b.sym.len() - 1;
                b.sym.swap(top, top - n);
            }
            0xa0..=0xa4 => {
                let n = op - 0xa0;
                b.gas(375 * (n as u64 + 1));
                let (off, len) = (b.pop(), b.pop());
                let mut topics = [Src::Const([0; 4]); 4];
                topics.iter_mut().take(n as usize).for_each(|t| *t = b.pop());
                b.ops.push(Op::Log(n, off, len, topics));
            }
            0xf3 => { let (a, n) = (b.pop(), b.pop()); break End::Return(a, n) }
            0xfd => { let (a, n) = (b.pop(), b.pop()); break End::Revert(a, n) }
            // BALANCE, EXTCODE*, BLOCKHASH, CREATE*, CALL*, SELFDESTRUCT.
            0x31 | 0x3b | 0x3c | 0x3f | 0x40 | 0xf0..=0xf2 | 0xf4 | 0xf5 | 0xfa | 0xff => {
                break End::Escape;
            }
            _ => break End::Halt,
        }
    };
    b.finish(end, temps)
}
