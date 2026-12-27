/// C wrapper for Evm - minimal interface for WASM
const std = @import("std");
const evm = @import("evm.zig");
const evm_config_mod = @import("evm_config.zig");
const EvmConfig = evm_config_mod.EvmConfig;
const OpcodeOverride = evm_config_mod.OpcodeOverride;
const PrecompileOverride = evm_config_mod.PrecompileOverride;
const PrecompileOutput = evm_config_mod.PrecompileOutput;

// External JavaScript callback functions (provided as WASM imports)
// These are called BY WASM to execute custom handlers defined in JavaScript

const builtin = @import("builtin");

// Only declare extern functions when building for WASM
const js_opcode_callback = if (builtin.target.cpu.arch == .wasm32 or builtin.target.cpu.arch == .wasm64)
    struct {
        extern "env" fn js_opcode_callback(opcode: u8, frame_ptr: usize) c_int;
    }.js_opcode_callback
else
    undefined;

const js_precompile_callback = if (builtin.target.cpu.arch == .wasm32 or builtin.target.cpu.arch == .wasm64)
    struct {
        extern "env" fn js_precompile_callback(
            address_ptr: [*]const u8,
            input_ptr: [*]const u8,
            input_len: usize,
            gas_limit: u64,
            output_len: *usize,
            output_ptr: *[*]u8,
            gas_used: *u64,
        ) c_int;
    }.js_precompile_callback
else
    undefined;

/// Public wrapper to check if JavaScript opcode callback exists and call it
pub fn tryCallJsOpcodeHandler(opcode: u8, frame_ptr: usize) bool {
    if (builtin.target.cpu.arch == .wasm32 or builtin.target.cpu.arch == .wasm64) {
        const result = js_opcode_callback(opcode, frame_ptr);
        return result != 0;
    }
    return false;
}

/// Public wrapper to check if JavaScript precompile callback exists and call it
pub fn tryCallJsPrecompileHandler(
    address_ptr: [*]const u8,
    input_ptr: [*]const u8,
    input_len: usize,
    gas_limit: u64,
    output_len: *usize,
    output_ptr: *[*]u8,
    gas_used: *u64,
) bool {
    if (builtin.target.cpu.arch == .wasm32 or builtin.target.cpu.arch == .wasm64) {
        const result = js_precompile_callback(
            address_ptr,
            input_ptr,
            input_len,
            gas_limit,
            output_len,
            output_ptr,
            gas_used,
        );
        return result != 0;
    }
    return false;
}

// Use default config for C API (hardfork specified at runtime in evm_create)
const Evm = evm.Evm(.{});
const CallResult = Evm.CallResult;
const CallParams = Evm.CallParams;
const StorageKey = evm.StorageKey;
const AccessListStorageKey = primitives.State.StorageKey;
const StorageInjector = @import("storage_injector.zig").StorageInjector;
const primitives = @import("primitives");
const Address = primitives.Address.Address;
const ZERO_ADDRESS = primitives.ZERO_ADDRESS;

// Native builds link libc. Use its thread-safe allocator for the handle,
// buffers and transaction arena. Keep allocation diagnostics in Debug.
var debug_allocator = std.heap.DebugAllocator(.{}){};
const allocator = if (builtin.mode == .debug or !builtin.link_libc) debug_allocator.allocator() else std.heap.c_allocator;

// Opaque handle for EVM instance
const EvmHandle = opaque {};

// Note: Custom handlers are now registered via JavaScript imports (js_opcode_callback, js_precompile_callback)
// No runtime storage needed in Zig since JavaScript manages the handler registry

// Store execution context for later use
const ExecutionContext = struct {
    evm: *Evm,
    bytecode: []const u8,
    gas: i64,
    caller: Address,
    address: Address,
    value: u256,
    calldata: []const u8,
    access_list_addresses: []Address,
    access_list_storage_keys: []AccessListStorageKey,
    blob_versioned_hashes: ?[]const [32]u8,
    result: ?CallResult,
};

/// Create a new Evm instance with optional hardfork name (null/empty = default from config)
/// log_level: 0=none, 1=err, 2=warn, 3=info, 4=debug
export fn evm_create(hardfork_name: [*]const u8, hardfork_len: usize, log_level: u8) ?*EvmHandle {
    const ctx = allocator.create(ExecutionContext) catch return null;

    const evm_ptr = allocator.create(Evm) catch {
        allocator.destroy(ctx);
        return null;
    };

    const Hardfork = primitives.Hardfork;
    const hardfork_slice = hardfork_name[0..hardfork_len];
    const hardfork = if (hardfork_len == 0) null else Hardfork.fromString(hardfork_slice) orelse {
        allocator.destroy(evm_ptr);
        allocator.destroy(ctx);
        return null;
    };

    const log = @import("logger.zig");
    const log_level_enum = std.enums.fromInt(log.LogLevel, log_level) orelse {
        allocator.destroy(evm_ptr);
        allocator.destroy(ctx);
        return null;
    };

    Evm.init(evm_ptr, allocator, null, hardfork, null, log_level_enum);

    ctx.* = ExecutionContext{
        .evm = evm_ptr,
        .bytecode = &[_]u8{},
        .gas = 0,
        .caller = ZERO_ADDRESS,
        .address = ZERO_ADDRESS,
        .value = 0,
        .calldata = &[_]u8{},
        .access_list_addresses = &[_]Address{},
        .access_list_storage_keys = &[_]AccessListStorageKey{},
        .blob_versioned_hashes = null,
        .result = null,
    };

    return @ptrCast(ctx);
}

