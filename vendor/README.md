# Native source provenance

- `guillotine-mini/` comes from the native source tree at
  [fcff7c3](https://github.com/evmts/guillotine-mini/tree/fcff7c3cdbb320f3e8ddc26e2787a4e51163ed3f),
  the revision previously pinned by the submodule. The adapter carries changes
  to initialize the arena in place, preserve pre-state, free FFI buffers, reset
  native state between Rust calls (including clearing access lists and blob
  versioned hashes), allocate-before-free updates for access list and blob hash
  buffers, set the transaction origin on all hardforks, warm both transaction
  participants from Berlin onward, set the effective gas price via `evm_set_gas_price`, report storage
  writes and execution status, preserve halt reasons and refund counters in
  owned call results, allow empty calls and STOP with a zero
  execution budget, apply top-level call value in both native
  execution paths, restore failed transactions and expose final balances
  through `evm_next_balance_change`, return nested deployments and factory
  nonces through `evm_next_contract_change` and `evm_copy_deployed_code`,
  run top-level creation through `evm_execute_create` and the shared
  constructor checkpoint with the sender nonce spent before entry,
  load absent storage slots
  through `evm_set_storage_loader`, load missing account data for nested calls,
  `SELFDESTRUCT` beneficiaries,
  and external balance, code size and code copy operations through
  `evm_set_account_loader`, load the target of an EIP-7702 designation for
  nested calls and charge its access cost, distinguish missing accounts from present empty
  accounts for the legacy CALL surcharge and journal their creation,
  preserve outer call and creation exits through `evm_completion_opcode` and
  `evm_halt_reason`, distinguish unassigned bytes from disabled instructions,
  dispatch active outer precompiles before stored code and report their
  gas exhaustion separately, check static gas precedence on rejected
  instructions, separate instruction,
  memory expansion and SSTORE sentry gas failures, preserve operand
  conversion errors for MLOAD, MSTORE, MSTORE8 and MCOPY, order MCOPY
  charges before nonempty offset checks, charge full-width lengths before
  destination checks for CALLDATACOPY, CODECOPY and EXTCODECOPY,
  validate RETURNDATACOPY
  source ranges before the copy charge and skip destination expansion on
  empty copies, distinguish offset and operand failures, check RETURN and
  REVERT output ranges before setting completion flags, meter LOG data and
  topics and KECCAK256 input words before checking nonempty offsets,
  validate and expand CALL-family input before output and copy only the
  returned prefix into the requested destination range, admit 1,025 live
  frames,
  enforce the Shanghai CREATE and CREATE2 input limit before expansion,
  propagate constructor
  faults and classify deployment collisions and code deposit failures, zero-pad
  incomplete PUSH operands in `bytecode.zig`,
  expose committed deletions through `evm_balance_account_deleted`,
  omit destroyed legacy touches using `evm_legacy_touch_survives`,
  grant the pre-London `SELFDESTRUCT` refund once per account,
  retain active precompile ranges across intermediate forks in
  `primitives/precompiles/root.zig` and warm the same addresses, hash stored
  code for EXTCODEHASH, charge the full gas request before EIP-150, look up recent block hashes through
  `evm_set_block_hash_loader`, restore failed nested frames through
  one checkpoint of journal positions, reuse one scratch arena per call depth,
  keep frame memory in a flat buffer, retain the final async frame through result extraction,
  preserve the caller's value under `DELEGATECALL`, and load
  creation targets before checking their nonce, code and balance. Both creation
  paths share the same address encoder. The handlers use saturating memory-range /
  gas-addition arithmetic in system/memory/context opcode handlers so oversized
  `u256` offsets return `OutOfGas` instead of panicking under `ReleaseSafe`. The
  in-place initialization follows the maintained upstream implementation.
  Optimized native builds allocate the handle, buffers and transaction
  arena with the linked libc allocator. Debug and freestanding builds
  retain the Zig debug allocator.
  The adapter enables CLZ from Osaka, selects legacy CALL, SLOAD and EXP
  costs by fork, and accounts for the Istanbul and Berlin storage refunds.
  CALLCODE checks the executing balance without moving funds. The runtime
  code size ceiling and initial nonce of one apply from Spurious Dragon.
  Frontier preserves constructor effects on an unpaid code deposit. From
  London, deploying runtime code with a leading 0xef fails and rolls back.
- `primitives/` contains the Zig primitives, crypto and precompile dispatch from
  [Voltaire
  9fedbe3](https://github.com/evmts/voltaire/tree/9fedbe3e45e098fd0d9f47d3c336e9b2a4c5f402).
  The Keccak C ABI implementation lives in `src/native_keccak.rs`. The SSTORE
  gas function charges 800 for unchanged and dirty writes on Istanbul and
  the EIP-2929 reset cost of 2,900 from Berlin onward. The
  precompile implementations live in REVM and run through
  `src/native_precompile.rs`. The upstream handlers and the Rust curve wrapper
  are not vendored.
- `c-kzg/` contains the Zig bindings and trusted setup from the same Voltaire
  revision, plus headers from [c-kzg
  2.1.8](https://crates.io/crates/c-kzg/2.1.8). Keep the headers in sync with the
  exact Cargo dependency. The package compiles the C implementation through
  Cargo's c-kzg and blst dependencies.

The vendored sources retain the Rust adapter’s C ABI and compile for the Cargo target with Zig 0.17.1 through `build.zig`. See the
license files in each directory.

The local `guillotine-mini/replace_bytes.zig` helper owns bytecode replacement
for `evm_set_bytecode`. Run `zig test vendor/guillotine-mini/replace_bytes.zig`
to inject allocation failures and check recovery with the leak detector.

`full-guillotine/guillotine.h` is the optional external engine's C ABI v4 header
from Guillotine `53dcb8f5`. It is a layout reference, not bundled full-engine
source. The default build still uses only the mini/primitives sources above.

Run `zig test vendor/guillotine-mini/padded_read.zig` to check byte order,
partial words and full-width source offsets independently of the adapter.
