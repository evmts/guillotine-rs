# Rust boundary review

The inventory lists source lines for raw pointers, unsafe operations, C declarations
and destructors. Each file digest covers whole bodies, including safe helpers.
Review changed contracts before replacing the inventory with the output of
`python3 scripts/check-memory-audit.py --candidate`. The scan is lexical.
The hashes catch edits even when a macro obscures a site.

| Boundary | Evidence and residual obligation |
|---|---|
| ffi.rs | [ARG] EvmHandle is opaque. Only a successful create yields a live pointer. C borrows all call buffers and must copy persisted data. Check declarations against root_c.zig with the parity script. |
| evm.rs initialization, Drop and thread traits | [ARG] A single owner destroys the handle once. Execution requires exclusive access. Moving an idle handle requires a Send context and a thread-safe native allocator. Shared references must never invoke native mutation. Optimized native builds use the linked libc allocator throughout each handle. The package test independent_handles_reuse_and_release_buffers_across_threads creates independent handles on four threads and changes calldata sizes before releasing the buffers. |
| evm.rs transaction inputs | [FUZZ] fuzz_revm_adapter_2048_randomized_transactions varies code, access lists and hashes across resets. Both transaction paths reset first. The prepaid sender setters copy the 20-byte address, 32-byte balance and scalar nonce before returning. The local vectors live through the setter calls. Zig owns copies thereafter. |
| evm_set_gas_price | [ARG] Rust exclusively borrows the live handle and supplies one initialized 32-byte big-endian word for the duration of the call. Zig reads it synchronously into an owned integer and retains no pointer. [FUZZ] The raw ABI test checks null arguments. [TEST] The GASPRICE differential checks wide prices, fee caps and handle reuse. |
| evm_next_contract_change and evm_copy_deployed_code | [ARG] Rust owns the handle and lends disjoint outputs for the cursor, 20-byte address, nonce, deposit flag and length. No borrowed code pointer crosses the ABI. Zig checks the cursor, entry kind and exact slice length before copying to a fresh Rust allocation. [TEST] nested_create_state.rs commits and calls deployed contracts. Its raw fixture owns a Cancun handle and supplies fixed-width slots, addresses and a live input buffer through synchronous execution. |
| stacker::maybe_grow in evm.rs | [ARG] The closure captures the live handle and a creation flag by reference and runs synchronously on the calling thread, so thread-local precompile results stay visible. The loader context and all input buffers remain on the original stack, which outlives the closure. The segment is released before the callbacks are cleared. Neither Zig nor a database callback may unwind through it. [TEST] tests/call_depth.rs nests every call and creation opcode to 1,025 frames on a 2 MiB thread, and on an 8 MiB thread that runs in place. |
| evm_execute_create | [TEST] Rust lends the same live handle and scoped loaders as for a synchronous call. The init code is copied before entry. Zig copies deployed code and logs into the result before cleanup and checks the target against the expected address. Tests compare execution with REVM and reuse the handle after success and revert. |
| evm_halt_reason | [TEST] The owning adapter reads one byte from the completed call before reset. No pointer escapes. The call and deployment tests check the returned tags, including the initcode size limit (16) and precompile failure (17), and verify that reset clears the byte. |
| evm_completion_opcode | [ARG] The synchronous adapter reads a scalar from its own live handle. Zig checks that a successful result exists. A 16-bit return type keeps the unavailable value 256 distinct from every opcode. [TEST] Reset, revert and failure clear the prior result. |
| evm_balance_account_deleted | [ARG] The synchronous adapter passes the post-read cursor by value before reset. Zig validates the handle, successful result, in-memory backend, bounds and journal variant before checking map membership. No pointers escape. [TEST] Commit checks compare account and storage presence with REVM. |
| evm_legacy_touch_survives | [ARG] A live handle and post-read cursor suffice. Zig checks the result, fork, bounds and entry kind before checking final account presence. The query borrows no caller buffers. [TEST] Constructor self-destruction does not publish an empty account. |
| evm_next_balance_change | [ARG] After a successful synchronous call, Rust lends a unique cursor and separate writable 20- and 32-byte buffers. Zig advances over the journal without retaining any of these pointers. [TEST] The full-word transfer property checks byte order and net changes. |
| evm.rs result buffers | [FV] topic_end bounds four 32-byte topics. [ARG] Zig must respect each supplied capacity, including the second log read. Output and storage arrays belong to Rust. |
| database_bridge.rs eager sync and reads | [TEST] sync_and_read_storage_slots_round_trip covers address and word order. Callers supply an exclusive live handle. Stack arrays expire on return. |
| database_bridge.rs callbacks and evm.rs registration | [ARG] The context points to one stack loader. Its `Overlay` database view and the account map behind it live on the same stack until the loader is consumed. Execution must be synchronous and non-reentrant. Clear all three callbacks on partial registration failure and after execution before consuming the loader. Cached code lives until the next callback. Database code must never unwind through C. |
| evm_set_account_loader | [ARG] A successful callback reports an absent account as a null pointer and zero code length. Existing accounts return a non-null pointer even for an empty slice. Zig rejects null with nonzero length and copies nonempty code before the next callback. [TEST] Legacy CALL tests compare gas, committed state and rollback with both missing and present destinations. |
| evm_set_block_hash_loader | [ARG] The registered function receives the live context and a disjoint writable array of 32 bytes. Zig reads the array only on success. The raw reset test uses a static function that ignores its null context. [FV] blockhash_u64_sound proves the guarded height conversion in the model. [TEST] The consumer checks failed reads, no reads outside the window, and recovery. |
| native_keccak.rs | [TEST] impossible_lengths_leave_output_untouched and null/short tests cover rejection. [FV] batch.smt2 bounds 64-bit array offsets. [ARG] C supplies aligned readable arrays, valid input spans and writable 32-byte destinations disjoint from pointer tables. |
| native_precompile.rs | [TEST] null_and_oversized_arguments_are_rejected covers pointer rejection. rejects_a_mismatched_output_length and copies_the_output_once cover the held result. [ARG] Zig supplies a 20-byte address, readable input and separate writable result words, then an arena buffer of the reported length. The thread-local result never lends a pointer. Panics are caught before the C boundary. [FUZZ] structured_inputs_match_revm_on_every_fork compares results, gas and errors. |
| tests/frame_rollback.rs and tests/nested_frames.rs | [TEST] Safe Rust compares receipt data and storage against REVM. Vendored Zig checkpoints are positions in journals held by the transaction arena. Reverting pops entries newest first into capacity that the maps already had, so it never allocates. Successful frames keep their entries for the enclosing frames. |
| tests/e2e.rs and tests/minimal_test.rs | [TEST] Fixtures keep their byte arrays alive across synchronous calls. The async protocol fixture uses a C-layout request with inline storage matching `root_c.zig`. It retains the request across commit acknowledgement and drops the owned handle after the last read. |
| evm.zig frame scratch memory | [ARG] Each depth owns one arena, reset only when a new frame starts at that depth. Both lists reserve all 1,025 slots with `rawAlloc` before execution, so frame and allocator pointers stay valid. Slots above the list length are uninitialized and never read. `rawFree` receives the same length and alignment. A callee borrows input and init code from its suspended caller. Data that outlives a frame, such as return data, deployed code and logs, is copied to the transaction arena. The analysis cache is keyed by the address of stored code, which is never freed during a transaction, and excludes init code. [TEST] tests/frame_memory.rs covers reuse, borrowed ranges, revert data and peak memory. |
| tests/call_depth.rs, tests/frame_memory.rs and tests/state_fixtures.rs | [TEST] Safe Rust only. The adapter owns each native handle. |
| tests/fuzz_ffi.rs | [FUZZ] fuzz_raw_ffi_boundary_safety uses allocated buffers for non-null requests. Invalid lengths must be rejected before any dereference. |

