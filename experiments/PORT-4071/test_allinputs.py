"""Conformance of the symbolic semantics to the native engine, plus negative controls.

    SOLC_DIR=... ALLINPUTS_REPLAY=... python3 -m unittest -v test_allinputs
"""
import random
import unittest
import z3
import corpus
import symbolic
from allinputs import compare
from engine import Engine
from symbolic import BINARY, ConcreteWorld, Unsupported, World, concrete, explore, word

TOP = 1 << 255
EDGES = [0, 1, 2, 3, 7, 8, 31, 32, 255, 256, 257, (1 << 64) - 1, 1 << 128, TOP - 1, TOP, TOP + 1,
         symbolic.MASK - 1, symbolic.MASK]
RETURN_TOP = bytes.fromhex("5f5260205ff3")


def call(data=b"", storage=None, caller=0xCA11, value=0):
    return {"data": data, "caller": caller, "value": value, "time": 1000, "number": 77, "storage": storage or {}}


def predict(code, item, engine):
    """Run the symbolic semantics on one fixed call."""
    world = ConcreteWorld(item["data"], item["caller"], item["value"], item["time"], item["number"],
                          item["storage"], engine.keccak)
    (outcome,) = explore(code, world, exact=True)
    return outcome.ok, bytes(concrete(z3.simplify(b)) for b in outcome.output), outcome


def program(op, arity):
    loads = b"".join(b"\x61" + (32 * i).to_bytes(2, "big") + b"\x35" for i in reversed(range(arity)))
    return loads + bytes([op]) + RETURN_TOP


def specialise(term, data):
    """Substitute fixed calldata into a term that was built for all calldata."""
    array = z3.K(z3.BitVecSort(256), z3.BitVecVal(0, 8))
    for i, b in enumerate(data):
        array = z3.Store(array, word(i), z3.BitVecVal(b, 8))
    world = World()
    return z3.simplify(z3.substitute(term, (world.data, array), (world.size, word(len(data)))))


def encode_logs(outcome, value):
    entries = []
    for topics, data in outcome.logs:
        names = "+".join(f"{value(t):064x}" for t in topics)
        entries.append(f"{names}:{bytes(map(value, data)).hex()}")
    return ",".join(entries) or "-"


