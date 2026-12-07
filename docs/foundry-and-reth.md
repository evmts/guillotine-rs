# Full Guillotine application integration

The optional backend uses C ABI v4 from Guillotine `53dcb8f5`. It accepts
REVM 30 `Database`, `DatabaseCommit`, and `TxEnv`. It is not a drop-in
implementation of `alloy_evm::EvmFactory`, Reth's `EthEvmConfig`, or Foundry's
executor. This crate's local factory has a different contract.

## Build and run

Install Zig 0.15.2 for mini and Zig 0.17.1 for full Guillotine.
From a Guillotine checkout with Zig 0.17.1 on PATH:

```sh
zig build shared -Doptimize=ReleaseFast -Dstrip=true --prefix /tmp/guillotine-ffi
```

From this crate:

```sh
export ZIG="$HOME/.local/share/mise/installs/zig/0.15.2/zig"
export GUILLOTINE_LIB_DIR=/tmp/guillotine-ffi/lib
cargo run --locked --features full-guillotine --example full_database
cargo test --locked --features full-guillotine --test full_backend
cargo bench --locked --features full-guillotine --bench full_vs_revm
```

Alternatively set `GUILLOTINE_SRC_DIR` to the source checkout and
`GUILLOTINE_ZIG` to the 0.17.1 executable. The build script builds the library.
`GUILLOTINE_LIB_DIR` takes precedence. Distribute the shared library with the
application and configure the platform loader path; local builds embed an rpath.

```rust,no_run
use guillotine_rs::{GuillotineEvm, full_ffi::BlockInfo};
use revm::{context::TxEnv, database::InMemoryDB};

let mut evm = GuillotineEvm::new(InMemoryDB::default(), BlockInfo::default());
let tx = TxEnv::default();
let result = evm.transact(tx.clone()).unwrap(); // does not commit
assert!(result.result.success());
let committed = evm.transact_commit(tx).unwrap();
assert!(committed.success());
```

## Foundry / forge

Stock `forge` does not load this crate as a runtime EVM plugin. An integration
must modify Foundry's executor and pin its REVM dependency to the same major.
The executable `full_database` example demonstrates the database/transaction
boundary, not cheatcodes or a patched `forge`.

An executor can supply its REVM database, translate transactions to `TxEnv`,
and use `transact` for speculative execution or `transact_commit` for persistence.
The local `Inspector` receives before/after transaction events. It cannot
implement cheatcodes, opcode stepping, or call interception: C ABI v4 has no
corresponding callback interface. Native ABI and executor changes are required
before this can run a forge test suite.

## Reth / EthEvmConfig

A Reth integration must implement the `EvmFactory` trait from its pinned
`alloy-evm` version and wire it through `EthEvmConfig`. This crate's factory
only constructs a `GuillotineEvm<DB>`. There is no claimed copy-paste
`EthEvmConfig` replacement: C ABI v4 lacks precise halt reasons, refund
counters, and complete journal events required by that interface.

`full_evm::ResultAndState` provides native success, gas left, output, logs,
and REVM account/storage differences. It preserves native errors rather than
fabricating halt classifications. This is experimental, not a production
consensus execution integration.

## Execution modes and limits

- Host transactions use Osaka, lazy database callbacks and a fresh handle per
  transaction. Database errors and callback panics are propagated. `Database`
  and its error type must be `Send` because execution can move to workers.
- Signed EIP-7702 tuples are forwarded. Recovered-only tuples and authorization
  chain IDs outside the ABI's u64 range are rejected explicitly.
- `full_ffi::Evm` supports in-memory Tier 0, Tier 1 and JIT via `Options`, plus
  CALL, CREATE, CREATE2 and full transaction execution. Check `jit_supported`
  and `jit_stats`; requesting JIT does not guarantee native execution.
- Block-STM accepts access, blob and authorization lists via `BlockTransaction`.
  It requires native in-memory handles, uses default worker tiers, and does
  not populate the state dump. Read known changed accounts with getters.
- The native ABI cannot combine host callbacks with custom JIT options or
  Block-STM. The wrapper does not pretend otherwise.
- CREATE2 is an execution-level call, not a transaction type. Invoke
  `full_ffi::Evm::call` with `CallKind::Create2`.
