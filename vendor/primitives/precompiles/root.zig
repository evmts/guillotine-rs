const std = @import("std");
const primitives = @import("primitives");
const Address = primitives.Address;
const Hardfork = primitives.Hardfork;

// Common types
pub const common = @import("common.zig");
pub const PrecompileResult = common.PrecompileResult;
pub const PrecompileError = common.PrecompileError;

/// EIP-7951: secp256r1 signature verification, active from Osaka.
pub const P256VERIFY_ADDRESS: Address = Address.fromU256(0x100);

/// The last address in the contiguous range starting at one. Each fork
/// extends the previous range, including on forks with no new precompiles.
/// EIP-2537 ends at 0x11.
pub fn lastContiguous(hardfork: Hardfork) u8 {
    if (hardfork.isAtLeast(.PRAGUE)) return 0x11;
    if (hardfork.isAtLeast(.CANCUN)) return 0x0a;
    if (hardfork.isAtLeast(.ISTANBUL)) return 0x09;
    if (hardfork.isAtLeast(.BYZANTIUM)) return 0x08;
    return 0x04;
}

/// Check if an address is a precompile
pub fn isPrecompile(address: Address, hardfork: Hardfork) bool {
    const addr_int = address.toU256();
    if (addr_int == 0x100) return hardfork.isAtLeast(.OSAKA);
    return addr_int >= 1 and addr_int <= lastContiguous(hardfork);
}

// Implemented by src/native_precompile.rs with the REVM precompile library.
extern fn guillotine_rs_precompile_run(
    fork: u8,
    address: *const [20]u8,
    input: [*]const u8,
    input_len: usize,
    gas_limit: u64,
    gas_used: *u64,
    output_len: *usize,
) u8;
extern fn guillotine_rs_precompile_output(output: [*]u8, len: usize) bool;

const RunStatus = enum(u8) { success = 0, out_of_gas = 1, failed = 2, reverted = 3, invalid_argument = 4, _ };

/// Forks that changed the set or the price of a precompile.
fn precompileFork(hardfork: Hardfork) u8 {
    if (hardfork.isAtLeast(.OSAKA)) return 6;
    if (hardfork.isAtLeast(.PRAGUE)) return 5;
    if (hardfork.isAtLeast(.CANCUN)) return 4;
    if (hardfork.isAtLeast(.BERLIN)) return 3;
    if (hardfork.isAtLeast(.ISTANBUL)) return 2;
    if (hardfork.isAtLeast(.BYZANTIUM)) return 1;
    return 0;
}

/// Execute a precompile contract. The output belongs to `allocator`.
pub fn execute(
    allocator: std.mem.Allocator,
    address: Address,
    input: []const u8,
    gas_limit: u64,
    hardfork: Hardfork,
) PrecompileError!PrecompileResult {
    if (!isPrecompile(address, hardfork)) return error.NotImplemented;

    var gas_used: u64 = 0;
    var output_len: usize = 0;
    const status: RunStatus = @fromBackingInt(guillotine_rs_precompile_run(
        precompileFork(hardfork),
        &address.bytes,
        input.ptr,
        input.len,
        gas_limit,
        &gas_used,
        &output_len,
    ));
    switch (status) {
        .success => {},
        .out_of_gas => return error.OutOfGas,
        else => return error.InvalidInput,
    }
    const output = try allocator.alloc(u8, output_len);
    errdefer allocator.free(output);
    if (!guillotine_rs_precompile_output(output.ptr, output.len)) return error.InvalidInput;
    return .{ .output = output, .gas_used = gas_used };
}

test "isPrecompile - Frontier" {
    const testing = std.testing;

    try testing.expect(isPrecompile(Address.fromU256(0x01), .FRONTIER));
    try testing.expect(isPrecompile(Address.fromU256(0x04), .FRONTIER));
    try testing.expect(!isPrecompile(Address.fromU256(0x05), .FRONTIER));
}

test "isPrecompile - Byzantium" {
    const testing = std.testing;

    try testing.expect(isPrecompile(Address.fromU256(0x01), .BYZANTIUM));
    try testing.expect(isPrecompile(Address.fromU256(0x08), .BYZANTIUM));
    try testing.expect(!isPrecompile(Address.fromU256(0x09), .BYZANTIUM));
}

test "isPrecompile - Istanbul" {
    const testing = std.testing;

    try testing.expect(isPrecompile(Address.fromU256(0x09), .ISTANBUL));
    try testing.expect(!isPrecompile(Address.fromU256(0x0A), .ISTANBUL));
}

test "isPrecompile - Cancun" {
    const testing = std.testing;

    try testing.expect(isPrecompile(Address.fromU256(0x0A), .CANCUN));
    try testing.expect(!isPrecompile(Address.fromU256(0x0B), .CANCUN));
}

test "isPrecompile - Prague" {
    const testing = std.testing;

    try testing.expect(isPrecompile(Address.fromU256(0x0B), .PRAGUE));
    try testing.expect(isPrecompile(Address.fromU256(0x11), .PRAGUE));
    try testing.expect(!isPrecompile(Address.fromU256(0x12), .PRAGUE));
}

test "isPrecompile - Osaka" {
    const testing = std.testing;

    try testing.expect(isPrecompile(P256VERIFY_ADDRESS, .OSAKA));
    try testing.expect(!isPrecompile(P256VERIFY_ADDRESS, .PRAGUE));
    try testing.expect(!isPrecompile(Address.fromU256(0x12), .OSAKA));
}