/// Start with an empty native state for the next Rust adapter transaction.
export fn evm_reset(handle: ?*EvmHandle) void {
    const h = handle orelse return;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    const hardfork = ctx.evm.hardfork;
    ctx.result = null;
    if (ctx.access_list_addresses.len > 0) {
        allocator.free(ctx.access_list_addresses);
        ctx.access_list_addresses = &[_]Address{};
    }
    if (ctx.access_list_storage_keys.len > 0) {
        allocator.free(ctx.access_list_storage_keys);
        ctx.access_list_storage_keys = &[_]AccessListStorageKey{};
    }
    if (ctx.blob_versioned_hashes) |hashes| {
        allocator.free(hashes);
        ctx.blob_versioned_hashes = null;
    }
    ctx.evm.deinit();
    Evm.init(ctx.evm, allocator, null, hardfork, null, null);
}

/// Destroy an EVM instance
export fn evm_destroy(handle: ?*EvmHandle) void {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        ctx.evm.deinit();
        allocator.free(ctx.bytecode);
        allocator.free(ctx.calldata);
        allocator.free(ctx.access_list_addresses);
        allocator.free(ctx.access_list_storage_keys);
        if (ctx.blob_versioned_hashes) |hashes| allocator.free(hashes);
        allocator.destroy(ctx.evm);
        allocator.destroy(ctx);
    }
}

/// Set bytecode for execution
export fn evm_set_bytecode(handle: ?*EvmHandle, bytecode: [*]const u8, bytecode_len: usize) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        return @import("replace_bytes.zig").replace(allocator, &ctx.bytecode, bytecode[0..bytecode_len]);
    }
    return false;
}

/// Set execution context
export fn evm_set_execution_context(
    handle: ?*EvmHandle,
    gas: i64,
    caller_bytes: [*]const u8,
    address_bytes: [*]const u8,
    value_bytes: [*]const u8, // 32 bytes representing u256
    calldata: [*]const u8,
    calldata_len: usize,
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        if (gas < 0) return false;
        ctx.gas = gas;

        @memcpy(&ctx.caller.bytes, caller_bytes[0..20]);
        @memcpy(&ctx.address.bytes, address_bytes[0..20]);

        // Convert bytes to u256 (big-endian)
        var value: u256 = 0;
        var i: usize = 0;
        while (i < 32) : (i += 1) {
            value = (value << 8) | value_bytes[i];
        }
        ctx.value = value;

        // Allocate and copy calldata
        if (calldata_len > 0) {
            const calldata_copy = allocator.alloc(u8, calldata_len) catch return false;
            @memcpy(calldata_copy, calldata[0..calldata_len]);

            // Free old calldata if any
            if (ctx.calldata.len > 0) {
                allocator.free(ctx.calldata);
            }

            ctx.calldata = calldata_copy;
        } else {
            allocator.free(ctx.calldata);
            ctx.calldata = &[_]u8{};
        }

        return true;
    }
    return false;
}

/// The transaction price visible to GASPRICE, including the base fee when applicable.
export fn evm_set_gas_price(handle: ?*EvmHandle, price: ?*const [32]u8) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    ctx.evm.gas_price = std.mem.readInt(u256, price orelse return false, .big);
    return true;
}

