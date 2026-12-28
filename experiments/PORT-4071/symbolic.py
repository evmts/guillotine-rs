"""Path-complete symbolic execution of one EVM call frame.

Every input the program can observe is a solver variable. An instruction this
file cannot model exactly raises Unsupported, so it never contributes to a proof.
Gas is not modelled: results are about calls that have enough of it.
"""
from dataclasses import dataclass, field
import z3

WORD = 256
MASK = (1 << WORD) - 1
MEMORY_LIMIT = 1 << 20
CONTRACT = 0x1000000000000000000000000000000000000000


class Unsupported(Exception):
    pass


def word(value):
    return z3.BitVecVal(value, WORD)


def concrete(term):
    return term.as_long() if z3.is_bv_value(term) else None


def flag(condition):
    return z3.If(condition, word(1), word(0))


@dataclass
class World:
    """The universally quantified input, shared by both programs."""
    data: z3.ArrayRef = field(default_factory=lambda: z3.Array("calldata", z3.BitVecSort(WORD), z3.BitVecSort(8)))
    size: z3.BitVecRef = field(default_factory=lambda: z3.BitVec("calldatasize", WORD))
    storage: z3.ArrayRef = field(default_factory=lambda: z3.Array("storage", z3.BitVecSort(WORD), z3.BitVecSort(WORD)))
    caller: z3.BitVecRef = field(default_factory=lambda: z3.BitVec("caller", 160))
    value: z3.BitVecRef = field(default_factory=lambda: z3.BitVec("callvalue", WORD))
    time: z3.BitVecRef = field(default_factory=lambda: z3.BitVec("timestamp", 64))
    number: z3.BitVecRef = field(default_factory=lambda: z3.BitVec("number", 64))
    max_calldata: int = 1 << 20

    def __post_init__(self):
        self.facts = [z3.ULE(self.size, self.max_calldata)]
        self.hashes = {}
        self.nonlinear = {}
        self.slots = {}
        self._bytes = {}

    def byte(self, index):
        """Reads past the end are zero. The fact ties the array to the size."""
        key = concrete(index)
        if key not in self._bytes:
            read = z3.Select(self.data, index)
            self.facts.append(z3.Implies(z3.UGE(index, self.size), read == 0))
            self._bytes[key] = read
        return self._bytes[key]

    def calldata(self, offset, count):
        at = concrete(offset)
        if at is None:
            raise Unsupported("symbolic calldata offset")
        return [self.byte(word(at + i)) if at + i < self.max_calldata else z3.BitVecVal(0, 8)
                for i in range(count)]

    def keccak(self, data):
        """Any function of the bytes. A proof therefore holds for Keccak too."""
        if not data:
            term = z3.BitVec("keccak_empty", WORD)
            self.hashes[term.get_id()] = (term, None)
            return term
        packed = z3.simplify(z3.Concat(*data)) if len(data) > 1 else data[0]
        size = packed.size()
        term = z3.Function(f"keccak{size // 8}", z3.BitVecSort(size), z3.BitVecSort(WORD))(packed)
        self.hashes[term.get_id()] = (term, packed)
        return term

    def opaque(self, name, definition, *terms):
        """Stand in an arbitrary function for a nonlinear operation.

        Proofs stay sound and avoid 256-bit multiplier circuits. `definitions`
        restores the exact meaning where a proof needs it.
        """
        term = z3.Function(name, *[z3.BitVecSort(WORD)] * (len(terms) + 1))(*terms)
        self.nonlinear[term.get_id()] = (term, definition)
        return term

    def definitions(self, *formulas):
        found, seen, pending = [], set(), list(formulas)
        while pending:
            term = pending.pop()
            if term.get_id() in seen:
                continue
            seen.add(term.get_id())
            entry = self.nonlinear.get(term.get_id())
            if entry and entry[1] is not None:
                found.append(entry[0] == entry[1])
            pending += term.children()
        return found

    def initial(self, slot):
        self.slots[slot.get_id()] = slot


class ConcreteWorld(World):
    """Fixed inputs run through the same semantics, for conformance tests."""

    def __init__(self, data=b"", caller=0, value=0, time=1, number=1, storage=None, digest=None):
        self.raw, self.digest = data, digest
        store = z3.K(z3.BitVecSort(WORD), word(0))
        for slot, item in (storage or {}).items():
            store = z3.Store(store, word(slot), word(item))
        super().__init__(data=None, size=word(len(data)), storage=store, caller=z3.BitVecVal(caller, 160),
                         value=word(value), time=z3.BitVecVal(time, 64), number=z3.BitVecVal(number, 64))

    def calldata(self, offset, count):
        at = concrete(offset)
        return [z3.BitVecVal(self.raw[at + i] if at + i < len(self.raw) else 0, 8) for i in range(count)]

    def keccak(self, data):
        return word(int(self.digest(bytes(concrete(z3.simplify(b)) for b in data)), 16))


