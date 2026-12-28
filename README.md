# Guillotine-rs

[![CI](https://github.com/evmts/guillotine-rs/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/evmts/guillotine-rs/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/guillotine-rs)](https://crates.io/crates/guillotine-rs)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)

Execute EVM calls with [guillotine-mini](https://github.com/evmts/guillotine-mini)
(the compact reference companion to [Guillotine](https://github.com/evmts/guillotine))
using REVM 30's context, database, transaction, and result types.

[Architecture](docs/architecture.md) · [Formal Verification](formal/GuillotineRsFormal.lean) · [Publishing Guide](PUBLISHING.md) · [Native Provenance](vendor/README.md) · [Security](SECURITY.md) · [Agent Guide](AGENTS.md)

## Build

Install Rust 1.91 or newer, [Zig 0.17.1](https://ziglang.org/download/), and a
working native C linker and SDK. Place Zig on `PATH` or set `ZIG` to its absolute
path. CI exercises GNU/Linux x86_64 and AArch64 on pushes and pull requests.
Start the CI workflow manually with the `macos` option to run the same suite
on macOS AArch64. The build also accepts macOS x86_64.

```sh
cargo build --locked
```

The checkout and crate package carry the native source. Once Cargo has fetched
the Rust dependencies, the native build works offline. The [publishing guide](PUBLISHING.md)
describes verification for the 0.1.4 release candidate.

## Add to a project

```toml
[dependencies]
# Path to a checkout of this repository.
guillotine-rs = { path = "../guillotine-rs" }
revm = "30.2"
```

The adapter takes and returns REVM 30 types, so keep `revm` on this major
version. A plain `cargo add revm` selects the latest major version instead, and
the example below then fails to compile with mismatched `Context` and `TxEnv`
types.

## Execute a contract call

```rust
use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::TxEnv,
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, Bytes, TxKind},
    state::{AccountInfo, Bytecode},
    Context, MainContext,
};

let contract = address!("1000000000000000000000000000000000000000");
// Store 42 in memory and return the 32-byte word.
let code = Bytes::from_static(&[0x60, 42, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3]);
let mut db = InMemoryDB::default();
db.insert_account_info(contract, AccountInfo::default().with_code(Bytecode::new_raw(code)));
let ctx = Context::mainnet()
    .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
    .with_db(db);
let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
let tx = TxEnv::builder()
    .kind(TxKind::Call(contract))
    .gas_limit(100_000)
    .build()
    .unwrap();

let outcome = evm.transact(tx).unwrap();
assert!(outcome.result.is_success());
assert_eq!(outcome.result.output().unwrap()[31], 42);
```

The adapter returns output, execution gas, logs and changed storage slots.
Successful calls report the outer frame’s exit reason. Empty code and falling
off the end report `Stop`. A zero-length `RETURN` and successful precompiles
report `Return`. A successful `SELFDESTRUCT` reports `SelfDestruct`, even
on forks that retain the contract.
For ordinary calls it transfers value before execution and includes net
balance changes in the successful result, even for accounts without storage
writes. Before Spurious Dragon, even a zero-value call creates a
missing account. The first successful call pays the new-account charge and
later calls see the account. Failed calls discard the transfer. For nested `CREATE` and `CREATE2`,
the result includes the contract's runtime code, hash, creation flag and nonce.
It also records nonce increments by the creating contract. Commit the state
to retain these changes for subsequent calls. The adapter
exposes the effective transaction price through `GASPRICE`, forwards EIP-2930
access lists and EIP-4844 blob versioned hashes, reads the
caller and destination from the REVM database, and loads storage slots
on demand. Nested calls and the `BALANCE`, `EXTCODESIZE` and `EXTCODECOPY`
instructions can read an external account without a prior call to it.
`SELFDESTRUCT` loads its beneficiary before computing the new-account
charge and adds the payout to that account's current balance. This covers
the transfer and its execution cost. Before Cancun, committing a successful
destruction removes the contract, including its code and storage, even when
the old balance was zero. From Cancun, only contracts created in the same
transaction are eligible for deletion. A reverted frame leaves no deletion.
`BLOCKHASH` requests the previous 256 block hashes from `Database::block_hash`
on demand. At height 256 the oldest eligible block is genesis. Other heights
outside the history window return zero without touching the database.
The mini adapter zero-pads `CALLDATALOAD`, `CALLDATACOPY` and `CODECOPY` past
the source, including full-width offsets. Empty copies consume only base
gas and leave memory unchanged. `RETURNDATACOPY` retains its own bounds checks.

For `TxKind::Create`, pass init code as the transaction data and an execution
gas budget. The adapter derives the contract address from the database sender
nonce. It checks the nonce unless disabled, the endowment, the sender nonce
limit and the Shanghai init code limit. Successful deployments return
`Output::Create` with the runtime and address. Commit the returned state
to retain constructor storage, balances, code and the spent sender nonce.
A constructor revert keeps the nonce and discards the transfer and child
writes. A collision returns `CreateCollision`. After a successful constructor,
the adapter checks the reserved 0xef prefix from London, then the 24,576-byte
size limit from Spurious Dragon, then the deposit cost of 200 gas per byte.
Failing those checks returns `CreateContractStartingWithEF`,
`CreateContractSizeLimit` or, from Homestead, `OutOfGas(Basic)`. On Frontier,
an unpaid deposit leaves the new account with empty code.
See the [deployment tests](tests/e2e.rs).

### Thread stack size

A transaction can nest 1,025 frames, which takes up to about 5 MiB of native stack.
The adapter runs in place when the thread has 7 MiB free. On a smaller stack, such as
the 2 MiB default of a Rust or Tokio thread, it maps a temporary stack for each
transaction. That took about 17 µs on Linux x86_64, where a call that only runs `STOP`
took 2 µs in place. Give worker threads 8 MiB to avoid it:

```rust
std::thread::Builder::new()
    .stack_size(8 << 20)
    .spawn(|| { /* run transactions */ })
    .unwrap();
```

### Transaction fees and sender nonces

Use `evm.transact_with_accounting(tx)` with a `TxEnv` context for legacy,
EIP-2930 or EIP-1559 calls and deployments, and for EIP-4844 or EIP-7702
calls. The sender needs empty code or an existing EIP-7702 designation.
Include intrinsic gas in the limit. The adapter validates the header,
transaction, nonce and available funds using REVM 30, then executes with
the prepaid balance. The result includes the capped refund, calldata
floor, unused gas reimbursement, beneficiary tip and sender nonce.
Commit its state even on a revert to apply the fee and nonce. A rejected
transaction returns an error without a state diff. The original
`transact` method still takes an execution-only budget.

For a call to an account with an existing `Bytecode::Eip7702` designation,
both entry points follow one hop to load the instructions. The destination
keeps its own address, balance, stored code and storage. The source becomes
warm without an extra access-list fee. Legacy bytecode with the same prefix
still executes as legacy code. This follows REVM 30's typed database records.
A sender with an existing designation can also originate transactions.
The adapter checks the designation and its hash before charging fees.
A call to another account does not execute the sender’s designated code.
A self-call executes that code with the prepaid balance and keeps storage
and any committed child creation nonces on the sender.

An EIP-7702 transaction applies its authorization list before the call runs.
Each valid tuple writes or clears a designation and increments the
authority's nonce. The adapter skips an invalid tuple but keeps its
intrinsic charge. Designations, nonces and the refund for authorities that
already exist survive a revert or halt. `transact` ignores the list.
A nested call to a designated account loads the target's code and pays its
warm or cold access cost.
See the [authorization tests](tests/authorizations.rs).

With accounting, successful zero-value calls mark an existing destination
as touched even if its balance and storage do not change. A revert discards
that touch.

When sender code is absent from the account record and the code hash is
nonempty, the adapter asks the database for the code before checking the
nonce. A failed lookup returns `EVMError::Database`. With EIP-3607 enabled,
ordinary contract senders return
`EVMError::Transaction(InvalidTransaction::RejectCallerWithCode)`.
Even with EIP-3607 disabled the adapter rejects ordinary contract senders
and inconsistent designation records.

From Cancun, `transact_with_accounting` also accepts EIP-4844 calls. Set
the block blob price and, when needed, `cfg.max_blobs_per_tx`. Supply a
priority fee, versioned hashes and a blob fee cap. The sender must cover
both fee caps and the value transfer. The block blob price applies even
when execution reverts. Only execution gas earns a beneficiary tip.

For outer calls and constructors, both methods return `ExecutionResult::Halt` for stack
errors, invalid jump destinations, INVALID (0xfe), unknown instructions
and instructions disabled on the selected fork. For a disabled instruction,
a budget below the REVM instruction table cost yields basic out of gas
before the activation check. For ordinary gas exhaustion the result is
`OutOfGas(Basic)`, `OutOfGas(Memory)` on an unaffordable memory expansion,
or `OutOfGas(ReentrancySentry)` for SSTORE with at most 2,300 gas left
from Istanbul onward. MLOAD, MSTORE and MSTORE8 report
`OutOfGas(InvalidOperand)` for offsets wider than the host index type.
MCOPY checks the length first, then charges the copy fee. For nonempty
copies both offsets must fit before memory expansion. An empty copy
ignores both offsets and costs three gas.

CALLDATACOPY, CODECOPY and EXTCODECOPY zero-fill reads beyond the source.
They check the length before charging for the copy, then check the
destination and expand memory only for nonempty ranges. EXTCODECOPY
charges account access afterward, even for an empty copy.

RETURNDATACOPY reports `OutOfOffset` for a source
range outside the last result and `OutOfGas(InvalidOperand)` for an
unrepresentable length or required destination index. A zero-byte copy
still validates its source and charges three gas. It skips the destination
and leaves memory unchanged. With accounting, a halt consumes the full limit.
Commit the nonce and fee changes just as
for a revert. An explicit REVERT keeps its data and any remaining gas.
RETURN and REVERT ignore the offset for an empty result. Otherwise
both the length and the offset must fit the host index type. An invalid
operand or unaffordable memory expansion halts the call or constructor
before it can return or revert.

CALL, CALLCODE, DELEGATECALL and STATICCALL check and expand the input
range before examining the output range. Each empty range ignores its
offset. Overlapping ranges pay for shared memory only once. The caller
copies at most the requested output length and leaves any unwritten
bytes unchanged.

From Shanghai onward, CREATE and CREATE2 halt the executing frame with
`CreateInitCodeSizeLimit` if the input exceeds 49,152 bytes. Within that
limit each 32-byte word costs two gas, including a partial word. Empty
input ignores the offset. CREATE2 checks the salt after memory expansion.

KECCAK256 charges 30 gas plus six per 32-byte input word, rounding up.
An empty input ignores the offset. Otherwise, the word charge precedes
the offset check and memory expansion.

LOG0 through LOG4 still emit topics for empty data and ignore the offset.
For nonempty data, the byte and topic charges come before the offset
check and memory expansion. If the transaction halts, all logs roll back.

In an outer call, an active precompile takes priority over stored code at
the destination. A precompile that reports insufficient gas yields
`OutOfGas(Precompile)`. Any other failure yields
`PrecompileErrorWithContext`. The adapter runs every precompile through
REVM's own library, so results and prices follow the selected fork.

Use REVM for custom transaction types and other exceptional halt reasons. These
limits and native configuration remain in [#2](https://github.com/evmts/guillotine-rs/issues/2).
Rebuild the adapter to change the hardfork. Both methods reject block
numbers or timestamps above the native 64-bit range.

See [docs/architecture.md](docs/architecture.md) for the full FFI/C ABI boundary,
REVM compatibility layer, `evm_reset` state isolation model, and EIP-2930/EIP-4844
wiring.

## Verify

The [dependency test](tests/readme.rs) compares the first TOML dependency
example with the source manifest. The [accounting tests](tests/e2e.rs)
exercise fee settlement and check that a rejected transaction leaves the
context and balances unchanged. The [sender tests](tests/properties.rs)
reuse a single native handle and check the result of `ORIGIN` after each
change of caller.

### Standard CI & Package Verification

```sh
node .smithers/scripts/check-ffi-parity.mjs
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo clippy --locked --all-targets -- -D warnings
PROPTEST_CASES=1024 cargo test --locked
RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps
scripts/test-package.sh
cargo publish --locked --dry-run
```

The package test extracts the actual `.crate` archive and runs Keccak, BLS and
KZG calls from an independent Cargo consumer. [Native source provenance](vendor/README.md)
records the upstream revisions and local changes.

### Formal Verification (Lean 4)

[`formal/GuillotineRsFormal.lean`](formal/GuillotineRsFormal.lean) formally proves
(with 0 `sorry` and 0 custom axioms under Lean `v4.35.0`, `-DwarningAsError=true`):

- C ABI error-code, log-level, async-tag, execution-outcome, gas-range, and REVM `SpecId` <-> native hardfork bijections.
- `evm_reset` state-isolation, idempotence, loader-clearance, and cross-transaction non-interference for any finite sequence of hardfork-preserving steps in the model.
- The [stack model](formal/GuillotineRsFormal/Stack.lean) proves exactly when DUP and SWAP reject a depth, which slots they change, and why DUP followed by POP or the same SWAP twice restores the input.
- The padded read model proves when a suffix index corresponds to an absolute source byte and when it must read zero.
- The CALL value model checks insufficient funds, self-transfers, recipient overflow, conservation and word bounds before bytecode runs. The legacy CALL model proves that failed attempts preserve the surcharge and a successful touch prevents repeat charges. Differential tests check the Zig implementation separately.
- EIP-2930 access-list flat buffer packing bounds (`count * 20`, `key_count * 32`) and EIP-4844 blob-hash lookup & post-reset zeroing invariants.

Run Lake from the directory containing `lean-toolchain` so Elan selects
the pinned compiler before processing any Lake arguments.

```sh
(cd formal && lake build)
```

### Adversarial Fuzzing & Property Testing

- **Deterministic FFI Fuzzer ([`tests/fuzz_ffi.rs`](tests/fuzz_ffi.rs)):** Exercises 2,048+ randomized bytecodes, calldata buffers, EIP-2930 access lists, EIP-4844 blob hashes, gas boundaries, and raw C ABI null/OOB/invalid-input edge cases across 8 hardforks with `evm_reset` isolation canaries.
- **Property Tests ([`tests/properties.rs`](tests/properties.rs)):** `proptest` invariants for FFI primitive round-trips, 256-bit EVM arithmetic, and repeated sender changes on one handle. Generated DUP and SWAP programs run on both the Zig adapter and REVM. Each returns every live word to compare with a Rust vector, including gas for memory expansion. Boundary cases check all 32 opcodes at insufficient depth and heights 1,023 and 1,024.

```sh
cargo test --locked --test fuzz_ffi
FUZZ_SEED=0x6775696c6c6f7469 FUZZ_CASES=4096 cargo test --locked --test fuzz_ffi
PROPTEST_CASES=1024 cargo test --locked --test properties
```

### Published state tests

[`tests/state_fixtures.rs`](tests/state_fixtures.rs) runs the state tests from an
[execution-spec-tests](https://github.com/ethereum/execution-spec-tests) release.
Each transaction must be valid or rejected as the fixture says, return REVM's
result, and leave the fixture's post-state. This release covers Frontier through
Osaka with more than 60,000 transactions. CI runs all of them.

```sh
curl -LO https://github.com/ethereum/execution-spec-tests/releases/download/v5.4.0/fixtures_develop.tar.gz
tar xzf fixtures_develop.tar.gz fixtures/state_tests
STATE_FIXTURES="$PWD/fixtures/state_tests" cargo test --release --locked --test state_fixtures -- --nocapture
```

Set `STATE_SHARD=2/8` to run one part. Creations over an account that has only
storage follow REVM 30, whose `Database` trait cannot report that storage. The
runner counts those cases separately.

### Benchmarks

[`benches/evm_bench.rs`](benches/evm_bench.rs) measures EVM init/drop, `evm_reset`
reuse, historical block lookups, arithmetic execution, `SSTORE`/`SLOAD` + state diff extraction, and
REVM-adapter overhead with warmup and sorted `p50`/`p95`/`p99`/`ops/sec` reporting.
[`benches/transaction.rs`](benches/transaction.rs) measures end-to-end adapter
construction + `ADD` latency.

```sh
cargo bench --locked --bench evm_bench
BENCH_ITERS=200 cargo bench --locked --bench evm_bench   # fast smoke mode
cargo bench --locked --bench transaction
```

### Verification gates

| Gate | Verified coverage | Reproduction |
|---|---|---|
| Lean | 171 theorems across 3 modules, including CALL range ordering and copy bounds, creation limits, identity gas and output, one-hop destination resolution, sender validation, deployment checks, return-data ranges, MCOPY rounding, padded copy charges, output bounds, log costs and ranges, SSTORE sentry, inactive instruction costs, halt settlement, blob fees and creation accounting, padded source indices, completion codes, account deletion, charges and CALL value arithmetic | `(cd formal && lake build)` |
| Z3 | 3 satisfiable models with unsatisfiable violations, 4 production file pins and a rejected source mutation | `bash scripts/verify-models.sh` |
| [Memory review](MEMORY.md) | 36 Rust files with zero inventory drift | `python3 scripts/check-memory-audit.py` |
| Allocation failure | Preserved bytecode and successful recovery | `zig test vendor/guillotine-mini/replace_bytes.zig` |
| Differential tests | Halt reasons and fees, blob fees, random CLZ inputs, historical lookups and binary operations checked against REVM output | `PROPTEST_CASES=1024 cargo test --locked --test properties` |
| Benchmarks | Fresh, reused and delegated ADD calls, designated sender fees, contract sender rejection, paid rejected deployments, INVALID, unknown and inactive instructions, three kinds of gas exhaustion, paid calls with and without a blob, IQR and percentiles | `BENCH_ITERS=200 cargo bench --locked --bench evm_bench` |

The benchmark checks success, output bytes and logs against REVM before timing.
Cold samples include cloning the database and constructing and dropping the adapter.
The SMT models cover 64-bit batch offsets, signed gas conversion and topic layout.
Source hashes require review on drift. They do not prove translation equivalence.

## Optional full Guillotine backend

Enable `full-guillotine` to link C ABI v4 `libguillotine_ffi`, while keeping
mini available. Default builds need no external Guillotine source or library.
Both backends use Zig 0.17.1. The build honors `ZIG`, then
checks PATH, then mise’s standard side-by-side 0.17.1 installation.

```sh
export ZIG="$HOME/.local/share/mise/installs/zig/0.17.1/zig"
export GUILLOTINE_LIB_DIR=/path/to/guillotine/zig-out/lib
cargo test --locked --features full-guillotine
cargo run --locked --features full-guillotine --example full_database
cargo bench --locked --features full-guillotine --bench full_vs_revm
```

`full_ffi::Evm` owns native handles/results and supports execution tiers,
JIT statistics, external hosts, CREATE/CREATE2, transaction extensions and
Block-STM. `GuillotineEvm<DB>` bridges REVM 30 databases and transactions to
Osaka host execution with explicit commit and transaction observer hooks.
Its outcome preserves native fields; the ABI cannot faithfully construct every
REVM `ExecutionResult` field. Host handles do not support custom JIT options or
Block-STM. See [Foundry and Reth integration boundaries](docs/foundry-and-reth.md)
for a runnable example and the upstream work required for executor integration.