/// Set blockchain context (required before execution)
export fn evm_set_blockchain_context(
    handle: ?*EvmHandle,
    chain_id_bytes: [*]const u8, // 32 bytes
    block_number: u64,
    block_timestamp: u64,
    block_difficulty_bytes: [*]const u8, // 32 bytes
    block_prevrandao_bytes: [*]const u8, // 32 bytes
    block_coinbase_bytes: [*]const u8, // 20 bytes
    block_gas_limit: u64,
    block_base_fee_bytes: [*]const u8, // 32 bytes
    blob_base_fee_bytes: [*]const u8, // 32 bytes
) void {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        var block_coinbase: Address = undefined;
        @memcpy(&block_coinbase.bytes, block_coinbase_bytes[0..20]);

        // Convert bytes to u256 (big-endian)
        var chain_id: u256 = 0;
        var block_difficulty: u256 = 0;
        var block_prevrandao: u256 = 0;
        var block_base_fee: u256 = 0;
        var blob_base_fee: u256 = 0;

        var i: usize = 0;
        while (i < 32) : (i += 1) {
            chain_id = (chain_id << 8) | chain_id_bytes[i];
            block_difficulty = (block_difficulty << 8) | block_difficulty_bytes[i];
            block_prevrandao = (block_prevrandao << 8) | block_prevrandao_bytes[i];
            block_base_fee = (block_base_fee << 8) | block_base_fee_bytes[i];
            blob_base_fee = (blob_base_fee << 8) | blob_base_fee_bytes[i];
        }

        ctx.evm.block_context = .{
            .chain_id = chain_id,
            .block_number = block_number,
            .block_timestamp = block_timestamp,
            .block_difficulty = block_difficulty,
            .block_prevrandao = block_prevrandao,
            .block_coinbase = block_coinbase,
            .block_gas_limit = block_gas_limit,
            .block_base_fee = block_base_fee,
            .blob_base_fee = blob_base_fee,
        };
    }
}

/// Set access list addresses (EIP-2930) - call before execute
export fn evm_set_access_list_addresses(
    handle: ?*EvmHandle,
    addresses: [*]const u8, // Packed 20-byte addresses
    count: usize,
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        if (count == 0) {
            if (ctx.access_list_addresses.len > 0) {
                allocator.free(ctx.access_list_addresses);
                ctx.access_list_addresses = &[_]Address{};
            }
            return true;
        }

        const addr_list = allocator.alloc(Address, count) catch return false;
        var i: usize = 0;
        while (i < count) : (i += 1) {
            @memcpy(&addr_list[i].bytes, addresses[i * 20 .. (i + 1) * 20]);
        }

        if (ctx.access_list_addresses.len > 0) {
            allocator.free(ctx.access_list_addresses);
        }
        ctx.access_list_addresses = addr_list;
        return true;
    }
    return false;
}

/// Set access list storage keys (EIP-2930) - call before execute
export fn evm_set_access_list_storage_keys(
    handle: ?*EvmHandle,
    addresses: [*]const u8, // Packed 20-byte addresses
    slots: [*]const u8, // Packed 32-byte slots
    count: usize,
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        if (count == 0) {
            if (ctx.access_list_storage_keys.len > 0) {
                allocator.free(ctx.access_list_storage_keys);
                ctx.access_list_storage_keys = &[_]AccessListStorageKey{};
            }
            return true;
        }

        const keys = allocator.alloc(AccessListStorageKey, count) catch return false;
        var i: usize = 0;
        while (i < count) : (i += 1) {
            var addr: Address = undefined;
            @memcpy(&addr.bytes, addresses[i * 20 .. (i + 1) * 20]);

            // Convert slot bytes to u256
            var slot: u256 = 0;
            var j: usize = 0;
            while (j < 32) : (j += 1) {
                slot = (slot << 8) | slots[i * 32 + j];
            }

            keys[i] = .{ .address = addr.bytes, .slot = slot };
        }

        if (ctx.access_list_storage_keys.len > 0) {
            allocator.free(ctx.access_list_storage_keys);
        }
        ctx.access_list_storage_keys = keys;
        return true;
    }
    return false;
}

/// Set blob versioned hashes (EIP-4844) - call before execute
export fn evm_set_blob_hashes(
    handle: ?*EvmHandle,
    hashes: [*]const u8, // Packed 32-byte hashes
    count: usize,
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        if (count == 0) {
            if (ctx.blob_versioned_hashes) |old_hashes| {
                allocator.free(old_hashes);
                ctx.blob_versioned_hashes = null;
            }
            return true;
        }

        const hash_list = allocator.alloc([32]u8, count) catch return false;
        var i: usize = 0;
        while (i < count) : (i += 1) {
            @memcpy(&hash_list[i], hashes[i * 32 .. (i + 1) * 32]);
        }

        if (ctx.blob_versioned_hashes) |old_hashes| {
            allocator.free(old_hashes);
        }
        ctx.blob_versioned_hashes = hash_list;
        return true;
    }
    return false;
}

/// Execute the EVM with current context
export fn evm_execute(handle: ?*EvmHandle) bool {
    return executeSync(handle, false);
}

/// The bytecode is init code. The context address is the expected new
/// contract. As for evm_execute, inspect evm_has_result after a false return.
export fn evm_execute_create(handle: ?*EvmHandle) bool {
    return executeSync(handle, true);
}