## Optional full Guillotine backend

`full-guillotine` adds a separate ABI. The mini parity script checks only the
vendored mini symbols. These obligations apply to the external library selected
by `build.rs` from `GUILLOTINE_LIB_DIR` or built from `GUILLOTINE_SRC_DIR`.

| Boundary | Evidence and residual obligation |
|---|---|
| src/full/raw.rs | [ARG] Callers must match the v4 declarations from Guillotine `53dcb8f5`, including C layouts, callback signatures and length units. Copying a raw descriptor does not transfer ownership of its pointers. |
| src/full_ffi.rs handles and inputs | [ARG] `Evm` rejects null handles, stays on one thread and destroys its handle on drop. Setters must copy any retained input, including nested storage keys. Parallel execution must join all readers before borrowed transaction data and temporary descriptors expire. |
| src/full_ffi.rs results | [ARG] The library must keep results valid independently of the EVM until the matching result or block deallocator runs. Nonempty slices need aligned, initialized spans within one allocation and within Rust size limits. Error strings must be non-null and NUL-terminated. The wrapper copies code before freeing it and copies nested block outputs and logs before returning them. |
| src/full_evm.rs host | [ARG] The table and exclusively borrowed database outlive the local handle. Native callbacks must be synchronous, serialized and non-reentrant. `Host::run` catches database panics and records the first error. Address and key reads need 20 and 32 bytes respectively. Account and storage outputs need a writable account record and 32 bytes respectively. Code copies use the smaller of capacity and source length. All writes require disjoint buffers. |

