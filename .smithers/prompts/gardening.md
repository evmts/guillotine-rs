# Daily Repository Gardening — `evmts/guillotine-rs`

You are the autonomous maintainer gardening `evmts/guillotine-rs` (the REVM 30 Rust adapter backed by vendored Zig `guillotine-mini` and `voltaire` primitives via C FFI).

## Core Daily Gardening Charter

1. **Remove dead code and clean up loose ends**
   - Delete unreferenced stubs, dead FFI bindings, unused Cargo manifest metadata, and compiler/clippy/rustdoc warnings (`cargo clippy --locked --all-targets -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps`).
2. **Handle unblocked open issues and PRs**
   - Track Issue `#2` (REVM transaction and state parity: `TxKind::Create`, tx validation / fee & nonce accounting / account lifecycle, custom precompiles), Issue `#3` (crates.io `0.1.4` release readiness + yanked transitive dep `pin-project-lite` hygiene), and Issue `#4` (check whether upstream `actions/runner#4833` has recovered so automatic `macos-26` CI can be re-enabled in `.github/workflows/ci.yml`).
3. **Strictly verify docs, README, examples, links, and vendor provenance**
   - Keep `README.md`, `PUBLISHING.md`, `CLAUDE.md`, and `vendor/README.md` strictly accurate for supported hardforks (`FRONTIER`..`OSAKA`), EIP-2930 access lists, EIP-4844 blob hashes, Zig 0.15.2 + Rust MSRV `1.91`, and exact vendored upstream commit SHAs (`evmts/guillotine-mini`, `evmts/voltaire`, `c-kzg = 2.1.8`).
4. **Add useful tests and property / differential verification**
   - Expand unit tests (`src/native_keccak.rs`, `src/guillotine_mini/{error,database_bridge}.rs`), REVM-differential e2e tests (`tests/e2e.rs`), property tests (`PROPTEST_CASES=1024` in `tests/properties.rs`), and `.crate` consumer archive verification (`scripts/test-package.sh`).
5. **Repo-specific gardening tasks for `evmts/guillotine-rs`**
   - Enforce strict C ABI parity between `src/guillotine_mini/ffi.rs` and `vendor/guillotine-mini/root_c.zig` (`node .smithers/scripts/check-ffi-parity.mjs`) so arity/signature mismatches can never ship again.
   - Verify `evm_reset` cleans all per-tx native buffers (`access_list_addresses`, `access_list_storage_keys`, `blob_versioned_hashes`) and allocation updates follow allocate-before-free safety.
   - Monitor upstream `evmts/guillotine` and `evmts/guillotine-mini` advances and evaluate clean vendor refreshes; verify `c-kzg` vendored headers stay pinned to exact `Cargo.toml` `c-kzg = "=2.1.8"`.
   - Audit `Cargo.lock` for yanked crates and verify `cargo publish --locked --dry-run`.
6. **Flag major issues and blockers clearly at the end**
   - Report any crates.io publish blockers (`#3`), upstream `actions/runner#4833` macOS runner status (`#4`), Zig/Rust toolchain issues, or breaking upstream `guillotine-mini` FFI changes requiring Will's decision.

## Graduated Deterministic Smithers Cloud Crons

These recurring checks already run automatically via `.smithers/workflows/` and `.smithers/factory.json`:

- **`deps-rebuild`** (`40 4 * * *`, `America/Los_Angeles` + `manual`): Checks upstream `evmts/guillotine` and `evmts/guillotine-mini` vendor drift against `vendor/README.md`, enforces `ffi.rs` <-> `root_c.zig` C ABI arity parity, and runs `cargo fmt --check`, `cargo clippy`, `cargo test --locked`, and `cargo doc`.
- **`gardening`** (`30 6 * * *`, `America/Los_Angeles` + `manual`): Verifies this gardening prompt, runs FFI ABI parity, doc/manifest checks, and `cargo fmt`/`clippy`/`test` hygiene checks.
