# Rust boundary review

The inventory lists source lines for raw pointers, unsafe operations, C declarations
and destructors. Each file digest covers whole bodies, including safe helpers.
Review changed contracts before replacing the inventory with the output of
`python3 scripts/check-memory-audit.py --candidate`. The scan is lexical.
The hashes catch edits even when a macro obscures a site.

| Boundary | Evidence and residual obligation |
|---|---|
| ffi.rs | [ARG] EvmHandle is opaque. Only a successful create yields a live pointer. C borrows all call buffers and must copy persisted data. Check declarations against root_c.zig with the parity script. |
| evm.rs initialization, Drop and thread traits | [ARG] A single owner destroys the handle once. Execution requires exclusive access. Moving an idle handle requires a Send context and a thread-safe native allocator. Shared references must never invoke native mutation. |
| evm.rs transaction inputs | [FUZZ] fuzz_revm_adapter_2048_randomized_transactions varies code, access lists and hashes across resets. The local vectors live through the setter calls. Zig owns copies thereafter. |
| evm_set_gas_price | [ARG] Rust exclusively borrows the live handle and supplies one initialized 32-byte big-endian word for the duration of the call. Zig reads it synchronously into an owned integer and retains no pointer. [FUZZ] The raw ABI test checks null arguments. [TEST] The GASPRICE differential checks wide prices, fee caps and handle reuse. |
| evm.rs result buffers | [FV] topic_end bounds four 32-byte topics. [ARG] Zig must respect each supplied capacity, including the second log read. Output and storage arrays belong to Rust. |
| database_bridge.rs eager sync and reads | [TEST] sync_and_read_storage_slots_round_trip covers address and word order. Callers supply an exclusive live handle. Stack arrays expire on return. |
| database_bridge.rs callbacks and evm.rs registration | [ARG] The context points to one stack loader. Execution must be synchronous and non-reentrant. Clear storage on partial registration failure and both callbacks before consuming the loader. Cached code lives until the next callback. Database code must never unwind through C. |
| native_keccak.rs | [TEST] impossible_lengths_leave_output_untouched and null/short tests cover rejection. [FV] batch.smt2 bounds 64-bit array offsets. [ARG] C supplies aligned readable arrays, valid input spans and writable 32-byte destinations disjoint from pointer tables. |
| vendor/primitives/ffi/bn254_wrapper.rs | [ARG] Callers must provide live point encodings of the documented group widths, complete pairing tuples and separate writable result buffers. Field validation cannot establish pointer validity. |
| tests/frame_rollback.rs and tests/nested_frames.rs | [TEST] Safe Rust compares receipt data and storage against REVM. Vendored Zig checkpoints hold their maps and account journal in the transaction arena. Reverting restores the saved maps by ownership transfer. Successful frames retain their changes and the arena releases the snapshots on reset. |
| tests/e2e.rs and tests/minimal_test.rs | [TEST] Fixtures keep their byte arrays alive across synchronous calls. Direct handles must be destroyed after the last read. |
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
- `benches/evm_bench.rs` · no sites · `5179e0bada1111791a6536c688f6a70e06a812c4305d86a64cd5475dfb2e30d6`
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
- `src/guillotine_mini/database_bridge.rs` · 19, 20, 36, 37, 45, 59, 62, 63, 81, 82, 98, 101, 102, 103, 127, 128, 144, 147, 148, 149, 191, 192, 193, 194, 195, 196, 197, 200, 227, 230, 246, 247, 248, 249, 250, 253, 255, 289, 290, 302, 305, 306, 307, 330, 362, 365 · `0b69fd3da8a1ee33b74861278dec66285151efae22c2350a0a59ba4be89f27d5`
- `src/guillotine_mini/error.rs` · no sites · `5ebb890a910c7057d667e2e475a8d097ce21d5e149c477ae3a32e0bceb2638fa`
- `src/guillotine_mini/evm.rs` · 74, 128, 150, 189, 197, 209, 213, 214, 215, 216, 239, 247, 250, 253, 254, 255, 257, 258, 276, 277, 285, 288, 289, 306, 307, 318, 319, 350, 351, 354, 357, 358, 363, 366, 375, 379, 381, 383, 393, 397, 399, 401, 441, 447, 451, 452, 453, 486, 488, 495, 496 · `26e2a1fd2a71aae73bf344d9119abf5e4e40f136d173deb067c3f5dace0c4f0f`
- `src/guillotine_mini/ffi.rs` · 14, 15, 16, 17, 18, 24, 25, 26, 27, 28, 29, 30, 33, 44, 47, 50, 53, 60, 61, 75, 77, 78, 79, 80, 86, 92, 93, 96, 97, 98, 100, 101, 106, 107, 117, 118, 119, 125, 126, 134, 137, 140, 143, 146, 149, 155, 164, 165, 166, 167, 175, 177, 186, 188, 198, 199, 200, 201, 210, 211, 212, 222, 223, 224, 236, 241, 251, 253, 254, 255, 256, 257, 262, 265, 272, 274, 275, 276, 286, 287 · `57dc326efc17890928afff3a6e8a28a423afccca25607c093f7632ed08971756`
- `src/guillotine_mini/mod.rs` · no sites · `ebc9c1753f4927378c605f416bd0aff7e7cfcbe13845e59287dd3aa2d40fd013`
- `src/guillotine_mini/types.rs` · no sites · `ad90e0aadfc886c572176378b3d0f894227490741065112108cf3cc7938f873a`
- `src/lib.rs` · no sites · `a9e898d3993f67e3f8826257a949c43d1d55e2a8d747c8d2f8d2602b5fb75db9`
- `src/native_keccak.rs` · 12, 13, 15, 28, 31, 36, 37, 38, 39, 54, 70, 84, 86, 90, 108, 110, 114, 118, 127, 134, 149, 151, 154, 165, 167 · `ca33aa06e2c3506e86ca55059f305c2e6208aee0d0d2bb6e60ced2ad1d1c2c34`
- `tests/e2e.rs` · 925, 933, 939, 942, 943 · `95858247476d5a0bfa5d4e042a644a336a4fef96f51c5902815df887b42939f7`
- `tests/frame_rollback.rs` · no sites · `655229f3a25699e4dfc2d56a2577610b96376abbd9e88629d126c4c1433ab528`
- `tests/full_backend.rs` · no sites · `dbdf6d068c494c3fd02cfe04be3f89d5f43d74e6b6b690ba3a53610aa8aac8f2`
- `tests/fuzz_ffi.rs` · 428, 507, 508, 513, 514, 524, 525, 537, 538, 539, 549, 560, 561, 570, 576, 580, 581, 582, 592, 605, 607, 609, 620, 621, 622 · `aa692436461eb231dffa5f359edde959f5c70dce99e3923634afa1a43d96a903`
- `tests/minimal_test.rs` · 11, 16, 26, 35, 40, 50, 56, 72, 76, 77, 78, 79, 86, 96, 101, 113, 117, 118, 119, 120, 143, 146, 149, 150, 151, 153, 154, 159, 169, 175, 187, 191, 192, 193, 194, 213, 216, 219, 220, 221, 223, 224, 229, 234, 235, 238, 243, 244, 249, 259, 271, 272, 279, 280, 284 · `2a919f2f326fd31d31e2f60facfecf6101850923198a5d2b1247d89b7c3640e9`
- `tests/nested_frames.rs` · no sites · `487a874c1ea8b3a7d4433961721d723f6fc79d76e5544aa84fe65d71e1947922`
- `tests/properties.rs` · no sites · `4068c9d99b17ada0677923c6f32056a8508b14b1218fb720e6e18d4e6404aad2`
- `tests/readme.rs` · no sites · `49368c4b5167f5aa1403a3870dd01d397c4c62b05b1ac87af5a02f8cce6ebf5e`
- `tests/revm_compat.rs` · no sites · `cded3a498499a99ea0991d6c8213aae840a13af8655a008038f839a6c9f008d1`
- `tests/wrapper_test.rs` · no sites · `b8e25b83a3cb0b68b9bdd5001284027d17b7ffc25255cd65c3fbe56111491871`
- `vendor/primitives/ffi/bn254_wrapper.rs` · 27, 53, 54, 56, 69, 70, 157, 158, 160, 178, 179, 272, 278, 284, 298, 299, 341, 342, 344, 355, 356, 439, 440, 442, 453, 454, 525, 526, 528, 539, 540, 617, 618, 620, 631, 632, 718, 724, 746, 747, 749, 760, 761, 861, 862, 864, 875, 876, 957, 958, 960, 971, 972, 1045, 1076, 1083, 1093, 1100 · `e7afc816742b8c06389dc43bacc9c9d88e92c74828bde05fd8aee05844db27fd`