fn executeSync(handle: ?*EvmHandle, create: bool) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        ctx.result = null;

        // Build EIP-2930 access list from flat C API format
        var access_list_entries = std.array_list.AlignedManaged(primitives.AccessList.AccessListEntry, null).init(allocator);
        defer access_list_entries.deinit();

        // Add addresses
        for (ctx.access_list_addresses) |addr| {
            // Find storage keys for this address
            var keys = std.array_list.AlignedManaged([32]u8, null).init(allocator);
            defer keys.deinit();

            for (ctx.access_list_storage_keys) |sk| {
                if (std.mem.eql(u8, &sk.address, &addr.bytes)) {
                    var hash: [32]u8 = undefined;
                    std.mem.writeInt(u256, &hash, sk.slot, .big);
                    keys.append(hash) catch return false;
                }
            }

            const keys_slice = keys.toOwnedSlice() catch return false;
            access_list_entries.append(.{
                .address = addr,
                .storage_keys = keys_slice,
            }) catch {
                allocator.free(keys_slice);
                return false;
            };
        }

        const access_list = if (access_list_entries.items.len > 0)
            access_list_entries.toOwnedSlice() catch return false
        else
            null;
        defer if (access_list) |list| {
            for (list) |entry| {
                allocator.free(entry.storage_keys);
            }
            allocator.free(list);
        };

        // Create CallParams for regular CALL operation
        const call_params = CallParams{ .call = .{
            .caller = ctx.caller,
            .to = ctx.address,
            .value = ctx.value,
            .input = ctx.calldata,
            .gas = @intCast(ctx.gas),
        } };

        // Set bytecode, access list, and blob hashes
        ctx.evm.setBytecode(ctx.bytecode);
        ctx.evm.setAccessList(access_list);
        ctx.evm.setBlobVersionedHashes(ctx.blob_versioned_hashes orelse &[_][32]u8{});

        const result = if (create)
            ctx.evm.createTransaction(ctx.caller, ctx.address, ctx.value, @intCast(ctx.gas)) catch return false
        else
            ctx.evm.call(call_params);

        ctx.result = result;
        return result.success;
    }
    return false;
}

/// Whether the last call reached the engine and produced a result, including reverts.
export fn evm_has_result(handle: ?*EvmHandle) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    return ctx.result != null;
}

/// See CallResult.Halt. Zero means no classified outer call or deployment halt.
export fn evm_halt_reason(handle: ?*EvmHandle) u8 {
    const h = handle orelse return 0;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    const result = ctx.result orelse return 0;
    return @backingInt(result.halt);
}

/// The terminating opcode of the last successful synchronous call. A value
/// outside the byte range means there is no successful completion to read.
export fn evm_completion_opcode(handle: ?*EvmHandle) u16 {
    const h = handle orelse return 256;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    const result = ctx.result orelse return 256;
    if (!result.success) return 256;
    return result.completion_opcode orelse return 256;
}

/// Get gas remaining after execution
export fn evm_get_gas_remaining(handle: ?*EvmHandle) i64 {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        if (ctx.result) |result| {
            return @intCast(result.gas_left);
        }
    }
    return 0;
}

/// Get gas used during execution
export fn evm_get_gas_used(handle: ?*EvmHandle) i64 {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        if (ctx.result) |result| {
            // Note: The test runner calculates gas used directly from evm_instance.gas_refund,
            // so this function's refund logic is actually unused. However, we keep it here
            // for consistency with the CallResult API.
            const gas_used = @as(i64, @intCast(ctx.gas)) - @as(i64, @intCast(result.gas_left));
            return gas_used;
        }
    }
    return 0;
}

/// Check if execution was successful
export fn evm_is_success(handle: ?*EvmHandle) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        if (ctx.result) |result| {
            return result.success;
        }
    }
    return false;
}

/// Get output data length
export fn evm_get_output_len(handle: ?*EvmHandle) usize {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        if (ctx.result) |result| {
            return result.output.len;
        }
    }
    return 0;
}

/// Copy output data to buffer
export fn evm_get_output(handle: ?*EvmHandle, buffer: [*]u8, buffer_len: usize) usize {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        if (ctx.result) |result| {
            const copy_len = @min(buffer_len, result.output.len);
            @memcpy(buffer[0..copy_len], result.output[0..copy_len]);
            return copy_len;
        }
    }
    return 0;
}

// Custom handlers are now registered via JavaScript import callbacks
// (js_opcode_callback and js_precompile_callback defined at top of file)
// No registration functions needed - JavaScript provides the callbacks at WASM instantiation

/// Set storage value for an address
export fn evm_set_storage(
    handle: ?*EvmHandle,
    address_bytes: [*]const u8,
    slot_bytes: [*]const u8, // 32 bytes
    value_bytes: [*]const u8, // 32 bytes
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        var address: Address = undefined;
        @memcpy(&address.bytes, address_bytes[0..20]);

        // Convert slot bytes to u256
        var slot: u256 = 0;
        var i: usize = 0;
        while (i < 32) : (i += 1) {
            slot = (slot << 8) | slot_bytes[i];
        }

        // Convert value bytes to u256
        var value: u256 = 0;
        i = 0;
        while (i < 32) : (i += 1) {
            value = (value << 8) | value_bytes[i];
        }

        ctx.evm.storage.storage.put(StorageKey{ .address = address.bytes, .slot = slot }, value) catch return false;
        return true;
    }
    return false;
}

