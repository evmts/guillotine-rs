#!/usr/bin/env python3
"""Do two contracts behave the same for every possible call?

    python3 allinputs.py OLD.hex NEW.hex

PROVED          no calldata, caller, value, time, block number or storage tells them apart
COUNTEREXAMPLE  a concrete call that does, already reproduced on the native engine
UNKNOWN         neither was established, with the reason

Compared: success, return or revert data, final storage and logs. Not compared: gas.
"""
import argparse
from dataclasses import dataclass
from pathlib import Path
import sys
import time
import z3
from engine import Engine
from symbolic import Unsupported, World, explore, word


@dataclass
class Verdict:
    status: str
    seconds: float
    detail: str = ""
    call: dict | None = None
    seen: tuple = ()
    paths: tuple = ()


def differs(a, b, probe):
    """A formula true exactly when two finished paths are distinguishable."""
    if a.ok != b.ok or len(a.output) != len(b.output) or len(a.logs) != len(b.logs):
        return z3.BoolVal(True)
    clauses = [x != y for x, y in zip(a.output, b.output)]
    for (topics, data), (topics2, data2) in zip(a.logs, b.logs):
        if len(topics) != len(topics2) or len(data) != len(data2):
            return z3.BoolVal(True)
        clauses += [x != y for x, y in zip(topics + data, topics2 + data2)]
    if not a.storage.eq(b.storage):
        clauses.append(z3.Select(a.storage, probe) != z3.Select(b.storage, probe))
    return z3.simplify(z3.Or(*clauses))


def read_call(model, world, probe):
    """Turn a model into a call. Storage lists every slot either program touched."""
    value = lambda term: model.eval(term, model_completion=True).as_long()
    size = min(value(world.size), world.max_calldata)
    data = bytearray(size)
    for at, term in world._bytes.items():
        if at < size:
            data[at] = value(term)
    slots = [value(slot) for slot in world.slots.values()] + [value(probe)]
    storage = {slot: value(z3.Select(world.storage, word(slot))) for slot in slots}
    return {"data": bytes(data), "caller": value(world.caller), "value": value(world.value),
            "time": value(world.time), "number": value(world.number), "storage": storage}


def plausible(world):
    """Real hashes do not collide or land on small slots. Used only to search, never to prove."""
    terms = [(term, packed) for term, packed in world.hashes.values() if packed is not None]
    facts = [z3.UGT(term, 1 << 128) for term, _ in terms]
    for i, (term, packed) in enumerate(terms):
        for other, packed2 in terms[:i]:
            if packed.size() == packed2.size():
                facts.append(z3.Implies(packed != packed2, term != other))
            else:
                facts.append(term != other)
    return facts


def confirm(solver, world, probe, codes, engine, rounds=12):
    """Replace invented hash values by real ones until the engine shows the difference."""
    model = solver.model()
    solver.push()
    try:
        if world.hashes:
            solver.add(*plausible(world))
            if solver.check() != z3.sat:
                return None
            model = solver.model()
        for attempt in range(rounds):
            call = read_call(model, world, probe)
            seen = [engine.run(code, call) for code in codes]
            if seen[0] != seen[1]:
                return shorten(call, seen, codes, engine)
            if not world.hashes:
                return None
            if attempt == 0:
                fixed = [world.caller, world.size, *world._bytes.values()]
                solver.add(*[term == model.eval(term, model_completion=True) for term in fixed])
            for term, packed in world.hashes.values():
                if packed is None:
                    solver.add(term == word(int(engine.keccak(b""), 16)))
                    continue
                known = model.eval(packed, model_completion=True)
                raw = known.as_long().to_bytes(packed.size() // 8, "big")
                solver.add(term.decl()(known) == word(int(engine.keccak(raw), 16)))
            if solver.check() != z3.sat:
                return None
            model = solver.model()
        return None
    finally:
        solver.pop()


def shorten(call, seen, codes, engine):
    """Keep the shortest prefix of whole arguments that still shows a difference."""
    for size in range(4, len(call["data"]), 32):
        smaller = {**call, "data": call["data"][:size]}
        result = [engine.run(code, smaller) for code in codes]
        if result[0] != result[1]:
            return smaller, result
    return call, seen


def decide(codes, engine, timeout_ms):
    world = World()
    left, right = (explore(code, world) for code in codes)
    paths = (len(left), len(right))
    probe = z3.BitVec("probe", 256)
    pairs = [(a, b, differs(a, b, probe)) for a in left for b in right]
    pairs = [pair for pair in pairs if not z3.is_false(pair[2])]
    solver, detail = z3.Solver(), ""
    # Opaque arithmetic settles most pairs. Exact definitions follow for the rest,
    # easy ones first so that a hard pair does not delay a difference elsewhere.
    for exact, budget in ((False, timeout_ms), (True, min(1_000, timeout_ms)), (True, timeout_ms)):
        solver.set("timeout", budget)
        open_pairs = []
        for a, b, different in pairs:
            formulas = [*a.conditions, *b.conditions, different]
            solver.push()
            solver.add(*world.facts, *formulas)
            if exact:
                solver.add(*world.definitions(*formulas))
            answer = solver.check()
            if answer == z3.sat:
                found = confirm(solver, world, probe, codes, engine)
                if found:
                    return "COUNTEREXAMPLE", "", found, paths
                detail = "a candidate difference did not reproduce on the engine"
            elif answer == z3.unknown:
                detail = f"solver: {solver.reason_unknown()}"
            solver.pop()
            if answer != z3.unsat:
                open_pairs.append((a, b, different))
        pairs = open_pairs
        if not pairs:
            return "PROVED", "", None, paths
    return "UNKNOWN", detail, None, paths


def compare(old, new, engine, timeout_ms=20_000):
    start = time.perf_counter()
    try:
        status, detail, found, paths = decide((old, new), engine, timeout_ms)
    except Unsupported as error:
        status, detail, found, paths = "UNKNOWN", str(error), None, ()
    call, seen = found or (None, ())
    return Verdict(status, time.perf_counter() - start, detail, call, tuple(seen), paths)


def describe(verdict):
    lines = [f"{verdict.status}  {verdict.seconds:.2f}s  {verdict.detail}".rstrip()]
    if verdict.call:
        call = verdict.call
        lines.append(f"  calldata 0x{call['data'].hex()}")
        lines.append(f"  caller 0x{call['caller']:040x} value {call['value']} time {call['time']} block {call['number']}")
        lines += [f"  storage[0x{k:x}] = 0x{v:x}" for k, v in call["storage"].items() if v]
        for name, (ok, output, storage, logs) in zip(("old", "new"), verdict.seen):
            slots = {hex(k): hex(v) for k, v in storage.items()}
            lines.append(f"  {name}: {'success' if ok else 'revert'} output 0x{output.hex()} storage {slots} logs {logs}")
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("old", type=Path)
    parser.add_argument("new", type=Path)
    parser.add_argument("--timeout-ms", type=int, default=20_000, help="solver limit per path pair")
    args = parser.parse_args()
    codes = [bytes.fromhex(p.read_text().strip().removeprefix("0x")) for p in (args.old, args.new)]
    with Engine() as engine:
        verdict = compare(*codes, engine, args.timeout_ms)
    print(describe(verdict))
    return {"PROVED": 0, "COUNTEREXAMPLE": 1, "UNKNOWN": 2}[verdict.status]


if __name__ == "__main__":
    sys.exit(main())
