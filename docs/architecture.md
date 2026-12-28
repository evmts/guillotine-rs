# Architecture

`guillotine-rs` executes EVM calls using the vendored Zig [`guillotine-mini`](../vendor/README.md) engine while exposing REVM 30's `Context`, `Database`, `TxEnv`, and `ResultAndState` types.

The [reset test](../tests/properties.rs) calls the same contract from
a sequence of senders, then repeats the first sender. Each call must
return its own sender as a zero-padded 32-byte word, even when the handle
has already executed another transaction.

## System Overview

```text
+-----------------------------------------------------------------------+
| Rust Consumer (REVM 30 types: Context, Database, TxEnv)               |
+-----------------------------------+-----------------------------------+
                                    |
                                    v
+-----------------------------------------------------------------------+
| GuillotineMiniEvm<CTX>  (src/guillotine_mini/evm.rs)                  |
|  - SpecId -> Hardfork mapping (20 REVM specs -> 19 native forks)      |
|  - evm_reset() per-transaction isolation                              |
|  - EIP-2930 access-list & EIP-4844 blob-hash flat C ABI packing       |
|  - Scoped storage, account and block hash callbacks (database_bridge) |
|  - ExecutionResult + EvmState diff reconstruction                     |
+-----------------------------------+-----------------------------------+
                                    | C ABI (src/guillotine_mini/ffi.rs)
                                    | checked by .smithers/scripts/check-ffi-parity.mjs
                                    v
+-----------------------------------------------------------------------+
| libguillotine_mini.a  (vendor/guillotine-mini/root_c.zig, Zig 0.17.1) |
|  - ExecutionContext owning *Evm + flat FFI staging buffers            |
|  - Evm(.{}) interpreter, journal, EIP-2929/2930/4844 state            |
|  - Vendored Voltaire primitives and precompile dispatch               |
+-----------------------------------+-----------------------------------+
                                    | Static C symbols linked by Cargo
                                    v
+-----------------------------------------------------------------------+
| Native Crypto Crates (Rust / C)                                       |
|  - src/native_keccak.rs -> keccak-asm (keccak256 / keccak256_batch)   |
|  - src/native_precompile.rs -> the REVM precompile library            |
|  - c-kzg = "=2.1.8" (+ blst) matching vendor/c-kzg/include headers    |
+-----------------------------------------------------------------------+
```

## 1. FFI & C ABI Boundary

The native boundary consists of 28 `extern "C"` functions declared in [`src/guillotine_mini/ffi.rs`](../src/guillotine_mini/ffi.rs) and exported from [`vendor/guillotine-mini/root_c.zig`](../vendor/guillotine-mini/root_c.zig).