/// Load persistent storage on demand when execution reads a slot absent from
/// native state. Pass a null callback to disable. `evm_reset` clears the loader.
export fn evm_set_storage_loader(
    handle: ?*EvmHandle,
    callback: ?*const fn (context: ?*anyopaque, address: *const [20]u8, slot: *const [32]u8, value_out: *[32]u8) callconv(.c) bool,
    context: ?*anyopaque,
) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    ctx.evm.storage.loader = if (callback) |load| .{ .context = context, .load = load } else null;
    return true;
}

/// Load balance, nonce and code on demand when a call targets an account
/// without native code state. A null code pointer with zero length signals a
/// missing account. An existing account supplies a non-null pointer even for
/// empty code. The callback's code slice must stay valid until
/// the next callback. Pass a null callback to disable. `evm_reset` clears the loader.
export fn evm_set_account_loader(
    handle: ?*EvmHandle,
    callback: ?*const fn (
        context: ?*anyopaque,
        address: *const [20]u8,
        balance_out: *[32]u8,
        nonce_out: *u64,
        code_out: *?[*]const u8,
        code_len_out: *usize,
    ) callconv(.c) bool,
    context: ?*anyopaque,
) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    ctx.evm.account_loader = if (callback) |load| .{ .context = context, .load = load } else null;
    return true;
}

/// Supply a historical block hash on demand. The callback writes 32 bytes
/// or returns false. A null callback or evm_reset clears the loader.
export fn evm_set_block_hash_loader(
    handle: ?*EvmHandle,
    callback: ?*const fn (?*anyopaque, u64, *[32]u8) callconv(.c) bool,
    context: ?*anyopaque,
) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    ctx.evm.block_hash_loader = if (callback) |load| .{ .context = context, .load = load } else null;
    return true;
}

/// Get storage value for an address
export fn evm_get_storage(
    handle: ?*EvmHandle,
    address_bytes: [*]const u8,
    slot_bytes: [*]const u8, // 32 bytes
    value_bytes: [*]u8, // 32 bytes output
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        var address: Address = undefined;
        @memcpy(&address.bytes, address_bytes[0..20]);

        // Convert slot bytes to u256
        var slot: u256 = 0;
        var i: usize = 0;
        while (i < 32) : (i += 1) {
            slot = (slot << 8) | slot_bytes[i];
        }

        const key = StorageKey{ .address = address.bytes, .slot = slot };
        const value = ctx.evm.storage.storage.get(key) orelse 0;

        // Convert u256 to bytes (big-endian)
        i = 32;
        var temp_value = value;
        while (i > 0) : (i -= 1) {
            value_bytes[i - 1] = @truncate(temp_value & 0xFF);
            temp_value >>= 8;
        }

        return true;
    }
    return false;
}

/// Set account balance
export fn evm_set_balance(
    handle: ?*EvmHandle,
    address_bytes: [*]const u8,
    balance_bytes: [*]const u8, // 32 bytes
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        var address: Address = undefined;
        @memcpy(&address.bytes, address_bytes[0..20]);

        // Convert balance bytes to u256
        var balance: u256 = 0;
        var i: usize = 0;
        while (i < 32) : (i += 1) {
            balance = (balance << 8) | balance_bytes[i];
        }

        ctx.evm.balances.put(address, balance) catch return false;
        return true;
    }
    return false;
}

/// Set account code
export fn evm_set_code(
    handle: ?*EvmHandle,
    address_bytes: [*]const u8,
    code: [*]const u8,
    code_len: usize,
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        var address: Address = undefined;
        @memcpy(&address.bytes, address_bytes[0..20]);

        const code_slice = if (code_len > 0) code[0..code_len] else &[_]u8{};
        const code_copy = ctx.evm.arena.allocator().alloc(u8, code_slice.len) catch return false;
        @memcpy(code_copy, code_slice);
        ctx.evm.code.put(address, code_copy) catch return false;
        return true;
    }
    return false;
}

/// Set account nonce
export fn evm_set_nonce(
    handle: ?*EvmHandle,
    address_bytes: [*]const u8,
    nonce: u64,
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        var address: Address = undefined;
        @memcpy(&address.bytes, address_bytes[0..20]);

        ctx.evm.nonces.put(address, nonce) catch return false;
        return true;
    }
    return false;
}

// ===== Async Protocol FFI Functions =====

