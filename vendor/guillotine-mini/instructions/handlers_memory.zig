/// Memory opcode handlers for the EVM
const std = @import("std");
const primitives = @import("primitives");
const GasConstants = primitives.GasConstants;

/// Helper function for u32 addition with overflow check
fn add_u32(a: u32, b: u32) error{OutOfBounds}!u32 {
    return std.math.add(u32, a, b) catch error.OutOfBounds;
}

/// Helper function to calculate word-aligned size
fn wordAlignedSize(byte_size: u64) u64 {
    return ((byte_size + 31) / 32) * 32;
}

/// REVM first converts an operand to a host index. A valid index wider
/// than the frame address space fails expansion instead of conversion.
fn fixedOffset(offset: u256) error{ InvalidOperandOutOfGas, MemoryOutOfGas }!u32 {
    const index = std.math.cast(usize, offset) orelse return error.InvalidOperandOutOfGas;
    return std.math.cast(u32, index) orelse error.MemoryOutOfGas;
}

/// Handlers struct - provides memory operation handlers for a Frame type
/// The FrameType must have methods: consumeGas, popStack, pushStack, readMemory, writeMemory,
/// memoryExpansionCost, and fields: pc, memory_size, allocator, address, is_static
pub fn Handlers(FrameType: type) type {
    return struct {
        /// MLOAD opcode (0x51) - Load word from memory
        pub fn mload(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasFastestStep);
            const offset = try frame.popStack();
            const off = try fixedOffset(offset);

            // Charge memory expansion for reading 32 bytes
            const end_bytes: u64 = @as(u64, off) + 32;
            const mem_cost = frame.memoryExpansionCost(end_bytes);
            try frame.consumeMemoryGas(mem_cost);
            const aligned_size = wordAlignedSize(end_bytes);
            const aligned_size_u32 = std.math.cast(u32, aligned_size) orelse return error.OutOfBounds;
            if (aligned_size_u32 > frame.memory_size) frame.memory_size = aligned_size_u32;

            // Read word from memory
            var result: u256 = 0;
            var idx: u32 = 0;
            while (idx < 32) : (idx += 1) {
                const addr = try add_u32(off, idx);
                const byte = frame.readMemory(addr);
                result = (result << 8) | byte;
            }
            try frame.pushStack(result);
            frame.pc += 1;
        }

        /// MSTORE opcode (0x52) - Save word to memory
        pub fn mstore(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasFastestStep);
            const offset = try frame.popStack();
            const value = try frame.popStack();

            const off = try fixedOffset(offset);

            // Charge memory expansion for writing 32 bytes
            const end_bytes: u64 = @as(u64, off) + 32;
            const mem_cost = frame.memoryExpansionCost(end_bytes);
            try frame.consumeMemoryGas(mem_cost);

            // Write word to memory
            var idx: u32 = 0;
            while (idx < 32) : (idx += 1) {
                const byte = @as(u8, @truncate(value >> @intCast((31 - idx) * 8)));
                const addr = try add_u32(off, idx);
                try frame.writeMemory(addr, byte);
            }
            frame.pc += 1;
        }

        /// MSTORE8 opcode (0x53) - Save byte to memory
        pub fn mstore8(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasFastestStep);
            const offset = try frame.popStack();
            const value = try frame.popStack();

            const off = try fixedOffset(offset);
            const end_bytes: u64 = @as(u64, off) + 1;
            const mem_cost = frame.memoryExpansionCost(end_bytes);
            try frame.consumeMemoryGas(mem_cost);
            const byte_value = @as(u8, @truncate(value));
            try frame.writeMemory(off, byte_value);
            frame.pc += 1;
        }

        /// MSIZE opcode (0x59) - Get size of active memory in bytes
        pub fn msize(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasQuickStep);
            // Memory size is already tracked as word-aligned in memory_size field
            try frame.pushStack(frame.memory_size);
            frame.pc += 1;
        }

        /// MCOPY opcode (0x5e) - Copy memory (EIP-5656, Cancun+)
        pub fn mcopy(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();
            // EIP-5656: MCOPY was introduced in Cancun hardfork
            if (evm.hardfork.isBefore(.CANCUN)) return error.InvalidOpcode;

            // Stack order (top to bottom): dest, src, len
            // Pop order: dest (first), src (second), len (third)
            const dest = try frame.popStack();
            const src = try frame.popStack();
            const len = std.math.cast(usize, try frame.popStack()) orelse return error.InvalidOperandOutOfGas;

            // Charge the copy before inspecting either offset. Avoid overflow
            // in ceil(len / 32) even for the largest machine word.
            const words = @as(u64, len / 32) + @intFromBool(len % 32 != 0);
            try frame.consumeGas(GasConstants.GasFastestStep + GasConstants.CopyGas * words);
            if (len == 0) {
                frame.pc += 1;
                return;
            }

            // Both offsets must fit before either range can exhaust memory gas.
            const dest_index = std.math.cast(usize, dest) orelse return error.InvalidOperandOutOfGas;
            const src_index = std.math.cast(usize, src) orelse return error.InvalidOperandOutOfGas;
            const max_end = @as(u64, @max(dest_index, src_index)) +| len;
            try frame.consumeMemoryGas(frame.memoryExpansionCost(max_end));
            const dest_u32 = std.math.cast(u32, dest_index) orelse return error.MemoryOutOfGas;
            const src_u32 = std.math.cast(u32, src_index) orelse return error.MemoryOutOfGas;
            const len_u32 = std.math.cast(u32, len) orelse return error.MemoryOutOfGas;
            const required_size_u32 = std.math.cast(u32, wordAlignedSize(max_end)) orelse return error.MemoryOutOfGas;
            if (required_size_u32 > frame.memory_size) {
                frame.memory_size = required_size_u32;
            }

            // Copy via temporary buffer to handle overlapping regions
            const tmp = try frame.allocator.alloc(u8, len_u32);
            // No defer free needed with arena allocator

            var i: u32 = 0;
            while (i < len_u32) : (i += 1) {
                const s = try add_u32(src_u32, i);
                tmp[i] = frame.readMemory(s);
            }
            i = 0;
            while (i < len_u32) : (i += 1) {
                const d = try add_u32(dest_u32, i);
                try frame.writeMemory(d, tmp[i]);
            }

            frame.pc += 1;
        }
    };
}
