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
| evm.rs result buffers | [FV] topic_end bounds four 32-byte topics. [ARG] Zig must respect each supplied capacity, including the second log read. Output and storage arrays belong to Rust. |
| database_bridge.rs eager sync and reads | [TEST] sync_and_read_storage_slots_round_trip covers address and word order. Callers supply an exclusive live handle. Stack arrays expire on return. |
| database_bridge.rs callbacks and evm.rs registration | [ARG] The context points to one stack loader. Execution must be synchronous and non-reentrant. Clear storage on partial registration failure and both callbacks before consuming the loader. Cached code lives until the next callback. Database code must never unwind through C. |
| native_keccak.rs | [TEST] impossible_lengths_leave_output_untouched and null/short tests cover rejection. [FV] batch.smt2 bounds 64-bit array offsets. [ARG] C supplies aligned readable arrays, valid input spans and writable 32-byte destinations disjoint from pointer tables. |
| vendor/primitives/ffi/bn254_wrapper.rs | [ARG] Callers must provide live point encodings of the documented group widths, complete pairing tuples and separate writable result buffers. Field validation cannot establish pointer validity. |
| tests/e2e.rs and tests/minimal_test.rs | [TEST] Fixtures keep their byte arrays alive across synchronous calls. Direct handles must be destroyed after the last read. |
| tests/fuzz_ffi.rs | [FUZZ] fuzz_raw_ffi_boundary_safety uses allocated buffers for non-null requests. Invalid lengths must be rejected before any dereference. |

## Reviewed Rust files

<!-- reviewed inventory -->
- `benches/evm_bench.rs` · no sites · `5179e0bada1111791a6536c688f6a70e06a812c4305d86a64cd5475dfb2e30d6`
- `benches/transaction.rs` · no sites · `07294d512bf99c341e9f3519f77ef709e6c948670083a91c54ff8a6c6ce6b2bb`
- `build.rs` · no sites · `cb2296b43fc3acce81bac812f03adc48b8fe8236ae3234707edfc1b3ea2d684c`
- `src/guillotine_mini/database_bridge.rs` · 19, 20, 36, 37, 45, 59, 62, 63, 81, 82, 98, 101, 102, 103, 127, 128, 144, 147, 148, 149, 191, 192, 193, 194, 195, 196, 197, 200, 227, 230, 246, 247, 248, 249, 250, 253, 255, 289, 290, 302, 305, 306, 307, 330, 362, 365 · `0b69fd3da8a1ee33b74861278dec66285151efae22c2350a0a59ba4be89f27d5`
- `src/guillotine_mini/error.rs` · no sites · `5ebb890a910c7057d667e2e475a8d097ce21d5e149c477ae3a32e0bceb2638fa`
- `src/guillotine_mini/evm.rs` · 74, 128, 150, 189, 197, 209, 213, 214, 215, 216, 239, 242, 245, 246, 247, 249, 250, 268, 269, 277, 280, 281, 298, 299, 310, 311, 342, 343, 346, 349, 350, 355, 358, 367, 371, 373, 375, 385, 389, 391, 393, 433, 439, 443, 444, 445, 478, 480, 487, 488 · `3265f984a98bf14a939c956def5a76d5c74977554a529e1a92e02ed0026f703f`
- `src/guillotine_mini/ffi.rs` · 14, 15, 16, 17, 18, 24, 25, 26, 27, 28, 29, 30, 33, 44, 47, 50, 53, 60, 61, 75, 77, 78, 79, 80, 88, 89, 92, 93, 94, 96, 97, 102, 103, 113, 114, 115, 121, 122, 130, 133, 136, 139, 142, 145, 151, 160, 161, 162, 163, 171, 173, 182, 184, 194, 195, 196, 197, 206, 207, 208, 218, 219, 220, 232, 237, 247, 249, 250, 251, 252, 253, 258, 261, 268, 270, 271, 272, 282, 283 · `c21318b08efa5e3407c09eda7b638283c45de8387c50fb55d74ad8b058436aca`
- `src/guillotine_mini/mod.rs` · no sites · `ebc9c1753f4927378c605f416bd0aff7e7cfcbe13845e59287dd3aa2d40fd013`
- `src/guillotine_mini/types.rs` · no sites · `ad90e0aadfc886c572176378b3d0f894227490741065112108cf3cc7938f873a`
- `src/lib.rs` · no sites · `845d75e6e74419d94454dc3b8101e900ab2cb238242c9da3fd2ce47132032a5d`
- `src/native_keccak.rs` · 12, 13, 15, 28, 31, 36, 37, 38, 39, 54, 70, 84, 86, 90, 108, 110, 114, 118, 127, 134, 149, 151, 154, 165, 167 · `ca33aa06e2c3506e86ca55059f305c2e6208aee0d0d2bb6e60ced2ad1d1c2c34`
- `tests/e2e.rs` · 868, 876, 882, 885, 886 · `f759a97acb99070a7181af839e0e27d9f546d22f3a7a3d7f634066b3bbcc9d2d`
- `tests/fuzz_ffi.rs` · 428, 506, 507, 512, 513, 523, 524, 535, 536, 537, 547, 558, 559, 568, 574, 578, 579, 580, 590, 603, 605, 607, 618, 619, 620 · `b3a87e4d86524ec8c202969bcb6242e95bd83fa65ca50b3f4ee18dae99dc09e3`
- `tests/minimal_test.rs` · 11, 16, 26, 35, 40, 50, 56, 72, 76, 77, 78, 79, 86, 96, 101, 113, 117, 118, 119, 120, 143, 146, 149, 150, 151, 153, 154, 159, 169, 175, 187, 191, 192, 193, 194, 213, 216, 219, 220, 221, 223, 224, 229, 234, 235, 238, 243, 244, 249, 259, 271, 272, 279, 280, 284 · `2a919f2f326fd31d31e2f60facfecf6101850923198a5d2b1247d89b7c3640e9`
- `tests/properties.rs` · no sites · `4068c9d99b17ada0677923c6f32056a8508b14b1218fb720e6e18d4e6404aad2`
- `tests/revm_compat.rs` · no sites · `cded3a498499a99ea0991d6c8213aae840a13af8655a008038f839a6c9f008d1`
- `tests/wrapper_test.rs` · no sites · `b8e25b83a3cb0b68b9bdd5001284027d17b7ffc25255cd65c3fbe56111491871`
- `vendor/primitives/ffi/bn254_wrapper.rs` · 27, 53, 54, 56, 69, 70, 157, 158, 160, 178, 179, 272, 278, 284, 298, 299, 341, 342, 344, 355, 356, 439, 440, 442, 453, 454, 525, 526, 528, 539, 540, 617, 618, 620, 631, 632, 718, 724, 746, 747, 749, 760, 761, 861, 862, 864, 875, 876, 957, 958, 960, 971, 972, 1045, 1076, 1083, 1093, 1100 · `e7afc816742b8c06389dc43bacc9c9d88e92c74828bde05fd8aee05844db27fd`