/// Output structure for async requests
pub const AsyncRequest = extern struct {
    output_type: u8, // 0=result, 1=need_storage, 2=need_balance, 5=ready_to_commit
    address: [20]u8,
    slot: [32]u8, // Only used for storage requests
    // For ready_to_commit: JSON length and data
    json_len: u32,
    json_data: [16384]u8, // State changes JSON (inline)
};

/// Helper: Pack CallOrContinueOutput into AsyncRequest
fn packOutput(output: Evm.CallOrContinueOutput, ctx: *ExecutionContext, request_out: *AsyncRequest) bool {
    switch (output) {
        .result => |r| {
            ctx.result = r;
            request_out.output_type = 0;
            return true;
        },
        .need_storage => |req| {
            request_out.output_type = 1;
            // Write address bytes
            var i: usize = 0;
            while (i < 20) : (i += 1) {
                request_out.address[i] = req.address.bytes[i];
            }
            std.mem.writeInt(u256, &request_out.slot, req.slot, .big);
            return true;
        },
        .need_balance => |req| {
            request_out.output_type = 2;
            @memcpy(&request_out.address, &req.address.bytes);
            return true;
        },
        .need_code => |req| {
            request_out.output_type = 3;
            @memcpy(&request_out.address, &req.address.bytes);
            return true;
        },
        .need_nonce => |req| {
            request_out.output_type = 4;
            @memcpy(&request_out.address, &req.address.bytes);
            return true;
        },
        .ready_to_commit => |data| {
            request_out.output_type = 5;
            // Pack JSON directly into AsyncRequest
            const json_len = @min(data.changes_json.len, request_out.json_data.len);
            if (json_len > 0) {
                @memcpy(request_out.json_data[0..json_len], data.changes_json[0..json_len]);
            }
            request_out.json_len = @intCast(json_len);
            return true;
        },
    }
}

/// Helper: Build CallParams from ExecutionContext
fn buildCallParams(ctx: *ExecutionContext) CallParams {
    return CallParams{
        .call = .{
            .caller = ctx.caller,
            .to = ctx.address,
            .gas = @intCast(ctx.gas),
            .value = ctx.value,
            .input = ctx.calldata,
        },
    };
}

/// Start EVM execution (async protocol)
/// Returns request in request_out, or sets output_type=0 if done
export fn evm_call_ffi(
    handle: ?*EvmHandle,
    request_out: *AsyncRequest,
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        // A prior success must not expose an in-flight journal as committed.
        ctx.result = null;
        if (ctx.bytecode.len == 0) {
            request_out.output_type = 255;
            return false;
        }

        // Build EIP-2930 access list from flat C API format
        var access_list_entries = std.array_list.AlignedManaged(primitives.AccessList.AccessListEntry, null).init(allocator);
        defer access_list_entries.deinit();

        for (ctx.access_list_addresses) |addr| {
            var keys = std.array_list.AlignedManaged([32]u8, null).init(allocator);
            defer keys.deinit();

            for (ctx.access_list_storage_keys) |sk| {
                if (std.mem.eql(u8, &sk.address, &addr.bytes)) {
                    var hash: [32]u8 = undefined;
                    std.mem.writeInt(u256, &hash, sk.slot, .big);
                    keys.append(hash) catch {
                        request_out.output_type = 255;
                        return false;
                    };
                }
            }

            const keys_slice = keys.toOwnedSlice() catch {
                request_out.output_type = 255;
                return false;
            };
            access_list_entries.append(.{
                .address = addr,
                .storage_keys = keys_slice,
            }) catch {
                allocator.free(keys_slice);
                request_out.output_type = 255;
                return false;
            };
        }

        const access_list = if (access_list_entries.items.len > 0)
            access_list_entries.toOwnedSlice() catch {
                request_out.output_type = 255;
                return false;
            }
        else
            null;
        defer if (access_list) |list| {
            for (list) |entry| {
                allocator.free(entry.storage_keys);
            }
            allocator.free(list);
        };

        // Set bytecode, access list, and blob hashes BEFORE calling
        ctx.evm.setBytecode(ctx.bytecode);
        ctx.evm.setAccessList(access_list);
        if (ctx.blob_versioned_hashes) |hashes| {
            ctx.evm.setBlobVersionedHashes(hashes);
        }

        // Start execution with params from ctx
        const params = buildCallParams(ctx);
        const output = ctx.evm.callOrContinue(.{ .call = params }) catch {
            request_out.output_type = 255; // Error
            return false;
        };

        return packOutput(output, ctx, request_out);
    }
    return false;
}