@dataclass
class Outcome:
    conditions: list
    ok: bool
    output: list
    storage: z3.ArrayRef
    logs: list
    writes: list
    steps: int


def multiply(a, b, opaque):
    for x, y in ((a, b), (b, a)):
        c = concrete(x)
        if c is not None:
            if c == 0:
                return word(0)
            if c & (c - 1) == 0:
                return y << (c.bit_length() - 1)
    if opaque is None or (concrete(a) is not None and concrete(b) is not None):
        return a * b
    if a.get_id() > b.get_id():
        a, b = b, a
    return opaque("mul", a * b, a, b)


def divide(name, a, b, opaque):
    c, d = concrete(a), concrete(b)
    if d == 0:
        return word(0)
    if name in ("div", "mod") and d is not None and d & (d - 1) == 0:
        return z3.LShR(a, d.bit_length() - 1) if name == "div" else a & word(d - 1)
    real = {"div": z3.UDiv, "mod": z3.URem, "sdiv": lambda x, y: x / y, "smod": z3.SRem}[name](a, b)
    if opaque is not None and (c is None or d is None):
        real = opaque(name, real, a, b)
    return z3.If(b == 0, word(0), real)


def modular(name, a, b, m, opaque):
    wide = [z3.ZeroExt(WORD, t) for t in (a, b, m)]
    total = wide[0] + wide[1] if name == "addmod" else wide[0] * wide[1]
    real = z3.Extract(WORD - 1, 0, z3.URem(total, wide[2]))
    if opaque is not None and None in [concrete(t) for t in (a, b, m)]:
        if a.get_id() > b.get_id():
            a, b = b, a
        real = opaque(name, real, a, b, m)
    return z3.If(m == 0, word(0), real)


def power(base, exponent, opaque):
    b, e = concrete(base), concrete(exponent)
    if b is not None and e is not None:
        return word(pow(b, e, 1 << WORD))
    if b is not None and b and b & (b - 1) == 0:
        shift = b.bit_length() - 1
        limit = (WORD - 1) // shift if shift else MASK
        return z3.If(z3.UGT(exponent, limit), word(0), word(1) << (exponent * shift))
    if e is not None and e <= 8:
        result = word(1)
        for _ in range(e):
            result = z3.simplify(multiply(result, base, opaque))
        return result
    if opaque is None:
        raise Unsupported("symbolic EXP")
    return opaque("exp", None, base, exponent)


def sign_extend(index, value):
    result = value
    for i in range(31):
        bits = 8 * (i + 1)
        result = z3.If(index == i, z3.SignExt(WORD - bits, z3.Extract(bits - 1, 0, value)), result)
    return result


BINARY = {
    0x01: lambda a, b, x: a + b,
    0x02: multiply,
    0x03: lambda a, b, x: a - b,
    0x04: lambda a, b, x: divide("div", a, b, x),
    0x05: lambda a, b, x: divide("sdiv", a, b, x),
    0x06: lambda a, b, x: divide("mod", a, b, x),
    0x07: lambda a, b, x: divide("smod", a, b, x),
    0x0A: power,
    0x0B: lambda a, b, x: sign_extend(a, b),
    0x10: lambda a, b, x: flag(z3.ULT(a, b)),
    0x11: lambda a, b, x: flag(z3.UGT(a, b)),
    0x12: lambda a, b, x: flag(a < b),
    0x13: lambda a, b, x: flag(a > b),
    0x14: lambda a, b, x: flag(a == b),
    0x16: lambda a, b, x: a & b,
    0x17: lambda a, b, x: a | b,
    0x18: lambda a, b, x: a ^ b,
    0x1A: lambda a, b, x: z3.If(z3.ULT(a, 32), z3.LShR(b, 8 * (31 - a)) & 0xFF, word(0)),
    0x1B: lambda a, b, x: b << a,
    0x1C: lambda a, b, x: z3.LShR(b, a),
    0x1D: lambda a, b, x: b >> a,
}


