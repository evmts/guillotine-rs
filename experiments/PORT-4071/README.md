# PORT-4071: answers for every input, checked on the real engine

`formal/` proves 43 facts about a model written by hand. It does not read the
contract, the Zig engine or the compiled library, so it cannot tell a developer
whether their contract is right, or notice when the engine is wrong.

This experiment answers a question developers do have: **I changed the compiler,
the optimizer or the source. Can any call now behave differently?**

```console
$ python3 allinputs.py old.hex new.hex
PROVED | COUNTEREXAMPLE (with a call you can replay) | UNKNOWN (with the reason)
```

Both bytecodes are explored for all calldata (up to 1 MiB), callers, values,
timestamps, block numbers and storage at once. A difference is reported only
after the shipped `GuillotineMiniEvm` shows it on a concrete call.

## Run

Needs Zig 0.17.1, Node, Python 3.11+ with `z3-solver`, and unpacked `solc` npm packages.

```sh
export ZIG=/path/to/zig SOLC_DIR=/path/to/solc-0.9.0 SOLC_OLD_DIR=/path/to/solc-0.8.30
cargo build --locked --release --manifest-path replay/Cargo.toml
python3 -m unittest -v test_allinputs      # conformance and negative controls
python3 bench.py --json results.json       # against dictionary fuzzing
python3 bench.py --set holdout
mkdir /tmp/mutant && ./engine_mutant.sh /tmp/mutant   # plant an engine fault
```

## How it works

1. `symbolic.py` runs each program once with solver variables as input, forking at
   undecided branches. Anything it cannot model exactly ends in UNKNOWN.
2. Multiplication, division and hashing start as arbitrary functions. A proof that
   holds for any function holds for the real one, and avoids 256-bit circuits.
3. Path pairs still open get the exact arithmetic definitions, easy pairs first.
4. A solver model becomes a call. Invented hash values are replaced by real Keccak
   values until the engine reproduces the difference, or the claim is dropped.

## What a PROVED verdict rests on

The semantics in `symbolic.py`, Z3 and enough gas. The semantics are tested against
the engine, not proved. Success, output, final storage and logs are compared. Gas is
not, and all failed calls with equal output count as equal. A failed native call and
a REVERT look alike through the adapter.

Not modelled: calls to other contracts, creation, `GAS`, balances, most block fields,
offsets that depend on input (so `bytes` and `string` arguments), and loops whose
bound is an unbounded input.

## Results

Linux x86-64, 4 shared cores, base `da37498460e31c92a0f1c2ccb9c192d0d76438ea`,
solc 0.9.0 and 0.8.30, 20 s solver limit per path pair, 3 fuzz seeds of 50,000 cases.

| Pairs | Prover | Fuzzing the engine |
|---|---|---|
| Main set, 17 behaviour changes | 17 found, 0.4 to 12 s | 13 on every seed, 15 on any seed |
| Main set, 17 equal pairs | 17 proved, 0.4 to 12 s | cannot prove |
| 4 equal pairs beyond its limits | 4 UNKNOWN, up to 22 s | cannot prove |
| Holdout, 9 behaviour changes | 7 found in 3 to 6 s, 2 UNKNOWN after 3 min | not run on 1; of 8: 2 on every seed, 3 on any |
| Holdout, 3 equal pairs | 3 proved, 8 to 10 s | cannot prove |

The prover was tuned on the main set. The holdout was written after freezing it and
run once. It first reported one wrong verdict, "clamp tie", which had been labelled
equal. The label was wrong: with `lo > hi` and `x == lo` the two versions differ.

`engine_mutant.sh` makes `SAR` of a negative number by 256 or more return 1.
`lake --dir formal build` and `cargo test --locked` both pass. The conformance test fails.

## Decision: EXPERIMENT

Keep the Lean package and its CI gate. This is not ready to replace anything: real
contracts call other contracts, which is UNKNOWN here. Adopt it as a shipped command
only if, on at least 30 deployed contracts compiled by two solc versions or settings:

- no wrong verdict, with every COUNTEREXAMPLE reproduced on the engine;
- at least 80% of functions end in PROVED or COUNTEREXAMPLE within 60 s;
- at least 20% of planted changes are missed by 10 minutes of fuzzing but found here.

One PROVED verdict contradicted by an engine run, or a decided share below 50% after
external calls and `bytes` arguments are modelled, rejects the approach.

The audit includes all three Rust files added by this draft. The conformance
suite compares ordered log topics and bytes, checks empty-input hashing in
path selection, and exercises both taken and untaken branches. Block number
and timestamp are limited to 64-bit inputs in the symbolic model.

## Apple silicon recheck

[The 12 escrow comparisons](holdout-m3-max.json) used the adapter at
`435cc187`, Rust 1.100, Zig 0.17.1, solc 0.9.0 and Z3 5.5.0 on a busy
M3 Max. To repeat the bounded run after building the replay executable, use

```sh
python3 bench.py --set holdout --timeout-ms 1000 --cases 500 --seeds 1 --json results.json
```

Seven of nine changed pairs had replayed counterexamples. Removing the settled
flag and swapping the credit keys both produced UNKNOWN. All three equivalent
pairs were proved within the stated model. None of the ten decisions was wrong.
The timeout applies to one solver query, so a comparison can take longer.
One 500-case fuzz seed found no changes. That small sample cannot establish
the proposed ten-minute fuzzing threshold.

Keep this checker experimental. These tests exercise a synthetic escrow
contract. The 30 deployed contracts, external calls and dynamic arguments
needed to assess general adoption remain untested.