- **Opaque Handle Ownership:** `evm_create` heap-allocates a Zig `ExecutionContext` and an in-place initialized `Evm` instance, returning `*mut EvmHandle` (or `null` on unsupported hardfork, invalid log level `>= 5`, or OOM). `GuillotineMiniEvm<CTX>` owns this pointer exclusively and frees all native allocations in `Drop` via `evm_destroy`.
- **Allocation:** The Cargo build links libc and compiles Zig in ReleaseSafe mode. The native handle, its input buffers and the arena use the same thread-safe libc allocator. Debug builds and targets without libc retain Zig diagnostic allocation. Each buffer is released by the allocator that created it.
- **Memory Reuse:** `evm_reset` empties the transaction arena and rebuilds every map, so no state crosses transactions. It keeps up to 256 KiB of arena, the frame list and 32 KiB of scratch for each of the first eight depths. Each depth has its own arena for the stack, memory and output of its frame, which the next frame at that depth reuses. Memory use therefore follows the live call chain and the state touched, not the number of calls. Jump destinations of stored code are found once per transaction. Init code is analyzed on every run because it is read in place from the creator's memory.
- **Concurrency Safety:** `GuillotineMiniEvm` implements `Send` and `Sync` when `CTX` does; every mutating FFI entry point is gated behind `&mut self` on both transaction methods, guaranteeing single-threaded exclusive access to `handle` during execution.
- **Native Stack:** The engine recurses on the native stack, once per nested call or creation. A transaction can hold 1,025 frames: the outer frame at depth 0 and nested frames down to depth 1,024. That needs up to about 5 MiB, more than a default Rust thread has. `GuillotineMiniEvm` runs in place when the thread has 7 MiB of free stack. Otherwise it runs the transaction on a temporary 16 MiB mapping through [`stacker`](https://crates.io/crates/stacker). Mapping it takes longer than a small transaction. Execution stays on the calling thread. Database callbacks run on the same stack. Code that calls `evm_execute` directly must provide the stack itself.
- **Primitive Marshaling (`src/guillotine_mini/types.rs`):**
  - `Address` <-> `[u8; 20]` (raw 20-byte slice)
  - `U256` <-> `[u8; 32]` (big-endian unsigned 256-bit word)
  - Block number and timestamp must fit in a native unsigned 64-bit word. Checked conversions reject larger values before the first account sync.
  - Gas limit `u64` -> `i64` checked via `i64::try_from`; returned `i64` gas clamped to non-negative `u64` via `gas.max(0) as u64`.
- **Allocate-Before-Free Updates:** Setters in `root_c.zig` (`evm_set_bytecode`, `evm_set_execution_context`, `evm_set_access_list_addresses`, `evm_set_access_list_storage_keys`, `evm_set_blob_hashes`) allocate and copy replacement buffers before freeing prior buffers, so allocation failure returns `false` without corrupting live context state.
- **ABI Drift Protection:** `node .smithers/scripts/check-ffi-parity.mjs` parses both `ffi.rs` and `root_c.zig` to fail CI if any symbol name or argument arity diverges.
- **Reverse Crypto FFI:** Zig precompiles and `KECCAK256` call back into Cargo-linked symbols:
  - `keccak256` / `keccak256_batch` / `keccak256_output_size` in [`src/native_keccak.rs`](../src/native_keccak.rs) (status codes `0 = SUCCESS`, `1 = INVALID_INPUT`, `2 = INVALID_OUTPUT_SIZE`).
  - `guillotine_rs_precompile_run` / `guillotine_rs_precompile_output` in [`src/native_precompile.rs`](../src/native_precompile.rs). The first call runs the REVM precompile for the active fork and holds its output for the thread. The second copies that output into the transaction arena. A panic becomes a failed call.
  - `c-kzg` (`=2.1.8`) C symbols verified against vendored headers in `vendor/c-kzg/include`.

## 2. REVM 30 Compatibility Layer

`GuillotineMiniEvm<Context<BLOCK, TX, CFG, DB, JOURNAL, CHAIN>>` integrates directly with REVM 30 traits:

1. **Hardfork Selection (`try_new`):** Maps all 20 supported `revm::primitives::hardfork::SpecId` variants (`FRONTIER` / `FRONTIER_THAWING` -> `"Frontier"`, through `PRAGUE` -> `"Prague"` and `OSAKA` -> `"Osaka"`). Any unknown future spec fails cleanly with `EvmAdapterError::Ffi("unsupported hardfork")`.
2. **Pre-State & Lazy Database Bridging (`src/guillotine_mini/database_bridge.rs`):**
   - Sets `GASPRICE` from REVM's `Transaction::effective_gas_price` on every call. Legacy and EIP-2930 calls expose the specified price. Dynamic fees use the base fee plus tip, capped at the maximum fee. The setter supplies opcode context. The accounting method handles the actual charge separately.
   - Eagerly synchronizes `tx.caller` and, for an ordinary call, the target contract account (`balance`, `nonce`, `code` via `basic()` + `code_by_hash()` fallback when `code_hash != KECCAK_EMPTY`).
   - Registers scoped C ABI callbacks (`StorageLoader::load`, `StorageLoader::load_account` and `StorageLoader::load_block_hash`) pointing to a stack-pinned `StorageLoader<'_, DB>` during `evm_execute` or `evm_execute_create`.
   - When native execution hits an absent storage slot or an uncached account during a nested call, `BALANCE`, `EXTCODESIZE` or `EXTCODECOPY`, Zig invokes the callback, which queries REVM's `DB`, caches any loaded code buffer inside `loader.code` until Zig copies it, and captures the first `DB::Error` while returning `false` to abort execution cleanly.
   - `BLOCKHASH` checks the full 256-bit operand before narrowing a past height to the native 64-bit block number. Only heights one to 256 blocks behind the current block reach the database. The callback copies the 32 stored bytes into a native word in big-endian order. A missing callback yields zero. Database errors follow the same path as failed storage reads.
   - All three callbacks are cleared before the stack context drops, including after partial registration failure.
3. **Result & State Diff Mapping:**
   - Error precedence is strictly deterministic: if `loader.into_error()` is `Some(err)`, `Err(EvmAdapterError::Db(err))` is returned first; otherwise `evm_execute(h) || evm_has_result(h)` distinguishes an engine-produced revert or halt from a fatal `EvmAdapterError::Ffi`.
   - `evm_halt_reason` reads the synchronous outer call or creation failure before reset. Tags 1 through 4 mean INVALID (0xfe), invalid jump, stack underflow and stack overflow. Tag 5 is an unassigned instruction. Tag 6 is a known instruction rejected by the fork guard. Tag 7 indicates basic gas exhaustion, including an unaffordable static charge for a disabled instruction. REVM charges this cost before dispatch, while the native handlers check activation first. The classifier accounts for that ordering only on failed dispatch. Tests compare the exact cost and one gas below it against REVM 30 for every guarded opcode. The REVM 30 interpreter reports stack overflow for a failed DUP or SWAP even if the source item is missing. Tags 8 and 9 indicate memory expansion and the SSTORE sentry. Tag 11 signals an operand wider than the host index type. MLOAD, MSTORE and MSTORE8 charge their base gas before checking the offset. MCOPY checks the length before the copy fee and checks both offsets after the fee for a nonempty range. CALLDATACOPY, CODECOPY and EXTCODECOPY share a length check, a per-word fee and a destination check for nonempty ranges. They clamp the source before reading and pad missing bytes with zeros. EXTCODECOPY charges for account access after expansion, even when the range is empty. During RETURNDATACOPY, tag 10 indicates an out-of-range source. The length must fit a machine word before checking the source. Even an empty range must start at or before the end of the return buffer. A valid range pays the copy charge. Only a nonempty copy then checks the destination and pays for memory expansion. Unknown tags are ABI errors. Zero means no classified halt. It covers successful calls, explicit reverts, missing results and failures outside this set. Unclassified failures still use the revert variant. A classified halt must exhaust the execution budget before applying the calldata floor. This check keeps the sender from receiving an unused gas credit.
   - CALL, CALLCODE, DELEGATECALL and STATICCALL check the input length and any required offset, pay for the input expansion, then repeat for output before charging account access. A wide operand yields tag 11. Unaffordable expansion yields tag 8 and stops further checks. The callee reads its input in place. The caller writes the returned prefix only after the callee finishes, even when the ranges overlap.
   - Tag 16 means CREATE or CREATE2 exceeded the Shanghai initcode limit of 49,152 bytes. A length wider than the host index fails first with tag 11. The initcode word fee precedes the offset check. Empty input skips the offset. CREATE2 consumes its salt after memory expansion. The limit applies to the executing frame, before a child exists.
   - Tag 15 signals an outer precompile reporting insufficient gas. The dispatcher uses the original destination address and selected fork even when the account stores code. This path consumes the execution budget and rolls back the transfer. It excludes initcode and leaves nested frame handling unchanged.
   - Tag 17 signals any other precompile failure. The adapter reports the REVM error text as `PrecompileErrorWithContext`. Nested failures return zero to the caller and spend the forwarded gas.
   - `lastContiguous` and `isPrecompile` in `vendor/primitives/precompiles/root.zig` decide which addresses dispatch and which start warm. The range ends at `0x11` from Prague, and Osaka adds P256VERIFY at `0x100`.
   - EXTCODEHASH hashes the stored bytes, including an EIP-7702 designation. Missing and empty accounts return zero. The hash of each code buffer is kept for the transaction because a warm lookup costs 100 gas at any size.
   - Before Tangerine Whistle a call pays for its full gas request, so a request above the remaining gas yields tag 7. EIP-150 introduced the 63/64 cap.
   - Constructor execution uses the same instruction tags. Tag 12 signals an address collision before the constructor starts. After it returns, the reserved 0xef prefix (13) takes priority over oversized runtime (14), then an unpaid deposit (7). Each rule applies only on forks that enforce it. An explicit REVERT keeps tag zero even when the gas balance is zero. A failed nested CREATE or CREATE2 returns zero to the parent and does not set the outer tag.
   - Tag 8 identifies an unaffordable memory expansion. Copy operations charge by word before expansion. CALL expands before paying access and forwarding gas. CREATE meters initcode words before expansion and pays the creation charge afterward. Tag 9 is the SSTORE sentry at 2,300 gas or less after validating the stack, starting in Istanbul. RETURN and REVERT share a range check before setting their completion flags. An empty range ignores the offset. Otherwise a length or offset wider than the host index type gives tag 11, while an unaffordable expansion gives tag 8. An explicit REVERT that spends its last gas on expansion remains a revert.
   - KECCAK256 first validates the length as a host index (tag 11). It charges 30 gas plus six per input word rounded up (tag 7 on exhaustion). An empty input skips the offset. A nonempty input needs a valid host offset (tag 11) and enough gas and frame space for the expanded range (tag 8).
   - LOG0 through LOG4 first validate the length (tag 11), then charge 375 gas plus 375 per topic and 8 per byte (tag 7 on exhaustion). Only a nonempty payload needs an offset check (tag 11) or memory expansion (tag 8). The frame pops topics after these checks, even for an empty event.
   - `evm_completion_opcode` returns the successful synchronous outer frame’s terminating instruction. Empty code and fallthrough count as STOP. A short PUSH immediate is right-padded with zeroes before fallthrough. Successful precompiles count as RETURN. The query returns 256 before execution, on failure or after reset. Neither the output length nor the last child frame selects the exit reason.
   - Logs are extracted with a two-step size query (`evm_get_log` with empty buffer to discover `data_len`, then resize and copy), supporting arbitrary log payload sizes (including `> 4 KiB`) and up to 4 32-byte topics.
   - Ordinary top-level calls debit the sender and credit the recipient before execution. The native checkpoint covers the whole call tree, including any forwarding of the incoming value. A failure restores that checkpoint. The async path retains it across yields. If abandoning an async request, call `evm_reset` before installing new pre-state.
   - After a successful call, `evm_next_balance_change` reads the final 32-byte big-endian balance for each journaled balance write. Rust checks each distinct address against `db.basic` and records a touched account for a net balance change or a newly present account before Spurious Dragon. The latter includes a successful zero-value nested `CALL` to an absent address. A null code pointer with zero length indicates absence. An existing empty account supplies a non-null pointer with zero length. The legacy surcharge applies only to an absent destination. From Spurious Dragon, a transfer must carry value and the destination must be empty for the surcharge to apply.
   - `evm_next_contract_change` walks surviving nonce and code journal entries. A nonce change alone can represent an unsuccessful deployment. Only a code deposit marks an account as created, even if the runtime is empty. `evm_copy_deployed_code` checks the post-entry cursor and exact length before copying. The adapter computes the hash from legacy bytecode. Constructors in the synchronous adapter see fresh storage even at prefunded addresses. Rollback restores the prior storage and lazy-loading behavior. Committing the state preserves the factory nonce and runtime for later calls. The same iterator reports deployments from top-level constructors.
   - For `TxKind::Create`, Rust derives the expected address from the database nonce, checks the sender preconditions and passes init code with empty calldata. The synchronous `evm_execute_create` entry point uses the same scoped loaders and access list as calls. Zig increments the sender nonce before entering `inner_create`, which derives the address from the prior nonce and loads the creation target. A successful deposit must match the expected address. The result copies the runtime and logs before finalizing deletions. The sender keeps its nonce increment on execution failure. The adapter uses the existing revert representation for both constructor reverts and exceptional failures.
   - On success, `evm_get_storage_change_count` / `evm_get_storage_change` iterates native `original_storage` keys, compares final values against REVM `db.storage(addr, slot)`, omits no-op writes (`original == value`), and populates `EvmState` with `EvmStorageSlot::new_changed(original, value, 0)` while preserving any final balance, nonce and code.
   - `SELFDESTRUCT` loads the beneficiary through the account loader before pricing or transferring funds. Each payment adds to the latest in-frame balance. Before Tangerine there is no surcharge. Tangerine charges 25,000 gas for a missing beneficiary even if the payment is zero. From Spurious Dragon only a nonzero payment to an empty account incurs this charge.
   - After a synchronous call, `evm_balance_account_deleted` checks the balance journal at the last cursor. A surviving write always has a map entry, even for zero, unless finalization removed the account. Rust marks an existing account as touched and self-destructed so that `DatabaseCommit` removes its code and storage. A contract created and destroyed at a previously absent address needs no persistent change. Since Cancun, existing contracts survive unless created in the same transaction.
   - A nested `CALL`, `CREATE` or `CREATE2` frame that fails undoes its storage, transient storage, balances, nonces, code, logs, refunds, warm accesses and self-destruct marks through one native checkpoint, so none of them reach the result. A checkpoint holds positions in append-only journals. Taking one copies no state, and undoing one costs only the changes made since. [`tests/frame_rollback.rs`](../tests/frame_rollback.rs) compares this with REVM.
   - `CALLCODE` requires the executing account to cover the supplied value, including any funds just received. Insufficient funds return the child gas without executing code. A funded call leaves the balance unchanged. The nested creation path checks the 24,576-byte runtime limit from Spurious Dragon onward. The differential tests compare gas, logs, output and state with REVM.
   - On Frontier, insufficient deposit gas leaves the constructor effects in place with empty code. From Homestead it fails the creation. From Spurious Dragon the new account starts with nonce one before the constructor runs. London rejects runtime code beginning with `0xef` for both `CREATE` and `CREATE2`. The differential suite checks address derivation, balances, storage, output, logs and gas across those boundaries.

### Optional transaction accounting

`transact` forwards the full execution budget. With a `TxEnv` context,
`transact_with_accounting` first runs REVM header and envelope validation,
intrinsic gas pricing, caller checks and fee deduction. It accepts legacy,
access-list, dynamic-fee and blob transactions from accounts without code.
It rejects unsupported envelopes, a changed hardfork or disabled fee charging.
The context transaction is restored immediately after validation.
Calls start with the next nonce. Creation passes the original nonce to the
native constructor path so the address derivation and increment happen once.

For a top-level call, the adapter resolves code using REVM 30's
`first_frame_input` rule. A typed `Bytecode::Eip7702` selects one source
account. A missing source supplies empty code. A second designation is
passed through as bytes without another lookup. Both reads support detached
code via `code_by_hash`. The native frame receives the resolved instructions,
while the account bridge seeds the original destination record. This keeps
`CODESIZE` distinct from `EXTCODESIZE` and preserves the destination for
storage, value transfer and logs.

The source joins the native warm set after intrinsic pricing. Explicit
access-list duplicates and storage keys are preserved. Reset clears this
warmth. For a successful paid zero-value call to another existing account,
the adapter retains the destination touch from REVM's transfer rule. It
uses the original account only when no post-execution entry exists.
Rollback discards the touch. The execution-only API continues to return
the native state changes without that accounting step.

Sender validation uses the account record directly when code is inline or
the code hash is empty. Otherwise it calls `code_by_hash` before validating
the nonce. Database errors propagate unchanged. REVM checks EIP-3607 before
the nonce and reports `RejectCallerWithCode` for ordinary contract senders.
After those checks the adapter accepts empty code with an empty hash or
a typed EIP-7702 designation whose version, address, raw bytes and code hash
agree. Validation does not resolve the target. An inconsistent record or an
ordinary contract sender with EIP-3607 disabled returns `EVMError::Custom`
before prepayment. `authorization.rs` applies a new authorization list to an
overlay of changed accounts, which execution then reads in place of the
database. The adapter merges the overlay into the result on every outcome.

On success, native balance updates take precedence over the prepaid sender
record. If no such update exists, the prepaid record supplies the starting
balance for storage and contract changes. This keeps a storage-only self-call
from undoing the fee debit. Sender settlement retains any additional nonce
increments from committed child creations. A reverted frame spends only the
transaction nonce.

The sender balance after prepayment replaces the eager seed before execution.
Empty code and STOP can succeed with zero remaining gas. On failure the
frame rolls back while the fee and consumed nonce survive. On success even
a transfer that exactly restores the original balance must reach settlement.
REVM caps the refund against total spent gas and applies the calldata floor.
Unused gas goes back to the caller and the beneficiary receives the tip
after the London base fee deduction. Both credits merge with existing changes,
including when the beneficiary is the caller or the destination.

For EIP-4844 the adapter requires a call destination and an explicit
priority fee. REVM validates the fork, hash versions, nonempty list,
block price and configured count limit. Its default configuration leaves
the count unrestricted. Set `cfg.max_blobs_per_tx` to enforce a limit.
The maximum spend includes the blob fee cap. The amount prepaid instead
uses the block blob price multiplied by the blob gas, with REVM 30's
saturating u128 multiplication. The entire blob charge stays spent on
revert. This adapter processes the versioned hashes supplied in `TxEnv`.
It does not check blob sidecars.

See [accounting.rs](../src/guillotine_mini/accounting.rs) and
[the differential tests](../tests/e2e.rs). Additional transaction types,
native configuration and the remaining exceptional halt reasons remain in
[issue #2](https://github.com/evmts/guillotine-rs/issues/2).

## 3. `evm_reset` State Isolation

A single `GuillotineMiniEvm` handle can execute arbitrarily many sequential transactions without cross-call contamination. At the beginning of either transaction method, `evm_reset(self.handle)` executes in `vendor/guillotine-mini/root_c.zig`:

1. Clears `ctx.result = null`.
2. Frees and empties `ctx.access_list_addresses`, `ctx.access_list_storage_keys`, and `ctx.blob_versioned_hashes`.
3. Calls `ctx.evm.reset()`. It empties the transaction arena, then re-initializes the engine in place with the same hardfork. Storage maps, balances, nonces, code, logs, refunds and installed loaders all start empty.

Consequently, `evm_reset` is idempotent and enforces non-interference: two handles sharing a hardfork enter equivalent clean states after `evm_reset` regardless of prior storage writes, warm access lists, blob hashes, reverts, or logs. This invariant is formally proved in [`formal/GuillotineRsFormal.lean`](../formal/GuillotineRsFormal.lean) and regression-tested in [`tests/e2e.rs`](../tests/e2e.rs) and [`tests/fuzz_ffi.rs`](../tests/fuzz_ffi.rs).

### Fork-specific execution

For the mini adapter, the CALL family charges a flat 40 gas before Tangerine
Whistle and 700 until Berlin introduces warm and cold account access. SLOAD
costs 50, then 200 at Tangerine Whistle and 800 at Istanbul. EXP charges 10
per significant exponent byte before Spurious Dragon and 50 thereafter.
Restoring a storage slot refunds the original write charge minus a read,
including the Berlin adjustment to the nonzero reset cost. The adapter exposes
the refund counter before transaction settlement.

Osaka enables CLZ (0x1e) at five gas. The all-zero word produces 256.
The package consumer compares all 257 counts and the legacy gas examples
against REVM.

## 4. EIP-2930 Access Lists & EIP-4844 Blob Hashes Wiring

### EIP-2930 Access Lists

REVM represents access lists as `Vec<AccessListItem { address: Address, storage_keys: Vec<B256> }>`. Rather than passing nested pointer graphs across C ABI, `evm.rs` flattens entries into three contiguous byte buffers:

- `addresses`: `addr_count * 20` packed bytes -> `evm_set_access_list_addresses(handle, ptr, addr_count)`
- `key_addresses`: `key_count * 20` packed bytes and `key_slots`: `key_count * 32` packed big-endian bytes -> `evm_set_access_list_storage_keys(handle, key_addrs_ptr, key_slots_ptr, key_count)` (skipped when `key_count == 0`).

At the start of each execution, the outer caller becomes `ORIGIN` on every hardfork. Nested frames retain that address when their immediate `CALLER` changes. Starting at Berlin, both the sender and the destination enter the warm set, including a destination at address zero. Shanghai also warms the block beneficiary.

Inside `evm_execute`, `root_c.zig` regroups each address with its matching storage keys into `[]primitives.AccessList.AccessListEntry`, forwards them to `ctx.evm.setAccessList(access_list)`, and frees the temporary grouped slice via `defer`. On Berlin+ hardforks, EIP-2929 warm accounting reduces pre-warmed `SLOAD` cost from 2,100 to 100 gas (-2,000) and pre-warmed `CALL`/`STATICCALL` target access from 2,600 to 100 gas (-2,500).

### EIP-4844 Blob Versioned Hashes

`tx.blob_hashes` is packed into `hashes.len() * 32` contiguous bytes and passed to `evm_set_blob_hashes(handle, ptr, count)`. Inside `evm_execute`, `ctx.evm.setBlobVersionedHashes(ctx.blob_versioned_hashes orelse &[_][32]u8{})` installs the slice for `BLOBHASH` (`0x49`):

- On Cancun+ (`CANCUN`, `PRAGUE`, `OSAKA`), `BLOBHASH(i)` returns `hashes[i]` for `i < count` and the zero word `0x00..00` for `i >= count`.
- Pre-Cancun (e.g., `SHANGHAI`), `BLOBHASH` executes as an invalid opcode and reverts.
- `evm_reset` frees and nulls `ctx.blob_versioned_hashes`, ensuring a subsequent non-blob call observes all zeros.

## 5. Build & Packaging Pipeline

`build.rs` verifies `ZIG` resolves to exact Zig `0.17.1`, maps the Rust `TARGET` triple (`{aarch64,x86_64}-{apple-darwin,unknown-linux-gnu}`) to the Zig target, and invokes `zig build -Doptimize=ReleaseSafe` writing `libguillotine_mini.a` (with `bundle_compiler_rt = true`) into `OUT_DIR/zig-out/lib`. When `DOCS_RS` is set, `build.rs` exits early so `docs.rs` builds rustdoc offline without Zig. `scripts/test-package.sh` verifies the exact `.crate` archive in an isolated consumer project exercising Keccak, BLS12-381, and KZG.

## Optional full engine

The `full-guillotine` feature adds `full_ffi` (C ABI v4 ownership and native
in-memory execution) and `full_evm` (Osaka host callbacks over REVM databases).
Mini remains compiled and unchanged. Native results own their allocations and
can outlive a handle. Host handles are transaction-local; they are destroyed
before their borrowed database context leaves scope. Callback panics and errors
are retained and returned to Rust. Both the database and its error type must
be `Send` because native execution can use worker threads.

Full outcomes deliberately remain native: v4 has no exact refund or halt-reason
fields. Native JIT/Block-STM handles are separate from host-backed execution.
See [integration boundaries](foundry-and-reth.md) before using this adapter in
an executor or consensus application.
