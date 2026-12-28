"""Original contracts, compiler settings and edits whose effect is known by construction."""
import json
import os
from pathlib import Path
import subprocess

HERE = Path(__file__).parent
META = {"bytecodeHash": "none", "appendCBOR": False}
PLAIN = {"optimizer": {"enabled": False}, "metadata": META}
TUNED = {"optimizer": {"enabled": True, "runs": 200}, "metadata": META}
VIA_IR = {**TUNED, "viaIR": True}

# contract, label, text to replace, replacement, whether behaviour is preserved
EDITS = [
    ("Counter", "range boundary", "by <= 100", "by < 100", False),
    ("Counter", "limit boundary", "next <= limit", "next < limit", False),
    ("Counter", "event field", "emit Bumped(msg.sender, next)", "emit Bumped(msg.sender, by)", False),
    ("Counter", "unchecked add", "uint256 next = count + by;", "uint256 next; unchecked { next = count + by; }", False),
    ("Counter", "reordered guard", 'require(by > 0 && by <= 100, "range");', 'require(by - 1 < 100 && by != 0, "range");', False),
    ("Counter", "wrapping range check", 'require(by > 0 && by <= 100, "range");',
     'unchecked { require(by - 1 < 100, "range"); }', True),
    ("Ledger", "balance boundary", "held >= amount", "held > amount", False),
    ("Ledger", "stale self-transfer", "balanceOf[msg.sender] = held - amount;\n        balanceOf[to] += amount;",
     "uint256 other = balanceOf[to];\n        balanceOf[msg.sender] = held - amount;\n        balanceOf[to] = other + amount;", False),
    ("Ledger", "unchecked credit", "balanceOf[to] += amount;", "unchecked { balanceOf[to] += amount; }", False),
    ("Ledger", "unchecked debit", "= held - amount;", "= _sub(held, amount);", True),
    ("Pricing", "bps boundary", "bps <= 10000", "bps < 10000", False),
    ("Pricing", "divide first", "amount * bps / 10000", "amount / 10000 * bps", False),
    ("Pricing", "unchecked fee", "return amount * bps / 10000;", "unchecked { return amount * bps / 10000; }", False),
    ("Pricing", "opening time", "block.timestamp >= opensAt", "block.timestamp > opensAt", False),
    ("Pricing", "minimum tie", "cost < 5 ?", "cost <= 5 ?", True),
    ("Pricing", "pack by adding", "(uint256(b) << 128) | c", "(uint256(b) << 128) + c", True),
    ("Pricing", "pack shift", "(uint256(b) << 128)", "(uint256(b) << 127)", False),
    ("Pricing", "naive average", "(a & b) + ((a ^ b) >> 1)", "(a + b) / 2", False),
    ("Pricing", "one bad pair", "return (a & b) + ((a ^ b) >> 1);",
     "return (a & b) + ((a ^ b) >> 1) + (a * 3 + b == 0x5eed0123456789abcdef5eed ? 1 : 0);", False),
    ("Batch", "loop bound", "i < count", "i <= count", False),
    ("Batch", "unsigned maximum", "values[i] > best", "uint256(values[i]) > uint256(best)", False),
    ("Batch", "swapped operands", "values[i] > best", "best < values[i]", True),
]
# Written after the prover was frozen and never used to tune it.
HOLDOUT = [
    ("Escrow", "deadline boundary", "block.timestamp > deal.deadline", "block.timestamp >= deal.deadline", False),
    ("Escrow", "shortest term", "duration >= 1 hours", "duration > 1 hours", False),
    ("Escrow", "settled flag dropped", "deal.settled = true;", "", False),
    ("Escrow", "swapped credit keys", "credit[seller][msg.sender] += paid;", "credit[msg.sender][seller] += paid;", False),
    ("Escrow", "paid from remainder", "deal.amount - paid;", "deal.amount * (1000 - share) / 1000;", False),
    ("Escrow", "share cap", "share <= 1000", "share <= 1001", False),
    ("Escrow", "clamp order", "x < lo ? lo : x > hi ? hi : x", "x > hi ? hi : x < lo ? lo : x", False),
    ("Escrow", "clamp tie", "x < lo ? lo", "x <= lo ? lo", False),
    ("Escrow", "error data", "revert Late(deal.deadline)", "revert Late(uint64(block.timestamp))", False),
    ("Escrow", "nonzero test", "msg.value != 0", "msg.value > 0", True),
]
# Equal programs outside what the prover decides. The honest answer is UNKNOWN.
LIMITS = [
    ("symbolic division", "function f(uint256 a, uint256 c) external pure returns (uint256) { unchecked { return %s; } }",
     "a / c", "(a - a % c) / c"),
    ("dynamic bytes", "function f(bytes calldata b) external pure returns (%s) { return keccak256(b); }", "bytes32", "bytes32 h"),
    ("external call", "function f(address a) external returns (%s) { (bool ok,) = a.call(''); return ok; }", "bool", "bool h"),
    ("unbounded loop", "function f(uint256 n) external pure returns (uint256 s) { unchecked { for (uint256 i = 0; i < n; i++) s += %s; } }", "i", "i | 0"),
]
HELPER = """
    function _sub(uint256 a, uint256 b) private pure returns (uint256) { unchecked { return a - b; } }
}
"""


