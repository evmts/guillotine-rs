#!/usr/bin/env python3
"""Same contract pairs through both methods: differential fuzzing of the engine, and the prover.

    python3 bench.py --cases 50000 --seeds 3 --json results.json
"""
import argparse
import json
import statistics
import corpus
from allinputs import compare, describe
from engine import Engine


SETS = {"main": lambda: corpus.pairs() + corpus.limits(), "holdout": corpus.holdout}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--cases", type=int, default=50_000)
    parser.add_argument("--seeds", type=int, default=3)
    parser.add_argument("--timeout-ms", type=int, default=20_000)
    parser.add_argument("--set", choices=SETS, default="main")
    parser.add_argument("--json")
    args = parser.parse_args()
    rows = []
    print(f"{'pair':34} {'truth':5} {'prover':15} {'s':>6}  fuzz found/seeds  cases to find   s")
    with Engine() as engine:
        for name, same, old, new in SETS[args.set]():
            verdict = compare(old, new, engine, args.timeout_ms)
            # On equal pairs fuzzing can only run out of budget, so its time is not spent.
            seeds = [] if same else range(1, args.seeds + 1)
            runs = [engine.fuzz(old, new, args.cases, seed) for seed in seeds]
            hits = [count for found, count, _ in runs if found]
            row = {"pair": name, "same": same, "prover": verdict.status, "prover_s": round(verdict.seconds, 3),
                   "detail": verdict.detail, "fuzz_found": len(hits), "fuzz_seeds": len(runs), "fuzz_cases": hits,
                   "fuzz_s": round(sum(r[2] for r in runs), 3), "example": describe(verdict) if verdict.call else ""}
            rows.append(row)
            middle = int(statistics.median(hits)) if hits else "-"
            print(f"{name:34} {'same' if same else 'diff':5} {verdict.status:15} {verdict.seconds:6.2f}  "
                  f"{len(hits):>5}/{len(runs)}  {middle:>13}  {row['fuzz_s']:6.1f}  {verdict.detail}", flush=True)
    same = [r for r in rows if r["same"]]
    diff = [r for r in rows if not r["same"]]
    count = lambda group, status: sum(r["prover"] == status for r in group)
    wrong = count(same, "COUNTEREXAMPLE") + count(diff, "PROVED")
    print(f"different pairs: prover {count(diff, 'COUNTEREXAMPLE')}/{len(diff)}, "
          f"fuzzing {sum(r['fuzz_found'] == r['fuzz_seeds'] for r in diff)}/{len(diff)} on every seed, "
          f"{sum(r['fuzz_found'] > 0 for r in diff)}/{len(diff)} on any seed")
    print(f"equal pairs: prover proved {count(same, 'PROVED')}/{len(same)}; fuzzing cannot prove equality")
    print(f"wrong verdicts: {wrong}")
    if args.json:
        with open(args.json, "w") as out:
            json.dump(rows, out, indent=1)
    return 1 if wrong else 0


if __name__ == "__main__":
    raise SystemExit(main())