/// Continue execution with async response
/// Returns next request in request_out, or output_type=0 if done
export fn evm_continue_ffi(
    handle: ?*EvmHandle,
    continue_type: u8, // 1=storage, 2=balance, 3=code, 4=nonce, 5=after_commit
    data_ptr: [*]const u8,
    data_len: usize,
    request_out: *AsyncRequest,
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        // Build continue input based on type
        const input: Evm.CallOrContinueInput = switch (continue_type) {
            1 => blk: {
                // Storage: address(20) + slot(32) + value(32) = 84 bytes
                if (data_len < 84) {
                    request_out.output_type = 255;
                    return false;
                }
                var addr: Address = undefined;
                @memcpy(&addr.bytes, data_ptr[0..20]);
                const slot = std.mem.readInt(u256, data_ptr[20..52], .big);
                const value = std.mem.readInt(u256, data_ptr[52..84], .big);
                break :blk .{ .continue_with_storage = .{ .address = addr, .slot = slot, .value = value } };
            },
            2 => blk: {
                // Balance: address(20) + balance(32) = 52 bytes
                if (data_len < 52) {
                    request_out.output_type = 255;
                    return false;
                }
                var addr: Address = undefined;
                @memcpy(&addr.bytes, data_ptr[0..20]);
                const balance = std.mem.readInt(u256, data_ptr[20..52], .big);
                break :blk .{ .continue_with_balance = .{ .address = addr, .balance = balance } };
            },
            5 => .{ .continue_after_commit = {} },
            else => {
                request_out.output_type = 255;
                return false;
            },
        };

        const output = ctx.evm.callOrContinue(input) catch {
            request_out.output_type = 255;
            return false;
        };

        return packOutput(output, ctx, request_out);
    }
    return false;
}

/// Get state changes JSON (only when output_type = ReadyToCommit)
export fn evm_get_state_changes(
    handle: ?*EvmHandle,
    buffer: [*]u8,
    buffer_len: usize,
) usize {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        // Read from evm struct
        const copy_len = @min(ctx.evm.pending_state_changes_len, buffer_len);
        if (copy_len > 0) {
            @memcpy(buffer[0..copy_len], ctx.evm.pending_state_changes_buffer[0..copy_len]);
        }
        return copy_len;
    }
    return 0;
}

/// Enable async storage injection
/// Must be called before evm_call_ffi if using StateInterface
export fn evm_enable_storage_injector(handle: ?*EvmHandle) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));

        // Create storage injector with arena allocator
        const injector_ptr = ctx.evm.allocator.create(StorageInjector) catch return false;
        injector_ptr.* = StorageInjector.init(ctx.evm.arena.allocator()) catch {
            ctx.evm.allocator.destroy(injector_ptr);
            return false;
        };

        ctx.evm.storage.storage_injector = injector_ptr;
        return true;
    }
    return false;
}

// ===== Result Introspection FFI (logs, refunds, storage changes) =====

/// Get number of log entries in the last execution result
export fn evm_get_log_count(handle: ?*EvmHandle) usize {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        if (ctx.result) |result| {
            return result.logs.len;
        }
    }
    return 0;
}

/// Get a log entry by index. Returns false if unavailable.
/// topics_out must have capacity for up to 4 topics (4 * 32 bytes)
export fn evm_get_log(
    handle: ?*EvmHandle,
    index: usize,
    address_out: [*]u8, // 20 bytes
    topics_count_out: *usize, // Number of topics
    topics_out: [*]u8, // Up to 4 topics * 32 bytes
    data_len_out: *usize, // Data length
    data_out: [*]u8, // Data buffer
    data_max_len: usize, // Max data buffer size
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        if (ctx.result) |result| {
            if (index >= result.logs.len) return false;
            const lg = result.logs[index];

            // Address
            @memcpy(address_out[0..20], &lg.address.bytes);

            // Topics
            const topics_len: usize = @min(lg.topics.len, 4);
            topics_count_out.* = topics_len;
            var i: usize = 0;
            while (i < topics_len) : (i += 1) {
                var buf: [32]u8 = undefined;
                std.mem.writeInt(u256, &buf, lg.topics[i], .big);
                @memcpy(topics_out[i * 32 .. (i + 1) * 32], &buf);
            }

            // Data
            data_len_out.* = result.logs[index].data.len;
            const copy_len = @min(result.logs[index].data.len, data_max_len);
            if (copy_len > 0) {
                @memcpy(data_out[0..copy_len], result.logs[index].data[0..copy_len]);
            }
            return true;
        }
    }
    return false;
}

/// Get gas refund counter from last execution result
export fn evm_get_gas_refund(handle: ?*EvmHandle) u64 {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        // Return live EVM refund counter which is maintained during execution
        return ctx.evm.gas_refund;
    }
    return 0;
}

/// Iterate successful balance writes in journal order. Multiple writes to
/// the same address always report its final balance. Start with cursor zero.
export fn evm_next_balance_change(
    handle: ?*EvmHandle,
    cursor: *usize,
    address_out: [*]u8,
    value_out: [*]u8,
) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    const result = ctx.result orelse return false;
    if (!result.success) return false;
    const changes = ctx.evm.account_journal.items;
    while (cursor.* < changes.len) {
        const change = changes[cursor.*];
        cursor.* += 1;
        if (change.previous != .balance) continue;
        @memcpy(address_out[0..20], &change.address.bytes);
        std.mem.writeInt(u256, value_out[0..32], ctx.evm.get_balance(change.address), .big);
        return true;
    }
    return false;
}