def source(name):
    return (HERE / "contracts" / f"{name}.sol").read_text()


def edited(name, before, after):
    text = source(name)
    if text.count(before) != 1:
        raise ValueError(f"edit does not match {name} once: {before}")
    text = text.replace(before, after)
    return text.rstrip()[:-1] + HELPER if "_sub(" in after else text


def compile_all(jobs, package=None):
    env = {**os.environ, "SOLC_DIR": package or os.environ["SOLC_DIR"]}
    payload = json.dumps([{"source": s, "settings": o} for s, o in jobs])
    done = subprocess.run(["node", str(HERE / "compile.cjs")], input=payload, capture_output=True, text=True, env=env)
    if done.returncode:
        raise RuntimeError(done.stderr[:2000])
    return [bytes.fromhex(code) for code in json.loads(done.stdout)]


def pairs():
    """(name, same behaviour?, old bytecode, new bytecode)"""
    names, jobs = [], []
    for name in ("Counter", "Ledger", "Pricing", "Batch"):
        for label, options in (("optimizer", TUNED), ("via-IR", VIA_IR)):
            names.append((f"{name}: {label}", True))
            jobs += [(source(name), PLAIN), (source(name), options)]
    for name, label, before, after, same in EDITS:
        names.append((f"{name}: {label}", same))
        jobs += [(source(name), PLAIN), (edited(name, before, after), TUNED)]
    codes = compile_all(jobs)
    result = [(*names[i], codes[2 * i], codes[2 * i + 1]) for i in range(len(names))]
    older = os.environ.get("SOLC_OLD_DIR")
    if older:
        contracts = ("Counter", "Ledger", "Pricing", "Batch")
        tuned = [(source(name), TUNED) for name in contracts]
        upgrade = zip(contracts, compile_all(tuned, older), compile_all(tuned))
        result += [(f"{name}: compiler upgrade", True, old, new) for name, old, new in upgrade]
    return result


def holdout():
    names = [("Escrow: optimizer", True), ("Escrow: via-IR", True)]
    jobs = [(source("Escrow"), PLAIN), (source("Escrow"), TUNED), (source("Escrow"), PLAIN), (source("Escrow"), VIA_IR)]
    for name, label, before, after, same in HOLDOUT:
        names.append((f"{name}: {label}", same))
        jobs += [(source(name), PLAIN), (edited(name, before, after), TUNED)]
    codes = compile_all(jobs)
    return [(*names[i], codes[2 * i], codes[2 * i + 1]) for i in range(len(names))]


def limits():
    wrap = "pragma solidity >=0.8.0;\ncontract Limit { %s }\n"
    jobs = [(wrap % (body % text), TUNED) for _, body, old, new in LIMITS for text in (old, new)]
    codes = compile_all(jobs)
    return [(LIMITS[i][0], True, codes[2 * i], codes[2 * i + 1]) for i in range(len(LIMITS))]
