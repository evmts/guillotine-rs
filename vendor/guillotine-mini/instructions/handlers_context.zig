/// Execution context opcode handlers for the EVM
const std = @import("std");
const padded = @import("../padded_read.zig");
const primitives = @import("primitives");
const GasConstants = primitives.GasConstants;
const Address = primitives.Address;

/// Handlers struct - provides execution context operation handlers for a Frame type
/// The FrameType must have methods: consumeGas, popStack, pushStack, writeMemory, readMemory
/// and fields: pc, address, caller, value, calldata, bytecode, return_data, hardfork
pub fn Handlers(FrameType: type) type {
    return struct {
        /// Helper function to add two u32 values with overflow checking
        inline fn add_u32(a: u32, b: u32) FrameType.EvmError!u32 {
            return std.math.add(u32, a, b) catch return error.OutOfBounds;
        }

        /// Calculate number of 32-byte words needed for size bytes
        fn wordCount(size: u64) u64 {
            // Round up without adding to a potentially full-width length.
            return size / 32 + @intFromBool(size % 32 != 0);
        }

        /// Calculate word-aligned memory size for EVM compliance
        fn wordAlignedSize(bytes: u64) u32 {
            const words = wordCount(bytes);
            return @intCast(words * 32);
        }

        /// ADDRESS opcode (0x30) - Get address of currently executing account
        pub fn address(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasQuickStep);
            const addr_u256 = primitives.Address.toU256(frame.address);
            try frame.pushStack(addr_u256);
            frame.pc += 1;
        }

        /// BALANCE opcode (0x31) - Get balance of an account
        pub fn balance(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();
            const addr_int = try frame.popStack();
            var addr_bytes: [20]u8 = undefined;
            var i: usize = 0;
            while (i < 20) : (i += 1) {
                addr_bytes[19 - i] = @as(u8, @truncate(addr_int >> @intCast(i * 8)));
            }
            const addr = Address{ .bytes = addr_bytes };

            // Gas cost: hardfork-aware
            // Berlin+: cold/warm access (2600/100)
            // Istanbul-Berlin: 700 gas (EIP-1884)
            // Tangerine Whistle-Petersburg: 400 gas
            // Pre-Tangerine Whistle: 20 gas
            const access_cost: u64 = if (evm.hardfork.isAtLeast(.BERLIN))
                try evm.accessAddress(addr)
            else if (evm.hardfork.isAtLeast(.ISTANBUL))
                @as(u64, 700)
            else if (evm.hardfork.isAtLeast(.TANGERINE_WHISTLE))
                @as(u64, 400)
            else
                @as(u64, 20);
            try frame.consumeGas(access_cost);
            try evm.loadAccount(addr);
            const bal = evm.get_balance(addr);
            try frame.pushStack(bal);
            frame.pc += 1;
        }

        /// ORIGIN opcode (0x32) - Get execution origination address
        pub fn origin(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();
            try frame.consumeGas(GasConstants.GasQuickStep);
            const origin_u256 = primitives.Address.toU256(evm.origin);
            try frame.pushStack(origin_u256);
            frame.pc += 1;
        }

        /// CALLER opcode (0x33) - Get caller address
        pub fn caller(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasQuickStep);
            const caller_u256 = primitives.Address.toU256(frame.caller);
            try frame.pushStack(caller_u256);
            frame.pc += 1;
        }

        /// CALLVALUE opcode (0x34) - Get deposited value by instruction/transaction responsible for this execution
        pub fn callvalue(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasQuickStep);
            try frame.pushStack(frame.value);
            frame.pc += 1;
        }

        /// CALLDATALOAD opcode (0x35) - Get input data of current environment
        pub fn calldataload(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasFastestStep);
            const offset = try frame.popStack();
            try frame.pushStack(padded.word(frame.calldata, offset));
            frame.pc += 1;
        }

        /// CALLDATASIZE opcode (0x36) - Get size of input data in current environment
        pub fn calldatasize(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasQuickStep);
            try frame.pushStack(frame.calldata.len);
            frame.pc += 1;
        }

        /// CALLDATACOPY opcode (0x37) - Copy input data in current environment to memory
        pub fn calldatacopy(frame: *FrameType) FrameType.EvmError!void {
            return copyPadded(frame, frame.calldata);
        }

        const CopyRange = struct { dest: u32, len: u32 };

        /// For zero-padded sources only. REVM converts the length, charges
        /// the copy, then checks the destination for nonempty ranges.
        fn chargeCopy(frame: *FrameType, dest_offset: u256, length: u256, base: u64) FrameType.EvmError!CopyRange {
            const len = std.math.cast(usize, length) orelse return error.InvalidOperandOutOfGas;
            try frame.consumeGas(base + GasConstants.CopyGas * wordCount(len));
            if (len == 0) return .{ .dest = 0, .len = 0 };

            const dest = std.math.cast(usize, dest_offset) orelse return error.InvalidOperandOutOfGas;
            const end = @as(u64, dest) +| len;
            try frame.consumeMemoryGas(frame.memoryExpansionCost(end));
            return .{
                .dest = std.math.cast(u32, dest) orelse return error.MemoryOutOfGas,
                .len = std.math.cast(u32, len) orelse return error.MemoryOutOfGas,
            };
        }

        fn writePadded(frame: *FrameType, range: CopyRange, source: []const u8, offset: u256) FrameType.EvmError!void {
            const src = padded.suffix(source, offset);
            var i: u32 = 0;
            while (i < range.len) : (i += 1) {
                try frame.writeMemory(try add_u32(range.dest, i), padded.byte(src, i));
            }
        }

        fn copyPadded(frame: *FrameType, source: []const u8) FrameType.EvmError!void {
            const dest_offset = try frame.popStack();
            const offset = try frame.popStack();
            const length = try frame.popStack();
            const range = try chargeCopy(frame, dest_offset, length, GasConstants.GasFastestStep);
            if (range.len != 0) try writePadded(frame, range, source, offset);
            frame.pc += 1;
        }

        /// CODESIZE opcode (0x38) - Get size of code running in current environment
        pub fn codesize(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasQuickStep);
            try frame.pushStack(frame.bytecode.len());
            frame.pc += 1;
        }

        /// CODECOPY opcode (0x39) - Copy code running in current environment to memory
        pub fn codecopy(frame: *FrameType) FrameType.EvmError!void {
            return copyPadded(frame, frame.bytecode.code);
        }

        /// GASPRICE opcode (0x3a) - Get price of gas in current environment
        pub fn gasprice(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();
            try frame.consumeGas(GasConstants.GasQuickStep);
            try frame.pushStack(evm.gas_price);
            frame.pc += 1;
        }

        // External inspection reads the stored bytes, not the executable code
        // reached by following an EIP-7702 delegation.
        fn externalCode(frame: *FrameType, addr: Address) FrameType.EvmError![]const u8 {
            const evm = frame.getEvm();
            try evm.loadAccount(addr);
            if (evm.host) |host| return host.getCode(addr);
            return evm.code.get(addr) orelse &[_]u8{};
        }

        /// EXTCODESIZE opcode (0x3b) - Get size of an account's code
        pub fn extcodesize(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();
            // Get code size of external account
            const addr_int = try frame.popStack();
            const ext_addr = primitives.Address.fromU256(addr_int);

            // Gas cost: hardfork-aware
            // Berlin+: cold/warm access (2600/100)
            // Tangerine Whistle-Berlin: 700 gas (EIP-150)
            // Pre-Tangerine Whistle: 20 gas
            const access_cost: u64 = if (evm.hardfork.isAtLeast(.BERLIN))
                try evm.accessAddress(ext_addr)
            else if (evm.hardfork.isAtLeast(.TANGERINE_WHISTLE))
                @as(u64, 700)
            else
                @as(u64, 20);
            try frame.consumeGas(access_cost);

            const code = try externalCode(frame, ext_addr);
            try frame.pushStack(code.len);
            frame.pc += 1;
        }

        /// EXTCODECOPY opcode (0x3c) - Copy an account's code to memory
        pub fn extcodecopy(frame: *FrameType) FrameType.EvmError!void {
            const ext_addr = primitives.Address.fromU256(try frame.popStack());
            const dest_offset = try frame.popStack();
            const offset = try frame.popStack();
            const size = try frame.popStack();

            const range = try chargeCopy(frame, dest_offset, size, 0);
            // External access follows expansion and is charged even for
            // an empty copy. The stored bytes are needed only for writes.
            const access_cost = try frame.externalAccountGasCost(ext_addr);
            try frame.consumeGas(access_cost);
            if (range.len != 0) {
                const code = try externalCode(frame, ext_addr);
                try writePadded(frame, range, code, offset);
            }
            frame.pc += 1;
        }

        /// RETURNDATASIZE opcode (0x3d) - Get size of output data from the previous call
        pub fn returndatasize(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();
            // EIP-211: RETURNDATASIZE was introduced in Byzantium hardfork
            if (evm.hardfork.isBefore(.BYZANTIUM)) return error.InvalidOpcode;

            try frame.consumeGas(GasConstants.GasQuickStep);
            try frame.pushStack(frame.return_data.len);
            frame.pc += 1;
        }

        /// RETURNDATACOPY opcode (0x3e) - Copy output data from the previous call to memory
        pub fn returndatacopy(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();
            // EIP-211: RETURNDATACOPY was introduced in Byzantium hardfork
            if (evm.hardfork.isBefore(.BYZANTIUM)) return error.InvalidOpcode;

            const dest_offset = try frame.popStack();
            const offset = try frame.popStack();
            const length = try frame.popStack();

            // REVM checks the source before charging for the copy. Even an
            // empty range must start at or before the end of the return data.
            const len_usize = std.math.cast(usize, length) orelse return error.InvalidOperandOutOfGas;
            const src_usize = std.math.cast(usize, offset) orelse return error.ReturnDataOutOfOffset;
            const available = frame.return_data.len;
            if (src_usize > available or len_usize > available - src_usize) {
                return error.ReturnDataOutOfOffset;
            }

            const copy_cost = GasConstants.CopyGas * wordCount(len_usize);
            try frame.consumeGas(GasConstants.GasFastestStep +| copy_cost);
            if (len_usize == 0) {
                frame.pc += 1;
                return;
            }

            // Distinguish a non-indexable operand from an index which
            // cannot fit in the native frame's memory budget.
            const dest = std.math.cast(usize, dest_offset) orelse return error.InvalidOperandOutOfGas;
            const end_bytes_ret = @as(u64, dest) +| len_usize;
            try frame.consumeMemoryGas(frame.memoryExpansionCost(end_bytes_ret));
            const dest_off = std.math.cast(u32, dest) orelse return error.MemoryOutOfGas;
            const len = std.math.cast(u32, len_usize) orelse return error.MemoryOutOfGas;

            // Update memory size after charging for expansion
            const aligned_ret = wordAlignedSize(end_bytes_ret);
            if (aligned_ret > frame.memory_size) frame.memory_size = aligned_ret;

            // Copy return data to memory
            var i: u32 = 0;
            while (i < len) : (i += 1) {
                const src_idx = src_usize + i;
                const byte = frame.return_data[src_idx];
                const dst_idx = try add_u32(dest_off, i);
                try frame.writeMemory(dst_idx, byte);
            }
            frame.pc += 1;
        }

        /// EXTCODEHASH opcode (0x3f) - Get hash of an account's code
        pub fn extcodehash(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();
            // EIP-1052: EXTCODEHASH opcode was introduced in Constantinople hardfork
            if (evm.hardfork.isBefore(.CONSTANTINOPLE)) return error.InvalidOpcode;

            // Get code hash of external account
            const addr_int = try frame.popStack();
            const ext_addr = primitives.Address.fromU256(addr_int);

            // Gas cost: hardfork-aware
            // Berlin+: cold/warm access (2600/100)
            // Istanbul-Berlin: 700 gas (EIP-1884)
            // Constantinople-Petersburg: 400 gas
            const access_cost: u64 = if (evm.hardfork.isAtLeast(.BERLIN))
                try evm.accessAddress(ext_addr)
            else if (evm.hardfork.isAtLeast(.ISTANBUL))
                @as(u64, 700)
            else
                @as(u64, 400);
            try frame.consumeGas(access_cost);

            // Hash the stored bytes, including an EIP-7702 designation. EIP-1052
            // returns zero for an account that is missing or empty.
            const code = try externalCode(frame, ext_addr);
            const missing = code.len == 0 and evm.get_balance(ext_addr) == 0 and evm.getNonce(ext_addr) == 0;
            try frame.pushStack(if (missing) 0 else try evm.codeHash(code));
            frame.pc += 1;
        }

        /// GAS opcode (0x5a) - Get the amount of available gas
        pub fn gas(frame: *FrameType) FrameType.EvmError!void {
            try frame.consumeGas(GasConstants.GasQuickStep);
            try frame.pushStack(@intCast(frame.gas_remaining));
            frame.pc += 1;
        }
    };
}