The feature-gated tests in `tests/full_backend.rs` cover callback errors and
panics, parallel execution and state comparisons. Running them requires the
external v4 library.

## Sweep experiment

Only the private execution module can construct a worker. A worker is bound
to one compiled plan, contract and frozen database for its entire run. The
AVX2 call checks AVX2, BMI1, BMI2 and LZCNT at runtime. The portable loop is
used on other CPUs. The register file stays at a fixed address for each block.
The compiler allocates the destination before recycling source slots and
moves stack reads out of the overwrite range before emitting stores.
The bounds and aliasing of the two pointer accesses rely on those compiler
invariants. The differential tests exercise them against REVM. They are
not a proof of absence of undefined behavior.

## Reviewed Rust files

<!-- reviewed inventory -->
- `benches/evm_bench.rs` · no sites · `cd8f09602e3ab6b429968093dc1f87a3aedbaf627f5163a6ac189cb85c49cc5b`
- `benches/full_vs_revm.rs` · no sites · `8ecde39253e81ff28d8f9e08cf33b2f9471d5dc52a1e5385a0325c759eba0329`
- `benches/transaction.rs` · no sites · `07294d512bf99c341e9f3519f77ef709e6c948670083a91c54ff8a6c6ce6b2bb`
- `build.rs` · no sites · `57f0e1b99b4848ccea38348e38ae787d9a42e00b5be2afc5e2e85008278e31bf`
- `examples/full_database.rs` · no sites · `04d627420867751790b981edc36789f4e32c29b6ad6f631bc9c42fd1c542038c`
- `experiments/PORT-4008/examples/demo.rs` · no sites · `578b384951f51246dd58d4094a393899e06fdb09b752fb3f8d5d3086a712b189`
- `experiments/PORT-4008/src/asm.rs` · no sites · `9175425e34db0c00a79291e7eb9f59aca3e2b94f4a2a14b7a10febdbcc951c33`
- `experiments/PORT-4008/src/bin/bench.rs` · no sites · `f3bc105cd003507c3a6c28ac97c14b46335347c7ad5e968150ae353f854add0f`
- `experiments/PORT-4008/src/exec.rs` · 222, 339, 355, 361 · `0505f6dddd5c25682aecf630dd2d1e7468f9a21adf22bdcf8fa8703b2b3a0d81`
- `experiments/PORT-4008/src/lib.rs` · no sites · `5d4767bf7638d98becce556e6d7e087feaf33dea02c1bced7939342f069973f0`
- `experiments/PORT-4008/src/plan.rs` · no sites · `65b15556cfeb8e316bf531888dad8281190ad617cb6dc18be194f875b62b32a2`
- `experiments/PORT-4008/src/word.rs` · no sites · `965334c72de1e5f7d91f19c528957c5c169676283c58fc6f530be7f21b839b16`
- `experiments/PORT-4008/src/workloads.rs` · no sites · `3053ce32f1fba8c1eb617a81be5bdad0c89d379b5a0c7776839bd980bccaec76`
- `experiments/PORT-4008/tests/differential.rs` · no sites · `a12dc71747bf5e9ffacd869a99a3e76e424e60b41a4aef15c36dd6600d61b12b`
- `src/full/raw.rs` · 17, 19, 39, 41, 42, 44, 46, 48, 52, 61, 85, 87, 88, 94, 107, 109, 110, 127, 135, 180, 182, 184, 186, 188, 220, 222, 224, 225, 234, 236, 244, 252, 256, 258, 259, 260, 261, 262, 263, 264, 266, 267, 268, 271, 272, 273, 275, 277, 278, 282, 283, 284, 288, 289, 290, 293, 295, 296, 297, 299, 300, 301, 304, 305, 306, 307, 309, 311, 312, 313, 314, 317, 318, 319, 320, 322, 323, 324, 325, 326, 327, 328, 329, 330, 331, 333, 335, 337, 338, 339, 340, 342, 343, 346, 347, 348, 351, 352, 353, 355, 356, 357, 358, 359, 361, 362, 366, 368, 371, 372, 376, 377, 380, 381, 385, 386, 389, 391, 395, 398, 399, 400, 402, 403, 405, 408, 409, 412, 413 · `da7d0353fef516fe95e38cbdf5700f6c504b255e608946ad2e1194303517e20b`
- `src/full_evm.rs` · 107, 272, 273, 274, 275, 277, 278, 283, 295, 296, 297, 298, 299, 301, 302, 303, 306, 312, 313, 314, 315, 318, 319, 331 · `1aab65d295210f5a78c1f0db9950bf5c4e67aa0b6012ed5f462b6dfe650edfc9`
- `src/full_ffi.rs` · 24, 38, 137, 174, 177, 187, 190, 195, 200, 206, 214, 217, 219, 220, 223, 225, 229, 233, 245, 250, 252, 253, 256, 258, 265, 274, 278, 287, 293, 298, 299, 303, 306, 308, 309, 310, 321, 323, 324, 325, 326, 332, 333, 339, 340, 346, 348, 349, 350, 351, 359, 360, 362, 363, 371, 375, 376, 380, 381, 385, 386, 390, 393, 395, 396, 401, 402, 436, 447, 449, 453, 454, 458, 460, 461, 470, 472, 479, 482, 483, 489, 490, 495, 500, 509, 518, 520 · `b5234e6149d40094e9bd107467d2b1238a02acb7f38b0b770e9356b61d9f116a`
- `src/guillotine_mini/accounting.rs` · no sites · `fb2accb0c7fe2409906b3e3e90b9bdee62996153b7fda55e9ce2dad2d92b12cc`
- `src/guillotine_mini/authorization.rs` · no sites · `e65523a2b1ef9ecc5071ee43630fc6fd28ff088022e22a0518a1f3af3fc36675`
- `src/guillotine_mini/database_bridge.rs` · 19, 20, 36, 37, 45, 59, 62, 63, 81, 82, 98, 101, 102, 103, 127, 128, 144, 147, 148, 149, 187, 188, 189, 190, 191, 192, 193, 196, 225, 231, 244, 245, 247, 250, 257, 277, 278, 279, 280, 281, 284, 286, 320, 321, 333, 336, 337, 338, 361, 393, 396 · `04a619b589b05eb9478676c92ced0cc3f900245986d42839c1cdc6a90971fdc5`
- `src/guillotine_mini/error.rs` · no sites · `d8587a505c31b6cfea7ee8a9e6624e37111ec4f97674a44e61ef32e9a813fcf2`
- `src/guillotine_mini/evm.rs` · 119, 173, 211, 279, 298, 299, 302, 310, 326, 330, 331, 332, 333, 356, 364, 367, 370, 371, 372, 374, 375, 404, 405, 413, 416, 417, 434, 435, 450, 451, 497, 498, 501, 504, 505, 510, 513, 522, 526, 528, 530, 540, 544, 546, 548, 578, 595, 633, 645, 649, 650, 662, 678, 706, 710, 711, 712, 774, 785, 789, 813, 814, 830, 832, 839, 840 · `cc4e4b25c41ffe83298792c110a0db52ad0cc2346dd8887a6f2a95c496d3e4dc`
- `src/guillotine_mini/ffi.rs` · 14, 15, 16, 17, 18, 26, 27, 28, 29, 30, 31, 32, 36, 37, 39, 42, 53, 56, 59, 62, 69, 70, 84, 86, 87, 88, 89, 95, 101, 102, 105, 106, 107, 109, 110, 115, 116, 126, 127, 128, 134, 135, 146, 150, 153, 156, 159, 162, 166, 169, 172, 178, 187, 188, 189, 190, 198, 200, 209, 211, 217, 219, 229, 230, 231, 232, 241, 242, 243, 253, 254, 255, 267, 272, 282, 284, 285, 286, 287, 288, 293, 300, 301, 302, 303, 308, 312, 318, 319, 320, 321, 322, 323, 329, 331, 336, 343, 345, 346, 347, 357, 359, 368, 369, 372, 373, 378, 396, 397, 400, 402, 407, 414, 491, 492, 495, 498, 503, 529, 530, 533, 535, 747, 748, 751, 760, 774, 775 · `41966a6df35afd733f8137b1698dd6e91488a3cb8e7d1cfa5203b0344d39cdc7`
- `src/guillotine_mini/mod.rs` · no sites · `b2e1c5b7a173fe3edc1adab624f2e491dd28ef334ad0d448548805b731599e0e`
- `src/guillotine_mini/types.rs` · no sites · `ad90e0aadfc886c572176378b3d0f894227490741065112108cf3cc7938f873a`
- `src/lib.rs` · no sites · `67edabdd2359e37c0a67a0f13a66eb6bba4f60d55d5f666261d617ccfe8ebc91`
- `src/native_keccak.rs` · 12, 13, 15, 28, 31, 36, 37, 38, 39, 54, 70, 84, 86, 90, 108, 110, 114, 118, 127, 134, 149, 151, 154, 165, 167 · `ca33aa06e2c3506e86ca55059f305c2e6208aee0d0d2bb6e60ced2ad1d1c2c34`
- `src/native_precompile.rs` · 46, 48, 49, 52, 53, 64, 68, 89, 103, 110, 131, 134, 135, 150, 151, 152, 162, 170, 173, 224, 225, 235, 248 · `698d408f4899cd286bf3cfa08cde10410fe4fdf2f2438898c5572f2af45c5d20`
- `tests/authorizations.rs` · no sites · `9d6abca02e5fb38d0061cdc89015d2ffddb8c26af2822c23b4fa0e124d7a4b52`
- `tests/call_depth.rs` · 152, 182 · `c1dd6d88d08cce2dcb169c30dfd9a74cd75cb6d47aeedc46f2b8a71818dba070`
- `tests/e2e.rs` · 964, 972, 978, 981, 982, 1127, 1128, 1129, 1131, 1133, 1135, 1139, 1140, 1143, 1154, 1166, 1169, 1170, 1174, 1175, 1188, 1192, 1193, 1194, 1195, 1218, 1230, 1243, 1266, 1273, 1279, 1280, 1281, 1282, 1292, 1302 · `f6ab596b359d826f39c94889646748efb0f050f951942cf1a47270e5185337b0`
- `tests/frame_memory.rs` · no sites · `234f4b565b3c9f381b9c64a5da4df3418681e626261a98671582b2e666db036b`
- `tests/frame_rollback.rs` · no sites · `cc6108b5298e07493977ca4b08047a78fbfc82b8d5bae4f9d3c6678f2fe692df`
- `tests/full_backend.rs` · no sites · `dbdf6d068c494c3fd02cfe04be3f89d5f43d74e6b6b690ba3a53610aa8aac8f2`
- `tests/fuzz_ffi.rs` · 428, 512, 513, 518, 519, 529, 530, 542, 543, 544, 554, 565, 566, 575, 581, 585, 586, 587, 597, 610, 612, 614, 625, 626, 627 · `cf3c3de6b7e422b734f97d95db7c4c9bcc026b5d2e2b4363db9c987c12ad1e6d`
- `tests/minimal_test.rs` · 11, 16, 26, 35, 40, 50, 56, 72, 76, 77, 78, 79, 86, 96, 101, 113, 117, 118, 119, 120, 143, 146, 149, 150, 151, 153, 154, 159, 169, 175, 187, 191, 192, 193, 194, 213, 216, 219, 220, 221, 223, 224, 229, 234, 235, 238, 243, 244, 249, 259, 271, 272, 279, 280, 284 · `2a919f2f326fd31d31e2f60facfecf6101850923198a5d2b1247d89b7c3640e9`
- `tests/nested_create_state.rs` · 394, 395, 397, 400, 401, 402, 404, 408, 409, 410, 411, 419, 420, 421 · `3c299afcf889357279ecc1ac01ed46c8e38064da234a894b89531bb053a95bf4`
- `tests/nested_frames.rs` · no sites · `fd7a148e74146e1c6aadf8ecb5a62857add26d6e04a39717513385c9101db1aa`
- `tests/properties.rs` · no sites · `65121d0240db3e680ce444145361a5d8ee92522093ee30ffd8e2501f977f0df2`
- `tests/random_programs.rs` · no sites · `1eb112bb4aef48fc071ab3e3f2323414f76e47166eead134336b7382910589bd`
- `tests/readme.rs` · no sites · `49368c4b5167f5aa1403a3870dd01d397c4c62b05b1ac87af5a02f8cce6ebf5e`
- `tests/revm_compat.rs` · no sites · `cded3a498499a99ea0991d6c8213aae840a13af8655a008038f839a6c9f008d1`
- `tests/revm_parity.rs` · 369 · `b823055d2246682206b03646972ccb4b77391c9350376b60978580af09030508`
- `tests/state_fixtures.rs` · no sites · `e6c730b9fe28a3dd42d55069b5805afae45c4c6828a73c563e49984c26be73ae`
- `tests/wrapper_test.rs` · no sites · `b8e25b83a3cb0b68b9bdd5001284027d17b7ffc25255cd65c3fbe56111491871`
