/// Keccak256 (SHA3) opcode handler for the EVM
const std = @import("std");
const primitives = @import("primitives");
const GasConstants = primitives.GasConstants;

/// Round up without adding 31 to a potentially full-width length.
/// At most 2^59 words at six gas each fit in a u64, including the base fee.
fn keccak256GasCost(data_size: u64) u64 {
    const words = data_size / 32 + @as(u64, @intFromBool(data_size % 32 != 0));
    return GasConstants.Keccak256Gas + words * GasConstants.Keccak256WordGas;
}

/// Handlers struct - provides keccak256 operation handler for a Frame type
/// The FrameType must have methods: consumeGas, popStack, pushStack, readMemory, memoryExpansionCost
/// and fields: pc, memory_size, allocator
pub fn Handlers(FrameType: type) type {
    return struct {
        /// SHA3/KECCAK256 opcode (0x20) - Compute Keccak-256 hash
        pub fn sha3(frame: *FrameType) FrameType.EvmError!void {
            const offset = try frame.popStack();
            const size = try frame.popStack();

            const len = std.math.cast(usize, size) orelse return error.InvalidOperandOutOfGas;
            try frame.consumeGas(keccak256GasCost(len));

            // Handle empty data case
            if (size == 0) {
                // Keccak-256("") = 0xc5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470
                const empty_hash: u256 = 0xc5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470;
                try frame.pushStack(empty_hash);
                frame.pc += 1;
            } else {
                // REVM charges for input words before validating a nonempty offset.
                const start = std.math.cast(usize, offset) orelse return error.InvalidOperandOutOfGas;
                const end = @as(u64, start) +| len;
                try frame.consumeMemoryGas(frame.memoryExpansionCost(end));
                const end32 = std.math.cast(u32, end) orelse return error.MemoryOutOfGas;
                const aligned = std.math.cast(u32, (@as(u64, end32) + 31) / 32 * 32) orelse return error.MemoryOutOfGas;
                frame.memory_size = @max(frame.memory_size, aligned);

                // Every byte lies below the checked, representable end of the range.
                const data = try frame.allocator.alloc(u8, len);
                for (data, 0..) |*byte, i| {
                    byte.* = frame.readMemory(@intCast(start + i));
                }

                // Compute Keccak-256 hash using std library
                var hash_bytes: [32]u8 = undefined;
                std.crypto.hash.sha3.Keccak256.hash(data, &hash_bytes, .{});

                // Convert hash bytes to u256 (big-endian)
                const hash_u256 = std.mem.readInt(u256, &hash_bytes, .big);
                try frame.pushStack(hash_u256);
                frame.pc += 1;
            }
        }
    };
}
