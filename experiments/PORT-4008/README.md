# PORT-4008: what-if sweeps

**Decision: EXPERIMENT.** Do not switch `guillotine-rs` to this engine.

## The job

People who embed an EVM often ask one contract the same question thousands of times
against one frozen state: find the best trade size, fuzz a function, simulate a set of
candidate transactions. `GuillotineMiniEvm::transact` answers one question per call and
rebuilds its whole engine in between.

## Designs compared

1. **Today:** `GuillotineMiniEvm`, one handle reused for the whole sweep.
2. **Best improvement on the current stack:** `tune_current_stack.py` patches a disposable
   copy: libc allocator instead of the debug allocator, the arena kept across `evm_reset`,
   and flat memory instead of a hash map entry per byte. `--fast` adds ReleaseFast, which
   also removes Zig's runtime safety checks.
3. **Different architecture:** `Sweep` (this crate) compiles the bytecode once into register
   blocks, with no PUSH, DUP, SWAP or POP left, then advances 64 transactions per block.
   Lanes split at branches and merge again when they meet.

REVM 30 is the oracle and the baseline that matters, because a user can already pick it.

## Run

From this directory, with Zig 0.17.1 in `ZIG` or on `PATH`:

```sh
cargo test --release                              # differential tests against REVM
PROGRAMS=60000 cargo test --release random -- --nocapture
cargo run --release --bin bench -- 2048 7         # cases, rounds, optional workload name
cargo run --release --example demo                # best trade size out of 100,000
```

For design 2, copy the repository, run `tune_current_stack.py <copy>` and run the same
benchmark from the copy.

## Results

Microseconds per transaction on one thread, 2,048 cases (256 for `storage-sprawl`), median
of 7 rounds. A range covers separate benchmark runs: two for *Today*, four for *REVM* and
*Sweep*. The machine was shared, so treat differences below about 1.3x as noise.

| Workload | Today | Tuned, safe | Tuned, fast | REVM | Sweep | Sweep vs REVM |
|---|---:|---:|---:|---:|---:|---:|
| token-transfer | 84-87 | 14.2 | 11.8 | 2.0-4.6 | 1.9-4.2 | 1.0x-1.1x |
| route-quote | 80-86 | 14.7 | 10.3 | 2.7-3.8 | 0.8-1.2 | 2.7x-3.2x |
| compound-256 | 113-119 | 53 | 68 | 18.3-26 | 2.9-4.8 | 5.4x-6.5x |
| uneven-loops (adverse) | 102-150 | 59 | 58 | 17.9-25 | 5.0-8.2 | 3.1x-3.6x |
| maze (adverse) | 92-103 | 38 | 28 | 16.8-18.4 | 8.1-11.3 | 1.6x-2.1x |
| storage-sprawl (adverse) | 373-554 | 292 | 301 | 49-71 | 42-90 | 0.8x-1.2x |
| failures (adverse) | 70-75 | 11.1 | 5.2 | 1.4-2.1 | 0.9-1.8 | 1.2x-1.6x |
| external-call (adverse) | 86-92 | 14.5 | 3.7 | 1.1-1.7 | 1.6-2.4 | 0.6x-0.7x |
| single (adverse) | 102-138 | 26 | 10.4 | 5.2-8.4 | 5.0-8.1 | 1.0x-1.1x |

- **Correctness:** no result differs from REVM in status, gas, output, logs or storage writes,
  on these workloads or on 3,015,936 cases over 60,000 random programs (1,984,233 of them
  successful). REVM itself answered 73,241 of the random cases as the fallback. Five
  deliberately broken engines all fail the tests.
- **Today's adapter** is also correct on these workloads. It reports exceptional halts as
  reverts, as documented.
- **Where the sweep wins:** arithmetic and shared reads. `token-transfer` gains little or nothing,
  because about half of its instructions are Keccak, which both engines take from the same
  library.
- **Where it loses:** `external-call` always falls back to REVM and pays for the detour.
  `storage-sprawl` is a tie at best.
- **The tuned engine** never beats REVM either.

## Limits

- Cancun rules, one target contract, and no sender fees. CALL, CREATE, BALANCE, EXTCODE*,
  BLOCKHASH, SELFDESTRUCT, value transfer and a non-zero gas price go to REVM.
- `Outcome` holds the target's storage writes. It has no halt reason, balance or nonce changes.
- The contracts are small and hand-written. No compiled mainnet contract has been measured.
- Everything was measured on one shared x86-64 machine with AVX2. Other targets are unmeasured.

- This directory is scratch work. In the repository, `scripts/check-memory-audit.py` reports
  drift for its Rust files until a maintainer reviews and pins them.

## Threshold

Switch only if, on one thread and with zero mismatches, the lockstep engine:

- is at least 5x faster than REVM on `token-transfer`, `route-quote` and a workload with
  nested calls that it runs itself, and
- is never slower than 0.9x REVM on an adverse workload.

Drop the experiment if native CALL support leaves `route-quote` below 2x REVM.
