# Security Policy

## Supported Versions

Security fixes are applied to the `main` branch and published in the latest `0.1.x` release on [crates.io](https://crates.io/crates/guillotine-rs).

| Version | Supported |
| --- | --- |
| `0.1.4` / `main` | Yes |
| `< 0.1.4` | Upgrade to latest |

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues.

Report suspected vulnerabilities privately via one of the following channels:

1. **GitHub Security Advisories:** Open a private advisory at `https://github.com/evmts/guillotine-rs/security/advisories/new`.
2. **Direct Maintainer Contact:** Contact the EVMts maintainers with a clear description, affected version/commit, minimal reproduction (Rust test case or bytecode/calldata vector), and impact assessment.

We aim to acknowledge reports within 48 hours and provide a remediation plan or status update within 5 business days.

## Security Scope & Threat Model

`guillotine-rs` bridges untrusted EVM bytecode, calldata, access lists, and precompile inputs across a Rust <-> Zig <-> C FFI boundary:

- **In Scope:**
  - Memory safety violations (use-after-free, buffer overflows, out-of-bounds reads/writes, null-pointer dereferences, leaks across `evm_reset` / `evm_destroy`) at the Rust/Zig C ABI boundary (`src/guillotine_mini/ffi.rs`, `src/guillotine_mini/database_bridge.rs`, `src/native_keccak.rs`, `src/native_precompile.rs`, `vendor/guillotine-mini/root_c.zig`).
  - Cross-transaction state leakage across `evm_reset` (storage slots, EIP-2930 warm/cold access lists, EIP-4844 blob hashes, logs, gas refunds, or dangling loader callbacks).
  - Consensus or execution divergence against REVM / Ethereum execution specs within the adapter's documented call-execution scope.
  - Cryptographic bugs in linked precompiles (`keccak-asm`, `revm-precompile`, `c-kzg`, `blst`) or header drift between `vendor/c-kzg/include` and `Cargo.toml` (`c-kzg = "=2.1.8"`).
- **Out of Scope / Known Limitations:**
  - Full Ethereum transaction validation, fee/nonce/coinbase accounting, and top-level `CREATE` parity (explicitly documented as out-of-adapter scope and tracked in [#2](https://github.com/evmts/guillotine-rs/issues/2)).
  - Supply-chain compromise of the local Zig/Rust compiler toolchain.

## Defense-in-Depth Verification

`guillotine-rs` defends the FFI boundary with layered verification:

1. **Static C ABI Arity Parity:** `node .smithers/scripts/check-ffi-parity.mjs` verifies all Rust `extern "C"` declarations match `vendor/guillotine-mini/root_c.zig` exports.
2. **Formal Verification:** `formal/GuillotineRsFormal.lean` (Lean 4, 0 `sorry`, 0 custom axioms) proves FFI error-code bijections, `evm_reset` state-isolation non-interference, and EIP-2930/EIP-4844 buffer packing bounds.
3. **Adversarial Fuzzing & Property Testing:** `tests/fuzz_ffi.rs` (2,048+ deterministic adversarial bytecode/calldata/access-list/blob-hash/raw-FFI cases) and `tests/properties.rs` (`proptest`, 1,024 cases in CI).
4. **ReleaseSafe Native Compilation:** `build.rs` compiles vendored Zig code with `-Doptimize=ReleaseSafe`, retaining bounds checks and integer overflow safety in native execution.

The optional full backend loads a caller-supplied native shared library. Use a
trusted build matching the pinned header in `vendor/full-guillotine`.
Safe handles are neither Send nor Sync; the unsafe host constructor requires
callback/context validity through handle destruction and forbids unwinding or
reentry. The REVM adapter enforces context lifetime and catches database panics.
Its native outcome/state bridge is experimental and is not a claim of complete
consensus or Foundry inspector compatibility.