/// Every journaled balance write installs an entry, even for zero. Rollback
/// pops reverted writes. Only final account deletion removes a surviving
/// write's map entry in the synchronous, in-memory adapter.
export fn evm_balance_account_deleted(handle: ?*EvmHandle, cursor: usize) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    const result = ctx.result orelse return false;
    if (!result.success or ctx.evm.host != null) return false;
    const changes = ctx.evm.account_journal.items;
    if (cursor == 0 or cursor > changes.len) return false;
    const change = changes[cursor - 1];
    return change.previous == .balance and !ctx.evm.balances.contains(change.address);
}

/// Does the last balance change identify an account still present on a
/// pre-EIP-161 fork? A constructor can destroy its account before completion.
export fn evm_legacy_touch_survives(handle: ?*EvmHandle, cursor: usize) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    const result = ctx.result orelse return false;
    if (!result.success or !ctx.evm.hardfork.isBefore(.SPURIOUS_DRAGON)) return false;
    const changes = ctx.evm.account_journal.items;
    if (cursor == 0 or cursor > changes.len) return false;
    const change = changes[cursor - 1];
    return change.previous == .balance and ctx.evm.balances.contains(change.address);
}

/// Iterate surviving nonce writes and code deposits. A successful deposit
/// (including empty runtime code) marks a new contract. Reverted writes have
/// already been popped, and deleted contracts no longer have a code entry.
export fn evm_next_contract_change(
    handle: ?*EvmHandle,
    cursor: *usize,
    address_out: [*]u8,
    nonce_out: *u64,
    deployed_out: *bool,
    code_len_out: *usize,
) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    const result = ctx.result orelse return false;
    if (!result.success) return false;
    const changes = ctx.evm.account_journal.items;
    while (cursor.* < changes.len) {
        const change = changes[cursor.*];
        cursor.* += 1;
        if (change.previous == .balance) continue;
        const code = ctx.evm.code.get(change.address) orelse continue;
        @memcpy(address_out[0..20], &change.address.bytes);
        nonce_out.* = ctx.evm.getNonce(change.address);
        deployed_out.* = change.previous == .code;
        code_len_out.* = if (deployed_out.*) code.len else 0;
        return true;
    }
    return false;
}

/// Copy the exact runtime bytes of the deposit just reported by the iterator.
export fn evm_copy_deployed_code(
    handle: ?*EvmHandle,
    cursor: usize,
    buffer: [*]u8,
    buffer_len: usize,
) bool {
    const h = handle orelse return false;
    const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
    const result = ctx.result orelse return false;
    const changes = ctx.evm.account_journal.items;
    if (!result.success or cursor == 0 or cursor > changes.len) return false;
    const change = changes[cursor - 1];
    if (change.previous != .code) return false;
    const code = ctx.evm.code.get(change.address) orelse return false;
    if (code.len != buffer_len) return false;
    if (code.len != 0) @memcpy(buffer[0..code.len], code);
    return true;
}

/// Get number of storage slots written during execution
export fn evm_get_storage_change_count(handle: ?*EvmHandle) usize {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        return ctx.evm.storage.original_storage.count();
    }
    return 0;
}

/// Get storage change by index. Returns false if index out of range.
export fn evm_get_storage_change(
    handle: ?*EvmHandle,
    index: usize,
    address_out: [*]u8, // 20 bytes
    slot_out: [*]u8, // 32 bytes (big-endian u256)
    value_out: [*]u8, // 32 bytes (big-endian u256)
) bool {
    if (handle) |h| {
        const ctx: *ExecutionContext = @ptrCast(@alignCast(h));
        var it = ctx.evm.storage.original_storage.iterator();
        var i: usize = 0;
        while (it.next()) |entry| {
            if (i == index) {
                const key = entry.key_ptr.*;
                const value = ctx.evm.storage.storage.get(key) orelse 0;

                // Address
                @memcpy(address_out[0..20], &key.address);

                // Slot (u256 -> [32]u8 big-endian)
                var slot_buf: [32]u8 = undefined;
                std.mem.writeInt(u256, &slot_buf, key.slot, .big);
                @memcpy(slot_out[0..32], &slot_buf);

                // Value (u256 -> [32]u8 big-endian)
                var value_buf: [32]u8 = undefined;
                std.mem.writeInt(u256, &value_buf, value, .big);
                @memcpy(value_out[0..32], &value_buf);

                return true;
            }
            i += 1;
        }
    }
    return false;
}
