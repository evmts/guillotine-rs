"""Check complete file spans, satisfiable premises and unsatisfiable violations."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

here = Path(__file__).resolve().parent
parser = argparse.ArgumentParser()
parser.add_argument("--check", action="store_true", help="check source and proof pins only")
args = parser.parse_args()
sources = ["src/native_keccak.rs", "src/guillotine_mini/evm.rs",
           "src/guillotine_mini/ffi.rs", "src/guillotine_mini/types.rs"]
proofs = sorted((here / "proofs").glob("*.smt2"))
if {p.stem for p in proofs} != {"topic", "gas", "batch"}:
    raise SystemExit("unexpected proof inventory")
root = here.parents[1]
paths = [root / s for s in sources] + proofs
actual = {str(p.relative_to(root)): hashlib.sha256(p.read_bytes()).hexdigest() for p in paths}
if json.loads((here / "model_pins.json").read_text()) != actual:
    raise SystemExit("model drift: review production spans and proofs")
print(f"{len(sources)} source pins, {len(proofs)} proof pins")
if not args.check:
    for p in proofs:
        result = subprocess.run(["z3", "-smt2", p], capture_output=True,
                                text=True, timeout=20, check=True)
        if result.stderr or result.stdout.split() != ["sat", "unsat"]:
            raise SystemExit(f"{p}: {result.stdout} {result.stderr}")
        print(p.stem, "sat / unsat")