class Conformance(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.engine = Engine()

    @classmethod
    def tearDownClass(cls):
        cls.engine.__exit__()

    def check(self, code, item):
        ok, output, storage, logs = self.engine.run(code, item)
        got_ok, got, outcome = predict(code, item, self.engine)
        self.assertEqual((ok, output.hex()), (got_ok, got.hex()), f"code {code.hex()} data {item['data'].hex()}")
        self.assertEqual(logs, encode_logs(outcome, lambda x: concrete(z3.simplify(x))))
        for slot in set(storage) | {concrete(s) for s in outcome.writes}:
            value = concrete(z3.simplify(z3.Select(outcome.storage, word(slot))))
            self.assertEqual(storage.get(slot, 0), value, f"slot {slot:x}")

    def test_operators_on_edges(self):
        """Terms built once for all inputs, then specialised, must match the engine."""
        cases = 0
        for op in [*BINARY, 0x15, 0x19]:
            arity = 1 if op in (0x15, 0x19) else 2
            code = program(op, arity)
            if op != 0x0A:
                (outcome,) = explore(code, World(), exact=True)
                term = z3.Concat(*outcome.output)
            for a in EDGES:
                for b in EDGES if arity == 2 else [0]:
                    data = a.to_bytes(32, "big") + b.to_bytes(32, "big")
                    ok, output, _, _ = self.engine.run(code, call(data))
                    if op != 0x0A:
                        self.assertEqual(concrete(specialise(term, data)), int.from_bytes(output, "big"),
                                         f"op {op:02x} a={a:x} b={b:x}")
                    self.assertTrue(ok)
                    self.assertEqual(predict(code, call(data), self.engine)[1], output, f"op {op:02x} a={a:x} b={b:x}")
                    cases += 1
        print(f"{cases} operator cases", end=" ")

    def test_three_operand_arithmetic(self):
        few = [0, 1, 2, 5, TOP, symbolic.MASK - 1, symbolic.MASK]
        for op in (0x08, 0x09):
            (outcome,) = explore(program(op, 3), World(), exact=True)
            term = z3.Concat(*outcome.output)
            for a in few:
                for b in few:
                    for m in few:
                        data = b"".join(v.to_bytes(32, "big") for v in (a, b, m))
                        _, output, _, _ = self.engine.run(program(op, 3), call(data))
                        self.assertEqual(concrete(specialise(term, data)), int.from_bytes(output, "big"))

    def test_other_instructions(self):
        ret = RETURN_TOP.hex()
        programs = {
            "power by constant": "60055f350a" + ret, "power of two": "5f3560020a" + ret,
            "environment": "30331834184218431836183818" + ret, "pc and msize": "5b60015f52595801" + ret,
            "mstore8": "61abcd601f5360205ff3", "mcopy overlap": "5f355f5260206001600b5e60405ff3",
            "calldatacopy past end": "60406003600537604860 05f3".replace(" ", ""), "codecopy past end": "60406002600039604 05ff3".replace(" ", ""),
            "keccak": "5f355f5260205f20" + ret, "keccak empty": "5f5f20" + ret,
            "storage": "5f35600155600154600254016003556003545f5500", "transient": "600760015d60015c60025c01" + ret,
            "two ordered logs": "602a5f526001600260205fa25f5fa000",
            "log then revert": "60015f5560205fa060205ffd", "undefined opcode": "60015f550c", "underflow": "01",
            "bad jump": "600456", "jump into push": "6005565b605b", "taken branch": "5f35600657005b60015f5500",
            "return data": "3d" + ret, "return data out of range": "60015f5f3e", "calldata near wrap": "7f" + "ff" * 31 + "f035" + ret,
        }
        for name, text in programs.items():
            for data in (b"", bytes(range(1, 65)), b"\xff" * 33):
                with self.subTest(name, size=len(data)):
                    self.check(bytes.fromhex(text), call(data, {1: 5, 2: symbolic.MASK}))

    def test_paths_partition_inputs(self):
        """For random calls to real contracts, exactly one path applies and it matches the engine."""
        rng = random.Random(4071)
        checked = 0
        # Exercise the empty hash term, which has no packed input expression.
        empty_log = bytes.fromhex("6312345678505f5f205f5fa100")
        for name, _, old, new in [("empty hash log", True, empty_log, empty_log), *corpus.pairs()[:8]]:
            for code in (old, new):
                world = World()
                outcomes = explore(code, world)
                selectors = [code[i + 1:i + 5] for i in range(len(code)) if code[i] == 0x63]
                for _ in range(12):
                    words = [rng.choice([0, 1, 3, 4, 5, 25, 100, 101, 10000, 1 << 64, symbolic.MASK, rng.getrandbits(256)])
                             for _ in range(rng.randrange(6))]
                    data = rng.choice(selectors) + b"".join(w.to_bytes(32, "big") for w in words)
                    item = call(data, {0: rng.choice([0, 5]), 1: rng.choice([0, 500, symbolic.MASK])},
                                value=rng.choice([0, 0, 9]))
                    ok, output, storage, logs = self.engine.run(code, item)
                    fixed = [world.size == len(data), world.caller == item["caller"], world.value == item["value"],
                             world.time == item["time"], world.number == item["number"]]
                    fixed += [term == (data[at] if at < len(data) else 0) for at, term in world._bytes.items()]
                    array = z3.K(z3.BitVecSort(256), word(0))
                    for slot, value in item["storage"].items():
                        array = z3.Store(array, word(slot), word(value))
                    fixed.append(world.storage == array)
                    solver = z3.Solver()
                    solver.add(*fixed)
                    for _ in range(4):
                        if solver.check() != z3.sat:
                            break
                        model = solver.model()
                        for term, packed in world.hashes.values():
                            if packed is None:
                                solver.add(term == word(int(self.engine.keccak(b""), 16)))
                                continue
                            known = model.eval(packed, model_completion=True)
                            digest = self.engine.keccak(known.as_long().to_bytes(packed.size() // 8, "big"))
                            solver.add(term.decl()(known) == word(int(digest, 16)))
                    active = []
                    for outcome in outcomes:
                        solver.push()
                        terms = [*outcome.conditions, *outcome.output, outcome.storage]
                        for topics, payload in outcome.logs:
                            terms.extend(topics + payload)
                        solver.add(*outcome.conditions, *world.definitions(*terms))
                        if solver.check() == z3.sat:
                            active.append((outcome, solver.model()))
                        solver.pop()
                    self.assertEqual(len(active), 1, name)
                    outcome, model = active[0]
                    value = lambda term: model.eval(term, model_completion=True).as_long()
                    self.assertEqual((outcome.ok, bytes(map(value, outcome.output))), (ok, output), f"{name} {data.hex()}")
                    self.assertEqual(logs, encode_logs(outcome, value), name)
                    for slot in set(storage) | {value(s) for s in outcome.writes}:
                        self.assertEqual(value(z3.Select(outcome.storage, word(slot))), storage.get(slot, 0))
                    checked += 1
        print(f"{checked} contract calls", end=" ")

    def test_wrong_semantics_are_caught(self):
        """Negative control: a logical shift in place of SAR must fail conformance."""
        # Shifting -1 right by one preserves every bit under SAR but
        # clears the high bit under SHR. Check the control before mutating.
        code = program(0x1D, 2)
        item = call((1).to_bytes(32, "big") + bytes([0xff]) * 32)
        self.check(code, item)
        original = BINARY[0x1D]
        BINARY[0x1D] = BINARY[0x1C]
        try:
            with self.assertRaises(AssertionError):
                self.check(code, item)
        finally:
            BINARY[0x1D] = original


class Verdicts(unittest.TestCase):
    def setUp(self):
        self.engine = Engine()
        self.addCleanup(self.engine.__exit__)

    def test_logs_only_distinguish_committed_events(self):
        for tail, expected in [("00", "COUNTEREXAMPLE"), ("5f5ffd", "PROVED")]:
            left, right = (bytes.fromhex(f"60{topic:02x}5f5fa1" + tail) for topic in (1, 2))
            self.assertEqual(compare(left, right, self.engine).status, expected)

    def test_one_input_in_2_to_256(self):
        plain = bytes.fromhex("5f35" + RETURN_TOP.hex())
        secret = "11" * 32
        # Returns calldata, except for the one word whose triple plus one equals `secret`.
        hidden = bytes.fromhex(f"5f35600302600101" + f"7f{secret}14" + "5f3501" + RETURN_TOP.hex())
        verdict = compare(plain, hidden, self.engine)
        self.assertEqual(verdict.status, "COUNTEREXAMPLE")
        found = int.from_bytes(verdict.call["data"][:32].ljust(32, b"\0"), "big")
        self.assertEqual((found * 3 + 1) % (1 << 256), int(secret, 16))
        self.assertNotEqual(verdict.seen[0], verdict.seen[1])

    def test_unreproduced_difference_is_not_reported(self):
        """If the engine shows no difference, the solver's claim is withheld."""
        class Silent:
            def run(self, code, item):
                return True, b"", {}, "-"

            def keccak(self, data):
                return "00" * 32
        one, two = (bytes.fromhex(f"60{n:02x}" + RETURN_TOP.hex()) for n in (1, 2))
        self.assertEqual(compare(one, two, Silent()).status, "UNKNOWN")
        self.assertEqual(compare(one, two, self.engine).status, "COUNTEREXAMPLE")

    def test_undecidable_pairs_are_unknown(self):
        for name, _, old, new in corpus.limits():
            with self.subTest(name):
                self.assertEqual(compare(old, new, self.engine, 2_000).status, "UNKNOWN")

    def test_identical_unmodelled_code_is_not_proved_by_accident(self):
        gas = bytes.fromhex("5a" + RETURN_TOP.hex())
        self.assertEqual(compare(gas, gas, self.engine).status, "UNKNOWN")
        with self.assertRaises(Unsupported):
            explore(gas, World())


if __name__ == "__main__":
    unittest.main()
