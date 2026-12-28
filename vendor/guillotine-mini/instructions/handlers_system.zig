/// System opcode handlers for the EVM (CALL, CREATE, SELFDESTRUCT)
const std = @import("std");
const primitives = @import("primitives");
const GasConstants = primitives.GasConstants;
const Address = primitives.Address.Address;

/// Handlers struct - provides system operation handlers for a Frame type
/// The FrameType must have methods: getEvm, consumeGas, popStack, pushStack
/// and fields appropriate for system operations
pub fn Handlers(FrameType: type) type {
    const CallParams = FrameType.EvmType.CallParams;

    return struct {
        /// CALL and SELFDESTRUCT consult an already loaded destination.
        /// Before EIP-161 a present empty account counts as existing. After
        /// that fork a zero-value transfer never incurs the surcharge.
        fn chargesNewAccount(evm: *FrameType.EvmType, target: Address, value: u256) bool {
            const legacy = evm.hardfork.isBefore(.SPURIOUS_DRAGON);
            if (!legacy and value == 0) return false;
            if (evm.host) |h| {
                return h.getBalance(target) == 0 and h.getNonce(target) == 0 and h.getCode(target).len == 0;
            }
            if (legacy) return !evm.balances.contains(target);
            // Inspect stored code, not the code a delegation would execute.
            return evm.get_balance(target) == 0 and evm.getNonce(target) == 0 and
                (if (evm.code.get(target)) |code| code.len == 0 else true);
        }

        /// EIP-150 raised the flat call cost. From Berlin on the access
        /// list manager charges the full warm or cold account access cost.
        fn flatCallCost(fork: primitives.Hardfork) u64 {
            if (fork.isAtLeast(.BERLIN)) return 0;
            return if (fork.isBefore(.TANGERINE_WHISTLE)) GasConstants.CallGas else 700;
        }

        /// Helper functions
        inline fn wordCount(bytes: u64) u64 {
            return (bytes + 31) / 32;
        }

        const MemoryRange = struct {
            start: u32 = 0,
            len: u32 = 0,

            /// The callee borrows this range. The caller is suspended until it
            /// returns, so nothing can write or move the memory meanwhile.
            fn read(self: MemoryRange, frame: *FrameType) FrameType.EvmError![]const u8 {
                if (self.len == 0) return &.{};
                return frame.memorySlice(self.start, self.len);
            }

            fn write(self: MemoryRange, frame: *FrameType, data: []const u8) FrameType.EvmError!void {
                // A short result leaves the rest of the caller's memory untouched.
                for (data[0..@min(self.len, data.len)], 0..) |byte, i| {
                    try frame.writeMemory(@intCast(self.start + i), byte);
                }
            }
        };

        // REVM validates the length and pays EIP-3860 before using a nonempty
        // offset. Both operations expand memory before CREATE2 reads its salt.
        fn initRange(frame: *FrameType, offset: u256, length: u256) FrameType.EvmError!MemoryRange {
            const len = std.math.cast(usize, length) orelse return error.InvalidOperandOutOfGas;
            if (len == 0) return .{};
            if (frame.hardfork.isAtLeast(.SHANGHAI)) {
                if (len > GasConstants.MaxInitcodeSize) return error.CreateInitCodeSizeLimit;
                try frame.consumeGas(frame.initCodeGasCost(@intCast(len)));
            }

            return expandRange(frame, offset, len);
        }

        fn expandRange(frame: *FrameType, offset: u256, len: usize) FrameType.EvmError!MemoryRange {
            if (len == 0) return .{};
            const start = std.math.cast(usize, offset) orelse return error.InvalidOperandOutOfGas;
            const end = @as(u64, start) +| len;
            try frame.consumeMemoryGas(frame.memoryExpansionCost(end));
            const end32 = std.math.cast(u32, end) orelse return error.MemoryOutOfGas;
            const aligned = std.math.cast(u32, (@as(u64, end32) + 31) / 32 * 32) orelse return error.MemoryOutOfGas;
            frame.memory_size = @max(frame.memory_size, aligned);
            return .{ .start = @intCast(start), .len = @intCast(len) };
        }

        // REVM expands the input before validating the output. Updating
        // memory_size between the two charges bills overlapping words once.
        fn callRange(frame: *FrameType, offset: u256, length: u256) FrameType.EvmError!MemoryRange {
            const len = std.math.cast(usize, length) orelse return error.InvalidOperandOutOfGas;
            return expandRange(frame, offset, len);
        }

        /// CREATE opcode (0xf0) - Create a new contract
        pub fn create(frame: *FrameType) FrameType.EvmError!void {
            // EIP-214: CREATE cannot be executed in static call context
            if (frame.is_static) return error.StaticCallViolation;

            // Clear return_data at the start (per Python reference implementation)
            frame.return_data = &[_]u8{};

            const value = try frame.popStack();
            const offset = try frame.popStack();
            const length = try frame.popStack();
            const range = try initRange(frame, offset, length);
            try frame.consumeGas(GasConstants.CreateGas);
            const init_code = try range.read(frame);

            const evm = frame.getEvm();

            // Calculate available gas
            const remaining_gas = @as(u64, @intCast(@max(frame.gas_remaining, 0)));
            // EIP-150: all but 1/64th (introduced in Tangerine Whistle)
            // Before EIP-150: forward all remaining gas
            const max_gas = if (evm.hardfork.isAtLeast(.TANGERINE_WHISTLE))
                remaining_gas - (remaining_gas / 64)
            else
                remaining_gas;

            // Perform CREATE
            const result = try evm.inner_create(value, init_code, max_gas, null);

            // Update gas
            const gas_used = max_gas - result.gas_left;
            // Safely cast gas_used - if it exceeds i64::MAX, clamp gas_remaining to 0
            const gas_used_i64 = std.math.cast(i64, gas_used) orelse {
                frame.gas_remaining = 0;
                return error.OutOfGas;
            };
            frame.gas_remaining -= gas_used_i64;

            // Set return_data according to CREATE semantics:
            // - On success: return_data is empty
            // - On failure: return_data is the child's output
            if (result.success) {
                frame.return_data = &[_]u8{};
            } else {
                frame.return_data = result.output;
            }

            // Push address onto stack (0 if failed)
            const addr_u256 = if (result.success) blk: {
                var val: u256 = 0;
                for (result.address.bytes) |b| {
                    val = (val << 8) | b;
                }
                break :blk val;
            } else 0;
            try frame.pushStack(addr_u256);

            frame.pc += 1;
        }

        /// EIP-7702 (Prague+): calling an account with a designation also pays
        /// the warm or cold access cost of its target. Stop before the database
        /// load if the frame cannot pay `cost`, the charges known so far.
        fn delegateCost(frame: *FrameType, address: Address, cost: u64) FrameType.EvmError!u64 {
            const evm = frame.getEvm();
            if (evm.hardfork.isBefore(.PRAGUE)) return 0;
            if (frame.gas_remaining < cost) return error.OutOfGas;
            try evm.loadAccount(address);
            return try evm.accessAddress(evm.delegate(address) orelse return 0);
        }

        /// CALL opcode (0xf1) - Message call into an account
        pub fn call(frame: *FrameType) FrameType.EvmError!void {
            // Pop all 7 arguments
            const gas = try frame.popStack();
            const address_u256 = try frame.popStack();
            const value_arg = try frame.popStack();
            const in_offset = try frame.popStack();
            const in_length = try frame.popStack();
            const out_offset = try frame.popStack();
            const out_length = try frame.popStack();

            // EIP-214: CALL with non-zero value cannot be executed in static call context
            if (frame.is_static and value_arg > 0) return error.StaticCallViolation;

            const input = try callRange(frame, in_offset, in_length);
            const output = try callRange(frame, out_offset, out_length);

            // Convert address
            var addr_bytes: [20]u8 = undefined;
            var i: usize = 0;
            while (i < 20) : (i += 1) {
                addr_bytes[19 - i] = @as(u8, @truncate(address_u256 >> @intCast(i * 8)));
            }
            const call_address = Address{ .bytes = addr_bytes };

            const evm = frame.getEvm();

            var gas_cost = flatCallCost(evm.hardfork);

            if (value_arg > 0) gas_cost += GasConstants.CallValueTransferGas;
            const legacy = evm.hardfork.isBefore(.SPURIOUS_DRAGON);
            if (legacy or value_arg > 0) {
                try evm.loadAccount(call_address);
                if (chargesNewAccount(evm, call_address, value_arg)) gas_cost += GasConstants.CallNewAccountGas;
            }
            // EIP-2929 (Berlin+): access target account (warm/cold)
            // Returns 0 for pre-Berlin, 100 for warm, 2600 for cold in Berlin+
            const access_cost = try evm.accessAddress(call_address);
            gas_cost += access_cost;
            gas_cost += try delegateCost(frame, call_address, gas_cost);

            // Calculate available gas BEFORE charging (per Python execution-specs)
            // Python: gas = min(gas, max_message_call_gas(gas_left_after_expansion - extra_gas))
            // We simulate the post-charge state to calculate max forwardable gas
            const gas_limit = if (gas > std.math.maxInt(u64)) std.math.maxInt(u64) else @as(u64, @intCast(gas));
            const remaining_gas_before_charge = @as(u64, @intCast(@max(frame.gas_remaining, 0)));
            // Subtract the cost we're about to charge to get the "would-be" remaining gas
            const gas_after_charge = if (remaining_gas_before_charge >= gas_cost)
                remaining_gas_before_charge - gas_cost
            else
                0;
            // EIP-150: all but 1/64th (introduced in Tangerine Whistle)
            // Before EIP-150 the requested gas is charged in full, so asking
            // for more than remains runs out of gas.
            const max_gas = if (evm.hardfork.isAtLeast(.TANGERINE_WHISTLE))
                gas_after_charge - (gas_after_charge / 64)
            else
                gas_limit;
            const available_gas_without_stipend = @min(gas_limit, max_gas);

            // Add gas stipend for value transfers (stipend is free, caller doesn't pay for it)
            const available_gas = if (value_arg > 0)
                available_gas_without_stipend +| GasConstants.CallStipend
            else
                available_gas_without_stipend;

            // NOW charge the total cost (extra costs + forwardable gas)
            // Per Python: charge_gas(evm, message_call_gas.cost + extend_memory.cost)
            // where message_call_gas.cost = gas + extra_gas
            const total_cost = gas_cost +| available_gas_without_stipend;
            try frame.consumeGas(total_cost);

            const input_data = try input.read(frame);
            // Perform the inner call (regular CALL)
            const params = CallParams{ .call = .{
                .caller = frame.address,
                .to = call_address,
                .value = value_arg,
                .input = input_data,
                .gas = available_gas,
            } };
            const result = evm.inner_call(params);

            try output.write(frame, result.output);

            // Store return data
            frame.return_data = result.output;

            // Push success status
            const success_val: u256 = if (result.success) 1 else 0;
            try frame.pushStack(success_val);

            // Refund unused gas (including any unused stipend)
            // Per Python: evm.gas_left += child_evm.gas_left
            // Cap refund at available_gas to prevent overflow if child somehow returns more than allocated
            const gas_to_refund = @min(result.gas_left, available_gas);
            const gas_to_refund_i64 = std.math.cast(i64, gas_to_refund) orelse std.math.maxInt(i64);
            frame.gas_remaining = @min(frame.gas_remaining + gas_to_refund_i64, std.math.maxInt(i64));

            frame.pc += 1;
        }

        /// CALLCODE opcode (0xf2) - Message call into this account with another account's code
        pub fn callcode(frame: *FrameType) FrameType.EvmError!void {
            // Similar to CALL but executes code in current context
            // Pop all 7 arguments
            const gas = try frame.popStack();
            const address_u256 = try frame.popStack();
            const value_arg = try frame.popStack();
            const in_offset = try frame.popStack();
            const in_length = try frame.popStack();
            const out_offset = try frame.popStack();
            const out_length = try frame.popStack();

            const input = try callRange(frame, in_offset, in_length);
            const output = try callRange(frame, out_offset, out_length);

            // Convert address
            var addr_bytes: [20]u8 = undefined;
            var i: usize = 0;
            while (i < 20) : (i += 1) {
                addr_bytes[19 - i] = @as(u8, @truncate(address_u256 >> @intCast(i * 8)));
            }
            const call_address = Address{ .bytes = addr_bytes };

            const evm = frame.getEvm();

            var gas_cost = flatCallCost(evm.hardfork);

            if (value_arg > 0) {
                gas_cost += GasConstants.CallValueTransferGas;
            }
            // EIP-2929 (Berlin+): access target account (warm/cold)
            // Returns 0 for pre-Berlin, 100 for warm, 2600 for cold in Berlin+
            const access_cost = try evm.accessAddress(call_address);
            gas_cost += access_cost;
            gas_cost += try delegateCost(frame, call_address, gas_cost);

            // Calculate available gas BEFORE charging (per Python execution-specs)
            const gas_limit = if (gas > std.math.maxInt(u64)) std.math.maxInt(u64) else @as(u64, @intCast(gas));
            const remaining_gas_before_charge = @as(u64, @intCast(@max(frame.gas_remaining, 0)));
            const gas_after_charge = if (remaining_gas_before_charge >= gas_cost)
                remaining_gas_before_charge - gas_cost
            else
                0;
            // EIP-150: all but 1/64th (introduced in Tangerine Whistle)
            // Before EIP-150 the requested gas is charged in full, so asking
            // for more than remains runs out of gas.
            const max_gas = if (evm.hardfork.isAtLeast(.TANGERINE_WHISTLE))
                gas_after_charge - (gas_after_charge / 64)
            else
                gas_limit;
            const available_gas_without_stipend = @min(gas_limit, max_gas);

            // Add gas stipend for value transfers (stipend is free, caller doesn't pay for it)
            const available_gas = if (value_arg > 0)
                available_gas_without_stipend +| GasConstants.CallStipend
            else
                available_gas_without_stipend;

            // NOW charge the total cost (extra costs + forwardable gas)
            // Per Python: charge_gas(evm, message_call_gas.cost + extend_memory.cost)
            // where message_call_gas.cost = gas + extra_gas
            const total_cost = gas_cost +| available_gas_without_stipend;
            try frame.consumeGas(total_cost);

            const input_data = try input.read(frame);
            // Perform the inner call (CALLCODE)
            const params = CallParams{ .callcode = .{
                .caller = frame.address,
                .to = call_address,
                .value = value_arg,
                .input = input_data,
                .gas = available_gas,
            } };
            const result = evm.inner_call(params);

            try output.write(frame, result.output);

            // Store return data
            frame.return_data = result.output;

            // Push success status
            try frame.pushStack(if (result.success) 1 else 0);

            // Refund unused gas (including any unused stipend)
            // Per Python: evm.gas_left += child_evm.gas_left
            // Cap refund at available_gas to prevent overflow if child somehow returns more than allocated
            const gas_to_refund = @min(result.gas_left, available_gas);
            const gas_to_refund_i64 = std.math.cast(i64, gas_to_refund) orelse std.math.maxInt(i64);
            frame.gas_remaining = @min(frame.gas_remaining + gas_to_refund_i64, std.math.maxInt(i64));

            frame.pc += 1;
        }

        /// DELEGATECALL opcode (0xf4) - Message call with another account's code, but keep current msg.sender and msg.value
        pub fn delegatecall(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();

            // EIP-7: DELEGATECALL was introduced in Homestead hardfork
            if (evm.hardfork.isBefore(.HOMESTEAD)) return error.InvalidOpcode;

            // Pop all 6 arguments (no value)
            const gas = try frame.popStack();
            const address_u256 = try frame.popStack();
            const in_offset = try frame.popStack();
            const in_length = try frame.popStack();
            const out_offset = try frame.popStack();
            const out_length = try frame.popStack();

            const input = try callRange(frame, in_offset, in_length);
            const output = try callRange(frame, out_offset, out_length);

            // Convert address
            var addr_bytes: [20]u8 = undefined;
            var i: usize = 0;
            while (i < 20) : (i += 1) {
                addr_bytes[19 - i] = @as(u8, @truncate(address_u256 >> @intCast(i * 8)));
            }
            const call_address = Address{ .bytes = addr_bytes };

            var gas_cost = flatCallCost(evm.hardfork);

            // EIP-2929 (Berlin+): access target account (warm/cold)
            // Returns 0 for pre-Berlin, 100 for warm, 2600 for cold in Berlin+
            const access_cost = try evm.accessAddress(call_address);
            gas_cost += access_cost;
            gas_cost += try delegateCost(frame, call_address, gas_cost);

            // Calculate available gas BEFORE charging (per Python execution-specs)
            const gas_limit = if (gas > std.math.maxInt(u64)) std.math.maxInt(u64) else @as(u64, @intCast(gas));
            const remaining_gas_before_charge = @as(u64, @intCast(@max(frame.gas_remaining, 0)));
            const gas_after_charge = if (remaining_gas_before_charge >= gas_cost)
                remaining_gas_before_charge - gas_cost
            else
                0;
            // EIP-150: all but 1/64th (introduced in Tangerine Whistle)
            // Before EIP-150 the requested gas is charged in full, so asking
            // for more than remains runs out of gas.
            const max_gas = if (evm.hardfork.isAtLeast(.TANGERINE_WHISTLE))
                gas_after_charge - (gas_after_charge / 64)
            else
                gas_limit;
            const available_gas = @min(gas_limit, max_gas);

            // NOW charge the total cost (base cost + forwarded gas)
            // Per Python: charge_gas(evm, message_call_gas.cost + extend_memory.cost)
            // where message_call_gas.cost = gas + extra_gas
            const total_cost = gas_cost +| available_gas;
            try frame.consumeGas(total_cost);

            const input_data = try input.read(frame);
            // Perform the inner call (DELEGATECALL)
            const params = CallParams{ .delegatecall = .{
                .caller = frame.caller,
                .to = call_address,
                .input = input_data,
                .gas = available_gas,
            } };
            const result = evm.inner_call(params);

            try output.write(frame, result.output);

            // Store return data
            frame.return_data = result.output;

            // Push success status
            try frame.pushStack(if (result.success) 1 else 0);

            // Refund unused gas
            // Per Python: evm.gas_left += child_evm.gas_left
            // Cap refund at available_gas to prevent overflow if child somehow returns more than allocated
            const gas_to_refund = @min(result.gas_left, available_gas);
            const gas_to_refund_i64 = std.math.cast(i64, gas_to_refund) orelse std.math.maxInt(i64);
            frame.gas_remaining = @min(frame.gas_remaining + gas_to_refund_i64, std.math.maxInt(i64));

            frame.pc += 1;
        }

        /// STATICCALL opcode (0xfa) - Static message call (no state modifications allowed)
        pub fn staticcall(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();

            // EIP-214: STATICCALL was introduced in Byzantium hardfork
            if (evm.hardfork.isBefore(.BYZANTIUM)) return error.InvalidOpcode;

            // Pop all 6 arguments (no value for static call)
            const gas = try frame.popStack();
            const address_u256 = try frame.popStack();
            const in_offset = try frame.popStack();
            const in_length = try frame.popStack();
            const out_offset = try frame.popStack();
            const out_length = try frame.popStack();

            const input = try callRange(frame, in_offset, in_length);
            const output = try callRange(frame, out_offset, out_length);

            // Convert address
            var addr_bytes: [20]u8 = undefined;
            var i: usize = 0;
            while (i < 20) : (i += 1) {
                addr_bytes[19 - i] = @as(u8, @truncate(address_u256 >> @intCast(i * 8)));
            }
            const call_address = Address{ .bytes = addr_bytes };

            var call_gas_cost = flatCallCost(evm.hardfork);

            // EIP-2929 (Berlin+): access target account (warm/cold)
            // Returns 0 for pre-Berlin, 100 for warm, 2600 for cold in Berlin+
            const access_cost = try evm.accessAddress(call_address);
            call_gas_cost += access_cost;
            call_gas_cost += try delegateCost(frame, call_address, call_gas_cost);

            // Calculate available gas BEFORE charging (per Python execution-specs)
            const gas_limit = if (gas > std.math.maxInt(u64)) std.math.maxInt(u64) else @as(u64, @intCast(gas));
            const remaining_gas_before_charge = @as(u64, @intCast(@max(frame.gas_remaining, 0)));
            const gas_after_charge = if (remaining_gas_before_charge >= call_gas_cost)
                remaining_gas_before_charge - call_gas_cost
            else
                0;
            // EIP-150: all but 1/64th (introduced in Tangerine Whistle)
            // Before EIP-150 the requested gas is charged in full, so asking
            // for more than remains runs out of gas.
            const max_gas = if (evm.hardfork.isAtLeast(.TANGERINE_WHISTLE))
                gas_after_charge - (gas_after_charge / 64)
            else
                gas_limit;
            const available_gas = @min(gas_limit, max_gas);

            // NOW charge the total cost (base cost + forwarded gas)
            // Per Python: charge_gas(evm, message_call_gas.cost + extend_memory.cost)
            // where message_call_gas.cost = gas + extra_gas
            const total_cost = call_gas_cost +| available_gas;
            try frame.consumeGas(total_cost);

            const input_data = try input.read(frame);
            // Perform the inner call (STATICCALL)
            const params = CallParams{ .staticcall = .{
                .caller = frame.address,
                .to = call_address,
                .input = input_data,
                .gas = available_gas,
            } };
            const result = evm.inner_call(params);

            try output.write(frame, result.output);

            // Store return data
            frame.return_data = result.output;

            // Push success status
            try frame.pushStack(if (result.success) 1 else 0);

            // Refund unused gas
            // Per Python: evm.gas_left += child_evm.gas_left
            // Cap refund at available_gas to prevent overflow if child somehow returns more than allocated
            const gas_to_refund = @min(result.gas_left, available_gas);
            const gas_to_refund_i64 = std.math.cast(i64, gas_to_refund) orelse std.math.maxInt(i64);
            frame.gas_remaining = @min(frame.gas_remaining + gas_to_refund_i64, std.math.maxInt(i64));

            frame.pc += 1;
        }

        /// CREATE2 opcode (0xf5) - Create a new contract with deterministic address
        pub fn create2(frame: *FrameType) FrameType.EvmError!void {
            const evm = frame.getEvm();

            // EIP-1014: CREATE2 opcode was introduced in Constantinople hardfork
            if (evm.hardfork.isBefore(.CONSTANTINOPLE)) return error.InvalidOpcode;

            // EIP-214: CREATE2 cannot be executed in static call context
            if (frame.is_static) return error.StaticCallViolation;

            // Clear return_data at the start (per Python reference implementation)
            frame.return_data = &[_]u8{};

            const value = try frame.popStack();
            const offset = try frame.popStack();
            const length = try frame.popStack();
            const range = try initRange(frame, offset, length);
            const salt = try frame.popStack();
            try frame.consumeGas(GasConstants.CreateGas + wordCount(range.len) * GasConstants.Keccak256WordGas);
            const init_code = try range.read(frame);

            // Calculate available gas
            const remaining_gas = @as(u64, @intCast(@max(frame.gas_remaining, 0)));
            // EIP-150: all but 1/64th (introduced in Tangerine Whistle)
            // Before EIP-150: forward all remaining gas
            const max_gas = if (evm.hardfork.isAtLeast(.TANGERINE_WHISTLE))
                remaining_gas - (remaining_gas / 64)
            else
                remaining_gas;

            // Perform CREATE2 with salt
            const result = try evm.inner_create(value, init_code, max_gas, salt);

            // Update gas
            const gas_used = max_gas - result.gas_left;
            // Safely cast gas_used - if it exceeds i64::MAX, clamp gas_remaining to 0
            const gas_used_i64 = std.math.cast(i64, gas_used) orelse {
                frame.gas_remaining = 0;
                return error.OutOfGas;
            };
            frame.gas_remaining -= gas_used_i64;

            // Set return_data according to EIP-1014:
            // - On success: return_data is empty
            // - On failure: return_data is the child's output
            if (result.success) {
                frame.return_data = &[_]u8{};
            } else {
                frame.return_data = result.output;
            }

            // Push address onto stack (0 if failed)
            const addr_u256 = if (result.success) blk: {
                var val: u256 = 0;
                for (result.address.bytes) |b| {
                    val = (val << 8) | b;
                }
                break :blk val;
            } else 0;
            try frame.pushStack(addr_u256);

            frame.pc += 1;
        }

        /// SELFDESTRUCT opcode (0xff) - Halt execution and register account for deletion
        pub fn selfdestruct(frame: *FrameType) FrameType.EvmError!void {
            const beneficiary_u256 = try frame.popStack();

            // Convert beneficiary to address
            var beneficiary_bytes: [20]u8 = undefined;
            var i: usize = 0;
            while (i < 20) : (i += 1) {
                beneficiary_bytes[19 - i] = @truncate(beneficiary_u256 >> @intCast(i * 8));
            }
            const beneficiary = Address{ .bytes = beneficiary_bytes };

            const evm_ptr = frame.getEvm();

            // Calculate gas cost (EIP-6780/Berlin)
            // Base: 5000 gas
            // +2600 if beneficiary is cold (EIP-2929/Berlin)
            // +25000 for a new account under the active fork rules
            var gas_cost = frame.selfdestructGasCost();

            // EIP-2929 (Berlin): Check if beneficiary is warm, add cold access cost if needed
            // Per Python reference: if beneficiary not in evm.accessed_addresses, add it and charge cold access
            // IMPORTANT: Unlike CALL which always charges an access cost (warm=100 or cold=2600),
            // SELFDESTRUCT only charges if the beneficiary is cold (not already accessed)
            if (frame.hardfork.isAtLeast(.BERLIN)) {
                const is_warm = evm_ptr.access_list_manager.isAddressWarm(beneficiary);
                if (!is_warm) {
                    // Mark as warm and charge cold access cost
                    // We must mark it warm BEFORE charging to match Python's behavior
                    // (Python: evm.accessed_addresses.add(beneficiary) then gas_cost += GAS_COLD_ACCOUNT_ACCESS)
                    _ = try evm_ptr.access_list_manager.accessAddress(beneficiary);
                    gas_cost += GasConstants.ColdAccountAccessCost; // +2600
                }
                // If already warm: no additional cost (unlike CALL which charges 100 for warm access)
            }

            const self_balance = if (evm_ptr.host) |h|
                h.getBalance(frame.address)
            else
                evm_ptr.balances.get(frame.address) orelse 0;

            // Even a zero-value transfer reads and writes the existing balance.
            // Loading the account leaves prior writes in this transaction intact.
            try evm_ptr.loadAccount(beneficiary);
            if (frame.hardfork.isAtLeast(.TANGERINE_WHISTLE) and
                chargesNewAccount(evm_ptr, beneficiary, self_balance))
            {
                gas_cost += GasConstants.CallNewAccountGas;
            }

            try frame.consumeGas(gas_cost);

            // EIP-214: SELFDESTRUCT cannot be executed in static call context
            // This check must happen AFTER gas charging (Python reference line 525)
            if (frame.is_static) return error.StaticCallViolation;

            // Transfer balance from originator to beneficiary
            // Pre-Cancun vs Cancun+ have different balance transfer semantics
            if (frame.hardfork.isAtLeast(.CANCUN)) {
                // EIP-6780 (Cancun+): Use move_ether semantics
                // This follows the Python reference implementation's move_ether function:
                // 1. Reduce sender balance by amount
                // 2. Increase recipient balance by amount
                // When sender == recipient, the balance stays the same (decreased then increased)

                // Always call move_ether, even if balance is 0 (Python always calls it)
                // Step 1: Reduce originator balance
                try evm_ptr.setBalanceWithSnapshot(frame.address, 0);

                // Step 2: Increase beneficiary balance
                // IMPORTANT: Must read beneficiary balance AFTER step 1 to handle sender == recipient case
                const beneficiary_balance = if (evm_ptr.host) |h|
                    h.getBalance(beneficiary)
                else
                    evm_ptr.balances.get(beneficiary) orelse 0;
                try evm_ptr.setBalanceWithSnapshot(beneficiary, beneficiary_balance + self_balance);
            } else {
                // Pre-Cancun: Use old balance transfer logic
                // Per Python reference (Shanghai): Read beneficiary balance BEFORE modifying anything
                // This ensures correct behavior when beneficiary == originator
                const beneficiary_balance = if (evm_ptr.host) |h|
                    h.getBalance(beneficiary)
                else
                    evm_ptr.balances.get(beneficiary) orelse 0;

                // First Transfer to beneficiary (Python comment)
                try evm_ptr.setBalanceWithSnapshot(beneficiary, beneficiary_balance + self_balance);

                // Next, Zero the balance of the address being deleted (must come after
                // sending to beneficiary in case the contract named itself as the beneficiary).
                // (Python comment)
                try evm_ptr.setBalanceWithSnapshot(frame.address, 0);
            }

            // Each account earns the refund once, however often it runs.
            const refunded = evm_ptr.selfdestructed_accounts.contains(frame.address);

            // EIP-6780 (Cancun+): Only delete if created in same transaction
            // Pre-Cancun: Always delete the account
            if (frame.hardfork.isAtLeast(.CANCUN)) {
                // EIP-6780: Mark account for deletion ONLY if created in same transaction
                const was_created_this_tx = evm_ptr.created_accounts.contains(frame.address);

                if (was_created_this_tx) {
                    // Mark for deletion - actual deletion at end of transaction
                    try evm_ptr.selfdestructed_accounts.put(evm_ptr.arena.allocator(), frame.address, {});

                    // EIP-6780: Set originator balance to 0 UNCONDITIONALLY when created in same tx
                    // This matches Python reference: set_account_balance(state, originator, U256(0))
                    // This is needed for the self-destruct-to-self case where beneficiary == originator
                    // to burn the ether (overriding move_ether's balance increase)
                    try evm_ptr.setBalanceWithSnapshot(frame.address, 0);
                }
                // If not created in same tx: balance transferred but code/storage/nonce persist
            } else {
                // Pre-Cancun behavior: Always mark for deletion
                try evm_ptr.selfdestructed_accounts.put(evm_ptr.arena.allocator(), frame.address, {});
            }

            // Apply refund to EVM's gas_refund counter
            const refund = frame.selfdestructRefund();
            if (refund > 0 and !refunded) {
                evm_ptr.gas_refund += refund;
            }

            frame.stopped = true;
        }
    };
}
