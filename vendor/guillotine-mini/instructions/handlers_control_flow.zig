/// Control flow opcode handlers for the EVM
const std = @import("std");
const primitives = @import("primitives");
const GasConstants = primitives.GasConstants;

/// Handlers struct - provides control flow operation handlers for a Frame type
/// The FrameType must have methods: consumeGas, popStack, pushStack, readMemory
/// and fields: pc (program counter), stopped, reverted, bytecode (with isValidJumpDest),
/// output, memory_size, allocator, evm_ptr
pub fn Handlers(FrameType: type) type {
    return struct {
        /// STOP opcode (0x00) - Halts execution
        pub fn stop(frame: *FrameType) FrameType.EvmError!void {
            frame.stopped = true;
            return;
        }

        /// JUMP opcode (0x56) - Unconditional jump
        pub fn jump(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasMidStep);
            const dest = try frame.popStack();
            const dest_pc = std.math.cast(u32, dest) orelse return error.OutOfBounds;

            // Validate jump destination
            if (!frame.bytecode.isValidJumpDest(dest_pc)) return error.InvalidJump;

            frame.pc = dest_pc;
        }

        /// JUMPI opcode (0x57) - Conditional jump
        pub fn jumpi(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasSlowStep);
            const dest = try frame.popStack();
            const condition = try frame.popStack();

            if (condition != 0) {
                const dest_pc = std.math.cast(u32, dest) orelse return error.OutOfBounds;

                // Validate jump destination
                if (!frame.bytecode.isValidJumpDest(dest_pc)) return error.InvalidJump;

                frame.pc = dest_pc;
            } else {
                frame.pc += 1;
            }
        }

        /// JUMPDEST opcode (0x5b) - Jump destination marker
        pub fn jumpdest(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.JumpdestGas);
            frame.pc += 1;
        }

        /// PC opcode (0x58) - Get program counter
        pub fn pc(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasQuickStep);
            try frame.pushStack(frame.pc);
            frame.pc += 1;
        }

        /// RETURN and REVERT read the same memory range. An exception
        /// during that read must not set either completion flag.
        fn readOutput(frame: *FrameType) FrameType.EvmError!void {
            const offset = try frame.popStack();
            const length = try frame.popStack();
            const len = std.math.cast(usize, length) orelse return error.InvalidOperandOutOfGas;
            if (len == 0) return;

            const off = std.math.cast(usize, offset) orelse return error.InvalidOperandOutOfGas;
            const end = @as(u64, off) +| len;
            try frame.consumeMemoryGas(frame.memoryExpansionCost(end));

            // Only narrow after charging expansion. A range beyond the
            // native address space is a memory failure, not a bad operand.
            const end32 = std.math.cast(u32, end) orelse return error.MemoryOutOfGas;
            const aligned = std.math.cast(u32, (@as(u64, end32) + 31) / 32 * 32) orelse return error.MemoryOutOfGas;
            frame.memory_size = @max(frame.memory_size, aligned);

            frame.output = try frame.allocator.alloc(u8, len);
            for (frame.output, 0..) |*byte, i| {
                byte.* = frame.readMemory(@intCast(off + i));
            }
        }

        /// RETURN opcode (0xf3) - Halt execution and return output data
        pub fn ret(frame: *FrameType) FrameType.EvmError!void {
            try readOutput(frame);
            frame.stopped = true;
        }

        /// REVERT opcode (0xfd) - Halt execution and revert state changes
        pub fn revert(frame: *FrameType) FrameType.EvmError!void {
            if (frame.getEvm().hardfork.isBefore(.BYZANTIUM)) return error.InvalidOpcode;
            try readOutput(frame);
            frame.reverted = true;
        }
    };
}