@dataclass
class State:
    pc: int
    stack: list
    memory: dict
    size: int
    storage: z3.ArrayRef
    transient: z3.ArrayRef
    returned: list
    logs: list
    writes: list
    conditions: list
    steps: int = 0

    def fork(self, pc, condition):
        return State(pc, self.stack[:], dict(self.memory), self.size, self.storage, self.transient,
                     self.returned, self.logs[:], self.writes[:], self.conditions + [condition], self.steps)

    def region(self, offset, length):
        """Concrete bounds of a memory access, growing memory to cover it."""
        at, count = concrete(offset), concrete(length)
        if count == 0:
            return 0, 0
        if at is None or count is None:
            raise Unsupported("symbolic memory bounds")
        if at + count > MEMORY_LIMIT:
            raise Unsupported("memory access beyond the modelled limit")
        self.size = max(self.size, (at + count + 31) // 32 * 32)
        return at, count

    def load(self, at, count):
        zero = z3.BitVecVal(0, 8)
        return [self.memory.get(at + i, zero) for i in range(count)]

    def store(self, at, data):
        for i, item in enumerate(data):
            self.memory[at + i] = item


def join(data):
    return z3.simplify(z3.Concat(*data))


def split(value):
    return [z3.simplify(z3.Extract(WORD - 1 - 8 * i, WORD - 8 - 8 * i, value)) for i in range(32)]


def destinations(code):
    found, pc = set(), 0
    while pc < len(code):
        op = code[pc]
        if op == 0x5B:
            found.add(pc)
        pc += op - 0x5E if 0x60 <= op <= 0x7F else 1  # skip push data
    return found


def explore(code, world, exact=False, max_steps=20_000, max_paths=512, branch_ms=2_000):
    """Return outcomes whose conditions together cover every input, or raise Unsupported.

    With `exact`, nonlinear operations are built as circuits instead of opaque terms.
    """
    opaque = None if exact else world.opaque
    targets = destinations(code)
    empty = z3.K(z3.BitVecSort(WORD), word(0))
    pending = [State(0, [], {}, 0, world.storage, empty, [], [], [], [])]
    outcomes = []
    solver = z3.Solver()
    solver.set("timeout", branch_ms)

    def possible(conditions):
        # `unknown` keeps the branch, which can only add work and never drops inputs.
        solver.push()
        solver.add(*world.facts, *conditions)
        answer = solver.check()
        solver.pop()
        return answer != z3.unsat

    def finish(state, ok, output=()):
        outcomes.append(Outcome(state.conditions, ok, list(output), state.storage if ok else world.storage,
                                state.logs if ok else [], state.writes if ok else [], state.steps))
        if len(outcomes) + len(pending) > max_paths:
            raise Unsupported(f"more than {max_paths} paths")

    while pending:
        s = pending.pop()
        while True:
            s.steps += 1
            if s.steps > max_steps:
                raise Unsupported(f"more than {max_steps} steps on one path")
            if s.pc >= len(code):
                finish(s, True)
                break
            op = code[s.pc]
            need = arity(op)
            if need is None:
                if op in UNMODELLED:
                    raise Unsupported(f"opcode 0x{op:02x}")
                finish(s, False)
                break
            if len(s.stack) < need[0] or len(s.stack) - need[0] + need[1] > 1024:
                finish(s, False)
                break
            pop = s.stack.pop
            push = lambda term: s.stack.append(z3.simplify(term))
            following = s.pc + 1
            if op in BINARY:
                a, b = pop(), pop()
                push(BINARY[op](a, b, opaque))
            elif 0x5F <= op <= 0x7F:
                count = op - 0x5F
                raw = code[following:following + count].ljust(count, b"\0")
                s.stack.append(word(int.from_bytes(raw, "big")))
                following += count
            elif 0x80 <= op <= 0x8F:
                s.stack.append(s.stack[-(op - 0x7F)])
            elif 0x90 <= op <= 0x9F:
                at = -(op - 0x8F) - 1
                s.stack[-1], s.stack[at] = s.stack[at], s.stack[-1]
            elif op in (0x08, 0x09):
                a, b, m = pop(), pop(), pop()
                push(modular("addmod" if op == 0x08 else "mulmod", a, b, m, opaque))
            elif op == 0x15:
                push(flag(pop() == 0))
            elif op == 0x19:
                push(~pop())
            elif op == 0x20:
                at, count = s.region(pop(), pop())
                push(world.keccak(s.load(at, count)))
            elif op == 0x30:
                push(word(CONTRACT))
            elif op == 0x33:
                push(z3.ZeroExt(96, world.caller))
            elif op == 0x34:
                push(world.value)
            elif op == 0x35:
                push(join(world.calldata(pop(), 32)))
            elif op == 0x36:
                push(world.size)
            elif op in (0x37, 0x39, 0x3E):
                to, source, length = pop(), pop(), pop()
                at, count = s.region(to, length)
                begin = concrete(source)
                if op == 0x37:
                    s.store(at, world.calldata(source, count) if count else [])
                elif op == 0x3E:
                    # No calls are modelled, so return data is always empty.
                    if begin is None or concrete(length) is None:
                        raise Unsupported("symbolic RETURNDATACOPY")
                    if begin + count > len(s.returned):
                        finish(s, False)
                        break
                elif count:
                    if begin is None:
                        raise Unsupported("symbolic CODECOPY")
                    raw = code[begin:begin + count].ljust(count, b"\0")
                    s.store(at, [z3.BitVecVal(b, 8) for b in raw])
            elif op == 0x38:
                push(word(len(code)))
            elif op == 0x3D:
                push(word(len(s.returned)))
            elif op == 0x42:
                push(z3.ZeroExt(192, world.time))
            elif op == 0x43:
                push(z3.ZeroExt(192, world.number))
            elif op == 0x50:
                pop()
            elif op == 0x51:
                at, count = s.region(pop(), word(32))
                push(join(s.load(at, count)))
            elif op in (0x52, 0x53):
                at, _ = s.region(pop(), word(32 if op == 0x52 else 1))
                data = split(pop())
                s.store(at, data if op == 0x52 else data[31:])
            elif op == 0x54:
                slot = pop()
                world.initial(slot)
                push(z3.Select(s.storage, slot))
            elif op == 0x55:
                slot, item = pop(), pop()
                world.initial(slot)
                s.storage = z3.simplify(z3.Store(s.storage, slot, item))
                s.writes.append(slot)
            elif op == 0x5C:
                push(z3.Select(s.transient, pop()))
            elif op == 0x5D:
                slot, item = pop(), pop()
                s.transient = z3.simplify(z3.Store(s.transient, slot, item))
            elif op == 0x5E:
                to, source, length = pop(), pop(), pop()
                begin, count = s.region(source, length)
                at, _ = s.region(to, length)
                s.store(at, s.load(begin, count))
            elif op in (0x56, 0x57):
                target = concrete(pop())
                if target is None:
                    raise Unsupported("symbolic jump target")
                taken = z3.simplify(pop() != 0) if op == 0x57 else z3.BoolVal(True)
                if z3.is_false(taken):
                    s.pc = following
                    continue
                if not z3.is_true(taken):
                    other = z3.simplify(z3.Not(taken))
                    if possible(s.conditions + [other]):
                        if possible(s.conditions + [taken]):
                            pending.append(s.fork(following, other))
                            s.conditions = s.conditions + [taken]
                        else:
                            s.pc = following
                            continue
                if target not in targets:
                    finish(s, False)
                    break
                following = target
            elif op == 0x58:
                push(word(s.pc))
            elif op == 0x59:
                push(word(s.size))
            elif op == 0x5B:
                pass
            elif 0xA0 <= op <= 0xA4:
                at, count = s.region(pop(), pop())
                topics = [pop() for _ in range(op - 0xA0)]
                s.logs.append((topics, s.load(at, count)))
            elif op == 0x00:
                finish(s, True)
                break
            elif op in (0xF3, 0xFD):
                at, count = s.region(pop(), pop())
                finish(s, op == 0xF3, s.load(at, count))
                break
            else:
                raise Unsupported(f"opcode 0x{op:02x}")
            s.pc = following
    return outcomes


UNMODELLED = {0x31, 0x32, 0x3A, 0x3B, 0x3C, 0x3F, 0x40, 0x41, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A,
              0x5A, 0xF0, 0xF1, 0xF2, 0xF4, 0xF5, 0xFA, 0xFF}


def arity(op):
    """(popped, pushed), or None when the opcode is undefined or not modelled."""
    if op in BINARY:
        return 2, 1
    if 0x5F <= op <= 0x7F:
        return 0, 1
    if 0x80 <= op <= 0x8F:
        return op - 0x7F, op - 0x7E
    if 0x90 <= op <= 0x9F:
        return op - 0x8E, op - 0x8E
    if 0xA0 <= op <= 0xA4:
        return op - 0x9E, 0
    return {0x00: (0, 0), 0x08: (3, 1), 0x09: (3, 1), 0x15: (1, 1), 0x19: (1, 1), 0x20: (2, 1), 0x30: (0, 1),
            0x33: (0, 1), 0x34: (0, 1), 0x35: (1, 1), 0x36: (0, 1), 0x37: (3, 0), 0x38: (0, 1), 0x39: (3, 0),
            0x3D: (0, 1), 0x3E: (3, 0), 0x42: (0, 1), 0x43: (0, 1), 0x50: (1, 0), 0x51: (1, 1), 0x52: (2, 0),
            0x53: (2, 0), 0x54: (1, 1), 0x55: (2, 0), 0x56: (1, 0), 0x57: (2, 0), 0x58: (0, 1), 0x59: (0, 1),
            0x5B: (0, 0), 0x5C: (1, 1), 0x5D: (2, 0), 0x5E: (3, 0), 0xF3: (2, 0), 0xFD: (2, 0)}.get(op)
