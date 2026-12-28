# AGENTS.md — `evmts/guillotine-rs`

Guidelines for maintainers and coding agents working on `guillotine-rs`, the REVM 30-compatible Rust adapter backed by vendored Zig `guillotine-mini` and `voltaire` primitives via C FFI.

## Version Control

- Use Jujutsu (`jj`) for all local version-control workflows (`jj status`, `jj diff`, `jj describe`, `jj git fetch`, `jj git push`).
- Keep changes atomic and rebased cleanly on `main@origin`.

## Toolchains

- **Rust:** `1.91+` MSRV (CI pins `1.96.1`, with `rustfmt` and `clippy`).
- **Zig:** exact `0.17.1` (required by `build.rs`; put on `PATH` or set `ZIG=/path/to/zig`).
- **Lean 4:** `v4.35.0` (`formal/lean-toolchain`) for formal verification (`lake --dir formal build`).
- **Node.js:** `20+` for `.smithers/scripts/check-ffi-parity.mjs`.

## Repository Layout

- `src/guillotine_mini/ffi.rs` — Rust `extern "C"` declarations for the native C ABI. Must stay strictly synchronized with `vendor/guillotine-mini/root_c.zig` (enforced by `node .smithers/scripts/check-ffi-parity.mjs`).
- `src/guillotine_mini/evm.rs` — `GuillotineMiniEvm<CTX>` adapter implementing REVM context mapping, `evm_reset` isolation, EIP-2930/EIP-4844 forwarding, lazy database callbacks, and `ResultAndState` extraction.
- `src/guillotine_mini/authorization.rs` — EIP-7702 authorization processing and the `Overlay` database view that execution reads.
- `src/guillotine_mini/database_bridge.rs` — Eager pre-state sync helpers (`sync_account_to_ffi`, `sync_storage_to_ffi`, `sync_storage_slots_to_ffi`) and lazy `StorageLoader` / `AccountLoader` C ABI callbacks.
- `src/guillotine_mini/error.rs` — `EvmAdapterError<DbErr>` error taxonomy (`Db` vs `Ffi`).
- `src/guillotine_mini/types.rs` — Zero-copy / fixed-width conversions between REVM/alloy primitives and C ABI byte arrays.
- `src/native_keccak.rs` — Exported `keccak256` / `keccak256_batch` / `keccak256_output_size` C ABI symbols linked by Zig.
- `src/native_precompile.rs` — Exported `guillotine_rs_precompile_run` / `guillotine_rs_precompile_output` symbols. Zig decides which precompiles are active and REVM's library executes them.
- `vendor/` — Pinned Zig sources (`guillotine-mini`, `primitives`, `c-kzg` headers matching `c-kzg = "=2.1.8"`). See [vendor/README.md](vendor/README.md).
- `formal/` — Lean 4 formal specification (`GuillotineRsFormal.lean`) with zero `sorry` and zero custom axioms.
- `benches/` — `evm_bench.rs` (multi-workload latency/throughput benchmark with warmup and p50/p95/p99) and `transaction.rs`.
- `tests/` — Unit/integration/REVM-differential suites (`e2e.rs`, `revm_compat.rs`, `wrapper_test.rs`, `minimal_test.rs`), seeded contract programs compared with REVM (`random_programs.rs`), `proptest` invariants (`properties.rs`), and deterministic adversarial FFI fuzzer (`fuzz_ffi.rs`).

## Engineering Rules

1. **C ABI Parity:** Never add, remove, or change the arity or signature of an `extern "C"` function in `src/guillotine_mini/ffi.rs` without updating `vendor/guillotine-mini/root_c.zig` and passing `node .smithers/scripts/check-ffi-parity.mjs`.
2. **Crates.io Release Discipline:** Keep `Cargo.toml` runtime `[dependencies]` minimal and `Cargo.lock` clean (zero yanked crates). Every change must keep `scripts/test-package.sh` and `cargo publish --locked --dry-run` green.
3. **FFI Memory & Reset Safety:**
   - Every `transact()` must invoke `evm_reset(self.handle)` before seeding state, clearing prior result, EIP-2930 access lists, EIP-4844 blob hashes, native storage/accounts, and loader callbacks.
   - All native buffer updates in `root_c.zig` must follow allocate-before-free so OOM never leaves dangling pointers.
   - Never leave a live `StorageLoader` / `AccountLoader` pointer registered past the stack frame of `transact()`.
4. **Formal Verification Hygiene:** Keep `formal/GuillotineRsFormal.lean` building under `lake --dir formal build` with `-DwarningAsError=true`, **0 `sorry`**, and **0 custom axioms**.
5. **Docs & Links:** Keep `README.md`, `docs/architecture.md`, `PUBLISHING.md`, `SECURITY.md`, `CLAUDE.md`, and `vendor/README.md` accurate with zero broken relative links.

## Required Verification Before Pushing

```sh
node .smithers/scripts/check-ffi-parity.mjs
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
PROPTEST_CASES=1024 cargo test --locked
cargo test --locked --test fuzz_ffi
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps
scripts/test-package.sh
cargo publish --locked --dry-run
BENCH_ITERS=200 cargo bench --locked --bench evm_bench
cargo bench --locked --bench transaction
lake --dir formal build
```
