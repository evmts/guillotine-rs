/// Log opcode handlers for the EVM (LOG0-LOG4)
const std = @import("std");
const primitives = @import("primitives");
const GasConstants = primitives.GasConstants;
const call_result = @import("../call_result.zig");

/// A charge above u64 also exceeds any frame's signed gas balance.
inline fn logGasCost(topic_count: u8, data_size: u64) u64 {
    const topics = @as(u64, topic_count) * GasConstants.LogTopicGas;
    return (GasConstants.LogGas + topics) +| (data_size *| GasConstants.LogDataGas);
}

/// Handlers struct - provides log operation handlers for a Frame type
/// The FrameType must have methods: consumeGas, popStack, memoryExpansionCost
/// and fields: pc, memory_size, is_static
pub fn Handlers(FrameType: type) type {
    return struct {
        /// LOG0-LOG4 opcodes (0xa0-0xa4) - Emit log entries with 0-4 indexed topics
        /// Takes opcode as parameter to determine topic count (0xa0=LOG0, 0xa1=LOG1, etc.)
        pub fn log(frame: *FrameType, opcode: u8) FrameType.EvmError!void {
            // EIP-214: LOG opcodes cannot be executed in static call context
            if (frame.is_static) return error.StaticCallViolation;

            const topic_count = opcode - 0xa0;
            const offset = try frame.popStack();
            const length = try frame.popStack();

            // REVM charges for topics and data before reading a nonempty
            // offset. Empty logs still pay for and emit their topics.
            const len = std.math.cast(usize, length) orelse return error.InvalidOperandOutOfGas;
            try frame.consumeGas(logGasCost(topic_count, len));
            var start: u32 = 0;
            if (len != 0) {
                const off = std.math.cast(usize, offset) orelse return error.InvalidOperandOutOfGas;
                const end = @as(u64, off) +| len;
                try frame.consumeMemoryGas(frame.memoryExpansionCost(end));

                const end32 = std.math.cast(u32, end) orelse return error.MemoryOutOfGas;
                const aligned = std.math.cast(u32, (@as(u64, end32) + 31) / 32 * 32) orelse return error.MemoryOutOfGas;
                frame.memory_size = @max(frame.memory_size, aligned);
                start = @intCast(off);
            }

            const evm = frame.getEvm();

            // Read topics (store them so we can add to log)
            const topics_len: usize = topic_count;
            var topics_tmp: [4]u256 = undefined; // max 4 topics
            var ti: usize = 0;
            while (ti < topics_len) : (ti += 1) {
                topics_tmp[ti] = try frame.popStack();
            }

            // Read data from memory
            var data_slice: []u8 = &[_]u8{};
            if (len != 0) {
                data_slice = try evm.arena.allocator().alloc(u8, len);
                for (data_slice, 0..) |*byte, i| {
                    byte.* = frame.readMemory(start + @as(u32, @intCast(i)));
                }
            }

            // Allocate topics in arena and copy (reverse order if needed)
            var topics_slice: []u256 = &[_]u256{};
            if (topics_len > 0) {
                const alloc = evm.arena.allocator();
                const topics_buf = try alloc.alloc(u256, topics_len);
                var k: usize = 0;
                while (k < topics_len) : (k += 1) {
                    topics_buf[k] = topics_tmp[k];
                }
                topics_slice = topics_buf;
            }

            // Append log to EVM logs buffer
            const log_entry = call_result.Log{
                .address = frame.address,
                .topics = topics_slice,
                .data = data_slice,
            };
            try evm.logs.append(evm.arena.allocator(), log_entry);

            frame.pc += 1;
        }
    };
}
