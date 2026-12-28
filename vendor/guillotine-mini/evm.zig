/// EVM implementation for tracing and validation
/// This is a simplified, unoptimized EVM that orchestrates execution.
/// Architecture mirrors evm.zig - Evm orchestrates, Frame executes
const std = @import("std");
const log = @import("logger.zig");
const primitives = @import("primitives");
const GasConstants = primitives.GasConstants;
const Address = primitives.Address;
const Frame = @import("frame.zig").Frame;
const Hardfork = primitives.Hardfork;
const host = @import("host.zig");
const errors = @import("errors.zig");
const trace = @import("trace.zig");
const precompiles = @import("precompiles");
const evm_config = @import("evm_config.zig");
const EvmConfig = evm_config.EvmConfig;
const storage_injector = @import("storage_injector.zig");
const StorageInjector = storage_injector.StorageInjector;
const storage_mod = @import("storage.zig");
const async_executor_mod = @import("async_executor.zig");
const access_list_manager_mod = @import("access_list_manager.zig");
const Bytecode = @import("bytecode.zig").Bytecode;
const AccessListManager = access_list_manager_mod.AccessListManager;
const AccessListSnapshot = access_list_manager_mod.AccessListSnapshot;

// Re-export StorageKey from primitives
pub const StorageKey = primitives.StorageKey;
pub const StorageSlotKey = StorageKey; // Backwards compatibility alias

// Re-export from storage module
pub const Storage = storage_mod.Storage;
pub const AsyncDataRequest = storage_mod.AsyncDataRequest;

// For creating snapshots we need access to the snapshot API
// The manager provides snapshot() and restore() methods

pub const BlockContext = struct {
    chain_id: u256,
    block_number: u64,
    block_timestamp: u64,
    block_difficulty: u256,
    block_prevrandao: u256,
    block_coinbase: primitives.Address,
    block_gas_limit: u64,
    block_base_fee: u256,
    blob_base_fee: u256,
};

/// Creates a configured EVM instance type.
pub fn Evm(comptime config: EvmConfig) type {
    // Import Frame with matching config
    const frame_mod = @import("frame.zig");
    const FrameType = frame_mod.Frame(config);

    // Import new API types with config
    const call_params = @import("call_params.zig");
    const call_result = @import("call_result.zig");

    return struct {
        const Self = @This();

        pub const CallParams = call_params.CallParams(config);
        pub const CallResult = call_result.CallResult(config);

        // Create AsyncExecutor type for this EVM
        pub const AsyncExecutorType = async_executor_mod.AsyncExecutor(Self, CallParams, CallResult);

        // Re-export async types from executor
        pub const CallOrContinueInput = AsyncExecutorType.CallOrContinueInput;
        pub const CallOrContinueOutput = AsyncExecutorType.CallOrContinueOutput;

        /// Live frames. The handle keeps the capacity for the deepest call chain.
        frames: std.ArrayList(FrameType) = .empty,
        /// Scratch memory for the stack, memory and output of the frame at each
        /// depth. A new frame reuses the arena of the last one at its depth, so
        /// a transaction holds memory for its live frames and not for every call.
        frame_arenas: std.ArrayList(std.heap.ArenaAllocator) = .empty,
        storage: Storage,
        created_accounts: std.AutoHashMap(primitives.Address, void),
        selfdestructed_accounts: std.array_hash_map.Auto(primitives.Address, void), // EIP-6780: Track accounts marked for deletion
        touched_accounts: std.AutoHashMap(primitives.Address, void), // Pre-Paris: Track touched accounts for deletion if empty
        balances: std.AutoHashMap(primitives.Address, u256),
        nonces: std.AutoHashMap(primitives.Address, u64),
        code: std.AutoHashMap(primitives.Address, []const u8),
        /// Hash of each code buffer read by EXTCODEHASH in this transaction.
        code_hashes: std.AutoHashMap(CodeKey, u256),
        /// Jump destinations of each stored code buffer run in this transaction.
        analyses: std.AutoHashMap(CodeKey, Bytecode),
        access_list_manager: AccessListManager,
        gas_refund: u64,
        /// Balance, nonce and code changes made by this transaction, oldest first.
        account_journal: std.ArrayList(AccountChange),
        // A suspended async transaction keeps its checkpoint until completion.
        transaction_checkpoint: ?Checkpoint = null,
        hardfork: Hardfork = Hardfork.DEFAULT,
        fork_transition: ?primitives.ForkTransition = null,
        origin: primitives.Address,
        gas_price: u256,
        host: ?host.HostInterface,
        arena: std.heap.ArenaAllocator,
        allocator: std.mem.Allocator,
        tracer: ?*trace.Tracer = null,
        block_context: BlockContext,
        blob_versioned_hashes: []const [32]u8 = &[_][32]u8{},
        // Stored state for call() - set via setter methods
        pending_bytecode: []const u8 = &[_]u8{},
        pending_access_list: ?primitives.AccessList.AccessList = null,

        // Config-provided overrides (comptime known)
        opcode_overrides: []const evm_config.OpcodeOverride,
        precompile_overrides: []const evm_config.PrecompileOverride,

        // Buffer for state changes JSON (persists across yields)
        pending_state_changes_buffer: [16384]u8 = undefined,
        pending_state_changes_len: usize = 0,

        // Async executor (initialized after Self is fully constructed)
        async_executor: ?AsyncExecutorType = null,

        // Accumulated logs for current transaction
        logs: std.ArrayList(call_result.Log),

        /// Loader for accounts absent from `code`. See `loadAccount`.
        account_loader: ?AccountLoader = null,

        /// Optional synchronous source for the previous 256 block hashes.
        block_hash_loader: ?BlockHashLoader = null,

        pub const BlockHashLoader = struct {
            context: ?*anyopaque,
            load: *const fn (?*anyopaque, u64, *[32]u8) callconv(.c) bool,
        };

        /// Initialize a new EVM instance
        /// Config provides defaults, but hardfork can be overridden at runtime
        pub fn init(self: *Self, allocator: std.mem.Allocator, h: ?host.HostInterface, hardfork: ?Hardfork, block_context: ?BlockContext, log_level: ?log.LogLevel) void {
            // Set log level if provided
            if (log_level) |level| {
                log.setLogLevel(level);
            }

            self.* = Self{
                .storage = undefined,
                .created_accounts = undefined,
                .code_hashes = undefined,
                .analyses = undefined,
                .selfdestructed_accounts = undefined,
                .touched_accounts = undefined,
                .balances = undefined,
                .nonces = undefined,
                .code = undefined,
                .access_list_manager = undefined,
                .gas_refund = 0,
                .account_journal = undefined,
                .hardfork = hardfork orelse Hardfork.DEFAULT,
                .block_context = block_context orelse .{
                    .chain_id = 1,
                    .block_number = 0,
                    .block_timestamp = 0,
                    .block_difficulty = 0,
                    .block_prevrandao = 0,
                    .block_coinbase = primitives.ZERO_ADDRESS,
                    .block_gas_limit = config.block_gas_limit,
                    .block_base_fee = 0,
                    .blob_base_fee = 0,
                },
                .origin = primitives.ZERO_ADDRESS,
                .gas_price = 0,
                .host = h,
                .arena = std.heap.ArenaAllocator.init(allocator),
                .allocator = allocator,
                .tracer = null,
                .opcode_overrides = config.opcode_overrides,
                .precompile_overrides = config.precompile_overrides,
                .async_executor = null, // Initialized when needed
                .logs = undefined,
            };
            // The allocator points to the arena in this stable EVM allocation.
            const arena_alloc = self.arena.allocator();
            self.balances = .init(arena_alloc);
            self.nonces = .init(arena_alloc);
            self.code = .init(arena_alloc);
            self.storage = Storage.init(arena_alloc, h, null);
        }

        /// Look up custom opcode handler override
        /// Returns null if no override exists for this opcode
        pub fn getOpcodeOverride(self: *const Self, opcode: u8) ?*const anyopaque {
            for (self.opcode_overrides) |override| {
                if (override.opcode == opcode) {
                    return override.handler;
                }
            }
            return null;
        }

        /// Look up custom precompile override
        /// Returns null if no override exists for this address
        pub fn getPrecompileOverride(self: *const Self, address: primitives.Address) ?*const evm_config.PrecompileOverride {
            for (self.precompile_overrides) |*override| {
                if (override.address.equals(address)) {
                    return override;
                }
            }
            return null;
        }

        /// Clean up resources
        pub fn deinit(self: *Self) void {
            self.arena.deinit();
            for (self.frame_arenas.items) |*arena| arena.deinit();
            self.release(std.heap.ArenaAllocator, self.frame_arenas);
            self.release(FrameType, self.frames);
        }

        /// The outer frame at depth 0 and nested frames down to the depth limit.
        const max_frames: usize = @as(usize, config.max_call_depth) + 1;
        /// Reserve room for every depth, so the list never moves while frames
        /// point into it. `alloc` would fill the whole block in safe builds, which
        /// costs far more than a small transaction.
        fn reserve(self: *const Self, comptime T: type, list: *std.ArrayList(T)) !void {
            if (list.capacity >= max_frames) return;
            const block = self.allocator.rawAlloc(@sizeOf(T) * max_frames, .of(T), @returnAddress()) orelse return error.OutOfMemory;
            const slots: [*]T = @ptrCast(@alignCast(block));
            list.* = .initBuffer(slots[0..max_frames]);
        }

        fn release(self: *const Self, comptime T: type, list: std.ArrayList(T)) void {
            if (list.capacity == 0) return;
            const block: [*]u8 = @ptrCast(list.items.ptr);
            self.allocator.rawFree(block[0 .. @sizeOf(T) * list.capacity], .of(T), @returnAddress());
        }

        /// Memory that an idle handle keeps for its next transaction.
        const retained_state: usize = 256 * 1024;
        const retained_frame: usize = 32 * 1024;
        const retained_depth: usize = 8;

        /// Return to the state after `init`, keeping a bounded amount of memory.
        pub fn reset(self: *Self) void {
            var arena = self.arena;
            var frame_arenas = self.frame_arenas;
            const frames = self.frames;
            _ = arena.reset(.{ .retain_with_limit = retained_state });
            while (frame_arenas.items.len > retained_depth) {
                var last = frame_arenas.pop().?;
                last.deinit();
            }
            // The state maps are empty after init, so the arena can be replaced.
            self.init(self.allocator, null, self.hardfork, null, null);
            self.arena = arena;
            self.frame_arenas = frame_arenas;
            self.frames = frames;
            self.frames.clearRetainingCapacity();
        }

        /// Start a frame at the next depth. `stored` code is immutable for the
        /// transaction and analyzed once. Init code borrows the creator's memory,
        /// where a later creation can place different bytes.
        pub fn pushFrame(self: *Self, code: []const u8, stored: bool, gas: i64, caller: primitives.Address, address: primitives.Address, value: u256, calldata: []const u8, is_static: bool) !void {
            const depth = self.frames.items.len;
            if (depth == self.frame_arenas.items.len) {
                self.frame_arenas.appendAssumeCapacity(.init(self.allocator));
            }
            const arena = &self.frame_arenas.items[depth];
            _ = arena.reset(.{ .retain_with_limit = retained_frame });
            const scratch = arena.allocator();
            var frame = try FrameType.init(scratch, &.{}, gas, caller, address, value, calldata, @ptrCast(self), self.hardfork, is_static);
            frame.bytecode = if (stored and self.host == null) try self.analyze(code) else try Bytecode.init(scratch, code);
            self.frames.appendAssumeCapacity(frame);
        }

        fn analyze(self: *Self, code: []const u8) !Bytecode {
            const entry = try self.analyses.getOrPut(.{ .ptr = @intFromPtr(code.ptr), .len = code.len });
            errdefer _ = self.analyses.remove(entry.key_ptr.*);
            if (!entry.found_existing) entry.value_ptr.* = try Bytecode.init(self.arena.allocator(), code);
            return entry.value_ptr.*;
        }

        /// Get the active fork based on block context (handles fork transitions)
        pub fn getActiveFork(self: *const Self) Hardfork {
            if (self.fork_transition) |transition| {
                return transition.getActiveFork(self.block_context.block_number, self.block_context.block_timestamp);
            }
            return self.hardfork;
        }

        /// Initialize internal state (hash maps, lists, etc.) for transaction execution
        /// Must be called before any transaction execution (call or inner_create)
        pub fn initTransactionState(self: *Self, blob_versioned_hashes: ?[]const [32]u8) !void {
            const arena_allocator = self.arena.allocator();
            // Discard any abandoned async transaction before reusing the handle.
            self.finishTransaction(false);
            // Preserve state installed by the caller before execution.
            self.storage.beginTransaction();
            self.gas_refund = 0;
            self.access_list_manager = AccessListManager.init(arena_allocator);
            self.frames.clearRetainingCapacity();
            try self.reserve(FrameType, &self.frames);
            try self.reserve(std.heap.ArenaAllocator, &self.frame_arenas);
            self.logs = .empty;
            self.created_accounts = std.AutoHashMap(primitives.Address, void).init(arena_allocator);
            self.selfdestructed_accounts = .empty;
            self.touched_accounts = std.AutoHashMap(primitives.Address, void).init(arena_allocator);
            self.account_journal = .empty;
            self.code_hashes = std.AutoHashMap(CodeKey, u256).init(arena_allocator);
            self.analyses = std.AutoHashMap(CodeKey, Bytecode).init(arena_allocator);

            // Set blob versioned hashes for EIP-4844
            // CRITICAL: Must copy blob hashes into arena to ensure correct lifetime
            // The caller may free the hashes after passing them to us, so we need our own copy
            if (blob_versioned_hashes) |hashes| {
                // Allocate space in arena for blob hashes
                const hashes_copy = try arena_allocator.alloc([32]u8, hashes.len);
                // Copy each hash
                for (hashes, 0..) |hash, i| {
                    hashes_copy[i] = hash;
                }
                self.blob_versioned_hashes = hashes_copy;
            } else {
                self.blob_versioned_hashes = &[_][32]u8{};
            }
        }

        /// Set tracer for EIP-3155 trace capture
        pub fn setTracer(self: *Self, tracer: *trace.Tracer) void {
            self.tracer = tracer;
        }

        pub fn accessAddress(self: *Self, address: primitives.Address) !u64 {
            if (self.hardfork.isBefore(.BERLIN)) {
                @branchHint(.cold);
                // Pre-Berlin: No warm/cold access costs (EIP-2929 introduced in Berlin)
                // The base call cost is already charged in the CALL opcode
                return 0;
            }

            return try self.access_list_manager.accessAddress(address);
        }

        /// Access a storage slot and return the gas cost (EIP-2929 warm/cold)
        pub fn accessStorageSlot(self: *Self, contract_address: primitives.Address, slot: u256) !u64 {
            if (self.hardfork.isBefore(.BERLIN)) {
                @branchHint(.cold);
                // EIP-150 and EIP-1884 raised the flat SLOAD cost.
                if (self.hardfork.isBefore(.TANGERINE_WHISTLE)) return 50;
                return if (self.hardfork.isBefore(.ISTANBUL)) 200 else GasConstants.IstanbulSloadGas;
            }

            return try self.access_list_manager.accessStorageSlot(contract_address, slot);
        }

        /// The value an account field had before a change. Null means native state
        /// had no entry, so undoing the change lets `loadAccount` read it again.
        const AccountChange = struct {
            address: primitives.Address,
            previous: union(enum) { balance: ?u256, nonce: ?u64, code: ?[]const u8 },
        };

        /// Set a balance and record the previous value for `revertTo`.
        /// Execution must use this instead of writing `balances` or the host directly.
        pub fn setBalanceWithSnapshot(self: *Self, addr: primitives.Address, new_balance: u256) !void {
            const previous = if (self.host) |h| h.getBalance(addr) else self.balances.get(addr);
            try self.account_journal.append(self.arena.allocator(), .{ .address = addr, .previous = .{ .balance = previous } });
            if (self.host) |h| h.setBalance(addr, new_balance) else try self.balances.put(addr, new_balance);
        }

        /// Set a nonce and record the previous value for `revertTo`.
        fn setNonceWithSnapshot(self: *Self, addr: primitives.Address, new_nonce: u64) !void {
            const previous = if (self.host) |h| h.getNonce(addr) else self.nonces.get(addr);
            try self.account_journal.append(self.arena.allocator(), .{ .address = addr, .previous = .{ .nonce = previous } });
            if (self.host) |h| h.setNonce(addr, new_nonce) else try self.nonces.put(addr, new_nonce);
        }

        /// Set code and record the previous value for `revertTo`. Without a host,
        /// `new_code` must outlive the transaction.
        fn setCodeWithSnapshot(self: *Self, addr: primitives.Address, new_code: []const u8) !void {
            const previous = if (self.host) |h| h.getCode(addr) else self.code.get(addr);
            try self.account_journal.append(self.arena.allocator(), .{ .address = addr, .previous = .{ .code = previous } });
            if (self.host) |h| h.setCode(addr, new_code) else try self.code.put(addr, new_code);
        }

        /// Everything a failed CALL or CREATE frame must undo, as positions in
        /// append-only records. Taking one copies no state, so its cost does not
        /// grow with the slots and accounts the transaction has touched.
        const Checkpoint = struct {
            gas_refund: u64,
            log_count: usize,
            account_change_count: usize,
            storage_change_count: usize,
            selfdestructed_count: usize,
            access_list: AccessListSnapshot,
        };

        /// Mark the state before a frame changes it. A frame that succeeds needs
        /// no commit: its journal entries stay available to its callers' checkpoints.
        fn checkpoint(self: *const Self) Checkpoint {
            return .{
                .gas_refund = self.gas_refund,
                .log_count = self.logs.items.len,
                .account_change_count = self.account_journal.items.len,
                .storage_change_count = self.storage.journal.items.len,
                .selfdestructed_count = self.selfdestructed_accounts.count(),
                .access_list = self.access_list_manager.snapshot(),
            };
        }

        /// Keep the same rollback boundary for the initial transfer and the
        /// whole call tree. Even a zero-value transaction can move funds inside.
        pub fn beginTransaction(self: *Self, caller: primitives.Address, address: primitives.Address, value: u256) !void {
            self.transaction_checkpoint = self.checkpoint();
            errdefer self.finishTransaction(false);
            if (value == 0) {
                if (self.hardfork.isBefore(.SPURIOUS_DRAGON) and self.host == null) {
                    try self.loadAccount(address);
                    if (!self.balances.contains(address)) try self.setBalanceWithSnapshot(address, 0);
                }
                return;
            }

            try self.loadAccount(caller);
            const balance = self.get_balance(caller);
            if (balance < value) return error.InsufficientBalance;
            if (caller.equals(address)) return;

            try self.loadAccount(address);
            const total = try std.math.add(u256, self.get_balance(address), value);
            try self.setBalanceWithSnapshot(caller, balance - value);
            try self.setBalanceWithSnapshot(address, total);
        }

        fn finishTransaction(self: *Self, success: bool) void {
            const saved = self.transaction_checkpoint orelse return;
            self.transaction_checkpoint = null;
            if (!success) self.revertTo(saved);
        }

        /// Undo every state change made since `saved`. Use each checkpoint once.
        fn revertTo(self: *Self, saved: Checkpoint) void {
            self.gas_refund = saved.gas_refund;
            self.logs.shrinkRetainingCapacity(saved.log_count);
            while (self.account_journal.items.len > saved.account_change_count) {
                const change = self.account_journal.pop().?;
                switch (change.previous) {
                    .balance => |previous| if (self.host) |h| h.setBalance(change.address, previous.?) else restoreEntry(&self.balances, change.address, previous),
                    .nonce => |previous| if (self.host) |h| h.setNonce(change.address, previous.?) else restoreEntry(&self.nonces, change.address, previous),
                    .code => |previous| if (self.host) |h| h.setCode(change.address, previous.?) else restoreEntry(&self.code, change.address, previous),
                }
            }
            self.access_list_manager.restore(saved.access_list);
            // Accounts are only appended until the transaction clears the set.
            const kept = @min(saved.selfdestructed_count, self.selfdestructed_accounts.count());
            self.selfdestructed_accounts.shrinkRetainingCapacity(kept);
            self.storage.revertTo(saved.storage_change_count);
        }

        /// Put back a journalled value. Changes are undone newest first, so an
        /// entry with a previous value is still present and this never allocates.
        fn restoreEntry(map: anytype, address: primitives.Address, previous: anytype) void {
            if (previous) |value| {
                map.putAssumeCapacity(address, value);
            } else {
                _ = map.remove(address);
            }
        }

        /// Pre-warm addresses for transaction initialization
        fn preWarmAddresses(self: *Self, addresses: []const primitives.Address) !void {
            self.access_list_manager.preWarmAddresses(addresses) catch {
                return errors.CallError.StorageError;
            };
        }

        /// Synchronous loader for persistent account state. The callback writes
        /// a 32-byte big-endian balance, the nonce and a code slice that stays
        /// valid until the next callback, and returns false on failure.
        pub const AccountLoader = struct {
            context: ?*anyopaque,
            load: *const fn (
                context: ?*anyopaque,
                address: *const [20]u8,
                balance_out: *[32]u8,
                nonce_out: *u64,
                code_out: *?[*]const u8,
                code_len_out: *usize,
            ) callconv(.c) bool,
        };

        /// Load the parts of an account that native state lacks through
        /// `account_loader`. Values already present are kept.
        pub fn loadAccount(self: *Self, address: primitives.Address) !void {
            if (self.host != null) return;
            if (self.code.contains(address) and self.balances.contains(address) and self.nonces.contains(address)) return;
            const loader = self.account_loader orelse return;
            var balance_bytes: [32]u8 = undefined;
            var nonce: u64 = 0;
            var code_ptr: ?[*]const u8 = null;
            var code_len: usize = 0;
            if (!loader.load(loader.context, &address.bytes, &balance_bytes, &nonce, &code_ptr, &code_len)) {
                return errors.CallError.StorageError;
            }
            // Pre-EIP-161 the absence of a balance entry distinguishes an
            // absent account from one that exists with all fields zero.
            if (code_ptr == null) {
                if (code_len != 0) return errors.CallError.StorageError;
                if (self.hardfork.isBefore(.SPURIOUS_DRAGON)) return;
            }
            if (!self.code.contains(address)) {
                const code = if (code_len == 0) &[_]u8{} else try self.arena.allocator().dupe(u8, code_ptr.?[0..code_len]);
                try self.code.put(address, code);
            }
            if (!self.balances.contains(address)) {
                try self.balances.put(address, std.mem.readInt(u256, &balance_bytes, .big));
            }
            if (!self.nonces.contains(address)) try self.nonces.put(address, nonce);
        }

        /// Get nonce for an address
        pub fn getNonce(self: *Self, address: primitives.Address) u64 {
            if (self.host) |h| {
                return h.getNonce(address);
            }
            return self.nonces.get(address) orelse 0;
        }

        /// Compute CREATE address: keccak256(rlp([sender, nonce]))[12:]
        pub fn computeCreateAddress(self: *Self, sender: primitives.Address, nonce: u64) !primitives.Address {
            _ = self;
            // RLP encoding of [sender (20 bytes), nonce]
            // For simplicity, use a fixed buffer (max size for nonce encoding is small)
            var buffer: [64]u8 = undefined;
            var writer = std.Io.Writer.fixed(&buffer);

            // Calculate nonce encoding length
            const nonce_len: usize = blk: {
                if (nonce == 0) break :blk 1;
                if (nonce < 128) break :blk 1;
                var n = nonce;
                var len: usize = 0;
                while (n > 0) : (n >>= 8) {
                    len += 1;
                }
                break :blk len + 1; // +1 for length prefix
            };

            // RLP list prefix
            const list_len = 21 + nonce_len;
            try writer.writeByte(0xc0 + @as(u8, @intCast(list_len)));

            // RLP encode sender address (20 bytes, so 0x80 + 20 = 0x94)
            try writer.writeByte(0x94);
            try writer.writeAll(&sender.bytes);

            // RLP encode nonce
            if (nonce == 0) {
                try writer.writeByte(0x80);
            } else if (nonce < 128) {
                try writer.writeByte(@intCast(nonce));
            } else {
                var nonce_bytes: [8]u8 = undefined;
                std.mem.writeInt(u64, &nonce_bytes, nonce, .big);
                var start: usize = 0;
                while (start < 8 and nonce_bytes[start] == 0) : (start += 1) {}
                const nonce_byte_len = 8 - start;
                try writer.writeByte(0x80 + @as(u8, @intCast(nonce_byte_len)));
                try writer.writeAll(nonce_bytes[start..]);
            }

            const rlp_data = writer.buffered();

            // Compute keccak256 hash
            var hash: [32]u8 = undefined;
            std.crypto.hash.sha3.Keccak256.hash(rlp_data, &hash, .{});

            // Take last 20 bytes as address
            var addr: primitives.Address = undefined;
            @memcpy(&addr.bytes, hash[12..32]);
            return addr;
        }

        /// Compute CREATE2 address: keccak256(0xff ++ sender ++ salt ++ keccak256(init_code))[12:]
        pub fn computeCreate2Address(self: *Self, sender: primitives.Address, salt: u256, init_code: []const u8) !primitives.Address {
            _ = self;
            // Compute keccak256(init_code)
            var init_code_hash: [32]u8 = undefined;
            std.crypto.hash.sha3.Keccak256.hash(init_code, &init_code_hash, .{});

            // Compute keccak256(0xff ++ sender ++ salt ++ init_code_hash)
            var buffer: [85]u8 = undefined; // 1 + 20 + 32 + 32
            buffer[0] = 0xff;
            @memcpy(buffer[1..21], &sender.bytes);

            // Convert salt to bytes (big-endian)
            var salt_bytes: [32]u8 = undefined;
            std.mem.writeInt(u256, &salt_bytes, salt, .big);
            @memcpy(buffer[21..53], &salt_bytes);

            @memcpy(buffer[53..85], &init_code_hash);

            var hash: [32]u8 = undefined;
            std.crypto.hash.sha3.Keccak256.hash(&buffer, &hash, .{});

            // Take last 20 bytes as address
            var addr: primitives.Address = undefined;
            @memcpy(&addr.bytes, hash[12..32]);
            return addr;
        }

        /// Both execution paths enter here once per outer call. Nested frames
        /// change CALLER without replacing the transaction's ORIGIN.
        pub fn prepareTransactionContext(self: *Self, caller: primitives.Address, target: primitives.Address) errors.CallError!void {
            self.origin = caller;
            if (!self.hardfork.isAtLeast(.BERLIN)) return;

            // EIP-2929 warms both participants, including a zero destination.
            var warm = [3]primitives.Address{ caller, target, undefined };
            var count: usize = 2;

            // EIP-3651 (Shanghai+): Coinbase address is pre-warmed at transaction start
            if (self.hardfork.isAtLeast(.SHANGHAI)) {
                @branchHint(.likely);
                warm[count] = self.block_context.block_coinbase;
                count += 1;
            }

            // Pre-warm origin, target, and coinbase
            try self.preWarmAddresses(warm[0..count]);

            // Pre-warm precompiles
            // EIP-2929: Precompiles are always warm at transaction start
            // The dispatcher owns the active range, so a warm address is
            // always one that executes as a precompile.
            var precompile_addrs: [0x12]primitives.Address = undefined;
            var precompile_count: usize = precompiles.lastContiguous(self.hardfork);
            for (precompile_addrs[0..precompile_count], 1..) |*entry, i| {
                entry.* = primitives.Address.fromU256(i);
            }
            if (precompiles.isPrecompile(precompiles.P256VERIFY_ADDRESS, self.hardfork)) {
                precompile_addrs[precompile_count] = precompiles.P256VERIFY_ADDRESS;
                precompile_count += 1;
            }
            try self.preWarmAddresses(precompile_addrs[0..precompile_count]);
        }

        /// Set bytecode for the next call() invocation
        pub fn setBytecode(self: *Self, bytecode: []const u8) void {
            self.pending_bytecode = bytecode;
        }

        /// Set access list for the next call() invocation
        pub fn setAccessList(self: *Self, access_list: ?primitives.AccessList.AccessList) void {
            self.pending_access_list = access_list;
        }

        /// Set blob versioned hashes for the next call() invocation
        pub fn setBlobVersionedHashes(self: *Self, hashes: []const [32]u8) void {
            self.blob_versioned_hashes = hashes;
        }

        /// Execute bytecode (main entry point like evm.execute)
        pub fn call(
            self: *Self,
            params: CallParams,
        ) CallResult {
            // Helper to return failure - if allocation fails, return static failure
            const makeFailure = struct {
                fn call(allocator: std.mem.Allocator, gas_left: u64) CallResult {
                    return CallResult.failure(allocator, gas_left) catch CallResult{
                        .success = false,
                        .gas_left = gas_left,
                        .output = &.{},
                    };
                }
            }.call;

            // Validate parameters
            params.validate() catch {
                return makeFailure(self.arena.allocator(), 0);
            };

            // Extract common parameters
            const caller = params.getCaller();
            const gas = @as(i64, @intCast(params.getGas()));
            const is_create = params.isCreate();

            // Determine target address and value
            const address: primitives.Address = if (is_create) blk: {
                // For CREATE operations, compute the new contract address
                if (params == .create2) {
                    // CREATE2: address = keccak256(0xff ++ caller ++ salt ++ keccak256(init_code))[12:]
                    const init_code = params.getInput();
                    const salt = params.create2.salt;
                    break :blk self.computeCreate2Address(caller, salt, init_code) catch {
                        return makeFailure(self.arena.allocator(), 0);
                    };
                } else {
                    // CREATE: address = keccak256(rlp([caller, nonce]))[12:]
                    const nonce = self.getNonce(caller);
                    break :blk self.computeCreateAddress(caller, nonce) catch {
                        return makeFailure(self.arena.allocator(), 0);
                    };
                }
            } else params.get_to().?;

            const value = switch (params) {
                .call => |p| p.value,
                .callcode => |p| p.value,
                .create => |p| p.value,
                .create2 => |p| p.value,
                .delegatecall, .staticcall => 0,
            };

            const calldata = params.getInput();
            const bytecode = self.pending_bytecode;
            const blob_versioned_hashes = if (self.blob_versioned_hashes.len > 0) self.blob_versioned_hashes else null;
            const access_list = self.pending_access_list;

            // Initialize transaction state
            self.initTransactionState(blob_versioned_hashes) catch {
                return makeFailure(self.arena.allocator(), 0);
            };

            self.prepareTransactionContext(caller, address) catch {
                return makeFailure(self.arena.allocator(), 0);
            };

            // Pre-warm access list (EIP-2929/EIP-2930)
            if (access_list) |list| {
                self.access_list_manager.preWarmFromAccessList(list) catch {
                    return makeFailure(self.arena.allocator(), 0);
                };
            }

            self.beginTransaction(caller, address, value) catch {
                return makeFailure(self.arena.allocator(), 0);
            };
            // Every early failure rolls back unless success was recorded first.
            defer self.finishTransaction(false);

            // Note: intrinsic gas should be deducted by the caller (e.g., test runner)
            // before calling this function. This function receives gas that's already
            // net of intrinsic costs, similar to inner_call().

            // Dispatch by the original call address before considering stored code.
            // Creation executes initcode and never invokes a precompile.
            const is_precompile = !is_create and precompiles.isPrecompile(address, self.hardfork);
            if (is_precompile or bytecode.len == 0) {
                if (is_precompile) {
                    // Use the precompiles module to handle all precompile execution
                    const result = precompiles.execute(
                        self.arena.allocator(),
                        address,
                        calldata,
                        @intCast(gas),
                        self.hardfork,
                    ) catch |err| {
                        return CallResult{
                            .success = false,
                            .halt = if (err == error.OutOfGas) .precompile_out_of_gas else .precompile_failed,
                            .gas_left = 0,
                            .output = &[_]u8{},
                            .refund_counter = self.gas_refund,
                        };
                    };

                    // Reset transaction-scoped caches
                    self.access_list_manager.clear();

                    // Clear transient storage at end of transaction (EIP-1153)
                    self.storage.clearTransient();

                    // Delete selfdestructed accounts at end of transaction (EIP-6780)
                    var selfdestruct_it = self.selfdestructed_accounts.iterator();
                    while (selfdestruct_it.next()) |entry| {
                        const addr = entry.key_ptr.*;
                        if (self.host) |h| {
                            // Clear all account state: balance (should already be 0), code, nonce, and storage
                            h.setBalance(addr, 0);
                            h.setCode(addr, &[_]u8{});
                            h.setNonce(addr, 0);

                            // Clear permanent storage for self-destructed account
                            var storage_it = self.storage.storage.iterator();
                            while (storage_it.next()) |storage_entry| {
                                const key = storage_entry.key_ptr.*;
                                if (std.mem.eql(u8, &key.address, &addr.bytes)) {
                                    h.setStorage(addr, key.slot, 0);
                                }
                            }
                        } else {
                            // Clear all account state in EVM storage
                            // If allocation fails during cleanup, skip clearing (transaction is ending anyway)
                            self.balances.put(addr, 0) catch continue;
                            self.code.put(addr, &[_]u8{}) catch continue;
                            self.nonces.put(addr, 0) catch continue;

                            // Clear storage
                            var storage_it = self.storage.storage.iterator();
                            while (storage_it.next()) |storage_entry| {
                                const key = storage_entry.key_ptr.*;
                                if (std.mem.eql(u8, &key.address, &addr.bytes)) {
                                    _ = self.storage.storage.remove(key);
                                }
                            }
                        }
                    }
                    self.selfdestructed_accounts.clearRetainingCapacity();

                    self.finishTransaction(true);
                    return CallResult{
                        .success = true,
                        .completion_opcode = 0xf3,
                        .gas_left = @as(u64, @intCast(gas)) - result.gas_used,
                        .output = result.output,
                        .refund_counter = self.gas_refund,
                    };
                }

                // For non-precompile empty accounts, return success with no output
                // Reset transaction-scoped caches
                self.access_list_manager.clear();
                self.storage.clearTransient();
                self.selfdestructed_accounts.clearRetainingCapacity();

                self.finishTransaction(true);
                return CallResult{
                    .success = true,
                    .completion_opcode = 0x00,
                    .gas_left = @intCast(gas),
                    .output = &[_]u8{},
                    .refund_counter = self.gas_refund,
                };
            }

            // Create and push frame onto stack
            // The outer transaction is never static.
            self.pushFrame(bytecode, true, gas, caller, address, value, calldata, false) catch {
                return makeFailure(self.arena.allocator(), 0);
            };
            defer _ = self.frames.pop();

            // Execute the frame (don't cache pointer - it may become invalid during nested calls)
            self.frames.items[self.frames.items.len - 1].execute() catch |err| {
                var failed = makeFailure(self.arena.allocator(), 0);
                failed.halt = frameHalt(&self.frames.items[self.frames.items.len - 1], err);
                return failed;
            };

            // Get frame results (refetch pointer after execution)
            const frame = &self.frames.items[self.frames.items.len - 1];
            const output = self.arena.allocator().alloc(u8, frame.output.len) catch {
                return makeFailure(self.arena.allocator(), 0);
            };
            @memcpy(output, frame.output);

            const gas_left = @as(u64, @intCast(@max(frame.gas_remaining, 0)));
            // Note: Gas refunds are NOT applied here. They should be applied by the caller
            // (test runner) after calculating coinbase payment based on gas actually consumed.
            // The refund counter is NOT reset here - caller needs access to it.

            self.finishTransaction(!frame.reverted);

            // Return result (execution gas left; intrinsic gas handled by caller)
            var result = if (frame.reverted)
                CallResult.revert_with_data(self.arena.allocator(), gas_left, output) catch unreachable
            else
                CallResult.success_with_logs(self.arena.allocator(), gas_left, output, self.logs.items) catch unreachable;

            // STOP, RETURN and SELFDESTRUCT leave pc on the instruction.
            // Falling off the bytecode has the same semantics as STOP.
            if (result.success) result.completion_opcode = frame.getCurrentOpcode() orelse 0x00;

            // Set created address for CREATE operations
            if (is_create and !frame.reverted) {
                result.created_address = address;
            }

            return self.completeCall(result);
        }

        fn frameHalt(fault: *const FrameType, err: anyerror) CallResult.Halt {
            const op = fault.getCurrentOpcode() orelse return .none;
            return switch (err) {
                error.OutOfGas => .basic_out_of_gas,
                error.MemoryOutOfGas => .memory_out_of_gas,
                error.SstoreSentryOutOfGas => .sstore_sentry_out_of_gas,
                error.ReturnDataOutOfOffset => .return_data_out_of_offset,
                error.InvalidOperandOutOfGas => .invalid_operand_out_of_gas,
                error.CreateInitCodeSizeLimit => .initcode_too_large,
                error.OpcodeNotFound => .opcode_not_found,
                error.InvalidOpcode => CallResult.Halt.invalidOpcode(op, fault.gas_remaining),
                error.InvalidJump => .invalid_jump,
                // A destination too wide to index is also an invalid jump.
                error.OutOfBounds => if (op == 0x56 or op == 0x57) .invalid_jump else .none,
                error.StackOverflow => .stack_overflow,
                // REVM 30's DUP and SWAP report StackOverflow on any
                // failed stack operation, including a missing source.
                error.StackUnderflow => if (op >= 0x80 and op <= 0x9f) .stack_overflow else .stack_underflow,
                else => .none,
            };
        }

        /// The synchronous adapter supplies the address derived from the
        /// sender's pre-state. inner_create independently derives it from
        /// the nonce after charging the sender, and owns the endowment,
        /// constructor checkpoint, collision checks and code deposit.
        pub fn createTransaction(self: *Self, caller: primitives.Address, target: primitives.Address, value: u256, gas: u64) !CallResult {
            try self.initTransactionState(if (self.blob_versioned_hashes.len == 0) null else self.blob_versioned_hashes);
            try self.prepareTransactionContext(caller, target);
            if (self.pending_access_list) |list| try self.access_list_manager.preWarmFromAccessList(list);
            const nonce = self.getNonce(caller);
            try self.setNonceWithSnapshot(caller, try std.math.add(u64, nonce, 1));
            const made = try self.inner_create(value, self.pending_bytecode, gas, null);
            const arena = self.arena.allocator();
            if (!made.success) {
                var failed = try CallResult.revert_with_data(arena, made.gas_left, made.output);
                failed.halt = made.halt;
                return self.completeCall(failed);
            }
            if (!made.address.equals(target)) return error.InvalidAddress;
            // Read the exact deposit before finalizing same-frame deletions.
            const runtime = self.code.get(target) orelse return error.MissingDeposit;
            var result = try CallResult.success_with_logs(arena, made.gas_left, runtime, self.logs.items);
            result.created_address = target;
            result.completion_opcode = 0xf3;
            return self.completeCall(result);
        }

        fn completeCall(self: *Self, result: CallResult) CallResult {
            // Reset transaction-scoped caches
            self.access_list_manager.clear();

            // Clear transient storage at end of transaction (EIP-1153)
            self.storage.clearTransient();

            // Clear logs buffer for next transaction
            self.logs.clearRetainingCapacity();

            // Delete selfdestructed accounts at end of transaction (EIP-6780)
            // This must happen AFTER transient storage is cleared since transient storage
            // should be accessible during the transaction even after SELFDESTRUCT
            var selfdestruct_it = self.selfdestructed_accounts.iterator();
            while (selfdestruct_it.next()) |entry| {
                const addr = entry.key_ptr.*;
                if (self.host) |h| {
                    // Clear all account state: balance (should already be 0), code, nonce, and storage
                    h.setBalance(addr, 0);
                    h.setCode(addr, &[_]u8{});
                    h.setNonce(addr, 0);

                    // Clear permanent storage for self-destructed account
                    // Per Python reference: destroy_account calls destroy_storage
                    // We need to iterate and clear all storage slots for this address
                    var storage_it = self.storage.storage.iterator();
                    while (storage_it.next()) |storage_entry| {
                        const key = storage_entry.key_ptr.*;
                        if (std.mem.eql(u8, &key.address, &addr.bytes)) {
                            h.setStorage(addr, key.slot, 0);
                        }
                    }
                } else {
                    // Clear all account state in EVM storage
                    // Note: In non-host mode, we use arena allocation so memory will be reclaimed
                    // when the arena is freed. We simply remove storage entries rather than trying to update them.
                    // Clear permanent storage for self-destructed account
                    // Per Python reference: destroy_account calls destroy_storage
                    var storage_it = self.storage.storage.iterator();
                    while (storage_it.next()) |storage_entry| {
                        const key = storage_entry.key_ptr.*;
                        if (std.mem.eql(u8, &key.address, &addr.bytes)) {
                            _ = self.storage.storage.fetchRemove(key);
                        }
                    }
                    // Also clear from original_storage
                    var original_storage_it = self.storage.original_storage.iterator();
                    while (original_storage_it.next()) |storage_entry| {
                        const key = storage_entry.key_ptr.*;
                        if (std.mem.eql(u8, &key.address, &addr.bytes)) {
                            _ = self.storage.original_storage.fetchRemove(key);
                        }
                    }
                    // Clear account state by removing from maps
                    _ = self.balances.fetchRemove(addr);
                    _ = self.code.fetchRemove(addr);
                    _ = self.nonces.fetchRemove(addr);
                }
            }

            // Clear transaction-scoped sets at end of transaction
            // These must be cleared to avoid incorrectly treating accounts as created/selfdestructed
            // in subsequent transactions within the same block
            self.created_accounts.clearRetainingCapacity();
            self.selfdestructed_accounts.clearRetainingCapacity();

            // No cleanup needed - arena handles it
            return result;
        }

        /// Main async execution method - supports yielding for async requests
        /// CRITICAL: NO defer statements that clean up state!
        /// This wraps call() but supports yielding for async data requests
        pub fn callOrContinue(
            self: *Self,
            input: CallOrContinueInput,
        ) !CallOrContinueOutput {
            // Initialize async executor on first use
            if (self.async_executor == null) {
                self.async_executor = AsyncExecutorType.init(self);
            }

            // Yielding preserves the checkpoint. Errors and terminal results do not.
            errdefer self.finishTransaction(false);
            const output = try self.async_executor.?.callOrContinue(input);
            if (output == .result) self.finishTransaction(output.result.success);
            return output;
        }

        /// Execute until we hit a yield point or complete
        /// NO defer statements!
        pub fn executeUntilYieldOrComplete(self: *Self) !CallOrContinueOutput {
            while (self.frames.items.len > 0) {
                const frame = &self.frames.items[self.frames.items.len - 1];

                // Execute frame - may return error.NeedAsyncData
                frame.execute() catch |err| {
                    if (err == error.NeedAsyncData) {
                        // Read the request from evm.async_data_request
                        return switch (self.storage.async_data_request) {
                            .storage => |req| .{ .need_storage = .{
                                .address = req.address,
                                .slot = req.slot,
                            } },
                            .balance => |req| .{ .need_balance = .{ .address = req.address } },
                            .code => |req| .{ .need_code = .{ .address = req.address } },
                            .nonce => |req| .{ .need_nonce = .{ .address = req.address } },
                            .none => error.InvalidAsyncState,
                        };
                    }

                    // Real error - return it (state preserved for debugging)
                    return err;
                };

                // Finalization reads status, output and remaining gas from the last
                // frame and pops it. A storage injector needs that same frame until
                // the caller acknowledges the commit.
                if (self.frames.items.len == 1) {
                    if (self.frames.items[0].reverted) self.finishTransaction(false);
                    if (self.storage.storage_injector == null) return try self.finalizeAndReturnResult();
                    log.debug("executeUntilYieldOrComplete: Last frame, dumping changes", .{});
                    const changes_json = try self.dumpStateChanges();
                    log.debug("executeUntilYieldOrComplete: changes_json.len = {}", .{changes_json.len});
                    return .{ .ready_to_commit = .{ .changes_json = changes_json } };
                }

                // Only completed inner frames reach this point.
                _ = self.frames.pop();
            }

            return try self.finalizeAndReturnResult();
        }

        /// Finalize execution and return result
        /// Called only when we're truly done (after commit if needed)
        pub fn finalizeAndReturnResult(self: *Self) !CallOrContinueOutput {
            // At this point frames should be empty OR we have one frame to finalize
            if (self.frames.items.len > 0) {
                const frame = self.frames.items[self.frames.items.len - 1];
                const output = try self.arena.allocator().dupe(u8, frame.output);
                const gas_left = @as(u64, @intCast(@max(frame.gas_remaining, 0)));
                const success = !frame.reverted;

                // NOW we can pop (we're returning the final result)
                _ = self.frames.pop();

                // Clean up transaction state (safe now)
                self.access_list_manager.clear();
                self.storage.clearTransient();

                return .{ .result = CallResult{
                    .success = success,
                    .gas_left = gas_left,
                    .output = output,
                    .refund_counter = self.gas_refund,
                } };
            }

            return .{ .result = CallResult{
                .success = true,
                .gas_left = 0,
                .output = &.{},
                .refund_counter = self.gas_refund,
            } };
        }

        /// Dump state changes to JSON
        pub fn dumpStateChanges(self: *Self) ![]const u8 {
            if (self.storage.storage_injector) |injector| {
                const result = try injector.dumpChanges(self);
                log.debug("dumpStateChanges: Got {} bytes from injector", .{result.len});
                // Copy to persistent buffer in Evm struct
                const copy_len = @min(result.len, self.pending_state_changes_buffer.len);
                if (copy_len > 0) {
                    @memcpy(self.pending_state_changes_buffer[0..copy_len], result[0..copy_len]);
                }
                self.pending_state_changes_len = copy_len;
                return self.pending_state_changes_buffer[0..copy_len];
            }
            log.debug("dumpStateChanges: No injector, returning empty", .{});
            self.pending_state_changes_len = 0;
            return &.{};
        }

        /// Handle inner call from frame (like evm.inner_call)
        /// Execute a nested EVM call - used for calls from within the EVM (e.g., CALL, DELEGATECALL opcodes).
        /// This handles nested calls and manages depth tracking.
        /// Follows the same API pattern as guillotine performance EVM.
        pub fn inner_call(
            self: *Self,
            params: CallParams,
        ) CallResult {
            // Helper to return failure - if allocation fails, return static failure
            const makeFailure = struct {
                fn call(allocator: std.mem.Allocator, gas_left: u64) CallResult {
                    return CallResult.failure(allocator, gas_left) catch CallResult{
                        .success = false,
                        .gas_left = gas_left,
                        .output = &.{},
                    };
                }
            }.call;
            // Extract parameters from CallParams union
            const address: primitives.Address = switch (params) {
                .call => |p| p.to,
                .callcode => |p| p.to,
                .delegatecall => |p| p.to,
                .staticcall => |p| p.to,
                .create => unreachable, // CREATE should use inner_create
                .create2 => unreachable, // CREATE2 should use inner_create
            };

            const value: u256 = if (params.hasValue()) switch (params) {
                .call => |p| p.value,
                .callcode => |p| p.value,
                else => 0,
            } else 0;

            const input: []const u8 = params.getInput();
            const gas: u64 = params.getGas();

            // Determine call type
            const call_type: enum { Call, CallCode, DelegateCall, StaticCall } = switch (params) {
                .call => .Call,
                .callcode => .CallCode,
                .delegatecall => .DelegateCall,
                .staticcall => .StaticCall,
                else => unreachable,
            };
            // The outer frame has depth 0, so 1,025 frames may be live.
            // Exceeding the depth limit returns the forwarded gas.
            if (self.frames.items.len > config.max_call_depth) {
                return makeFailure(self.arena.allocator(), gas);
            }

            // Load the target's balance, nonce and code before the transfer and code lookup.
            // A designation takes its instructions from another account.
            self.loadAccount(address) catch return makeFailure(self.arena.allocator(), gas);
            if (self.delegate(address)) |target| {
                self.loadAccount(target) catch return makeFailure(self.arena.allocator(), gas);
            }

            // Get caller and execution context address based on call type
            // For CALL: caller = current frame's address, execution address = target address
            // For DELEGATECALL: caller = current frame's caller, execution address = current frame's address (code from target)
            // For CALLCODE: caller = current frame's address, execution address = current frame's address (code from target)
            // For STATICCALL: same as CALL but with static mode
            const current_frame = self.getCurrentFrame();
            const frame_caller = if (current_frame) |frame| frame.address else self.origin;
            const frame_caller_caller = if (current_frame) |frame| frame.caller else self.origin;

            // CALLCODE must cover the value like CALL, but executes in the
            // same account. A failed check returns all forwarded gas.
            if (call_type == .CallCode and value > self.get_balance(frame_caller)) {
                return makeFailure(self.arena.allocator(), gas);
            }

            const saved = self.checkpoint();

            const execution_caller: primitives.Address = switch (call_type) {
                .Call, .StaticCall => frame_caller,
                .DelegateCall => frame_caller_caller,
                .CallCode => frame_caller,
            };

            const execution_address: primitives.Address = switch (call_type) {
                .Call, .StaticCall => address,
                .DelegateCall, .CallCode => frame_caller,
            };

            // Handle balance transfer if value > 0 (only for regular CALL)
            if (value > 0 and call_type == .Call) {
                const caller_balance = if (self.host) |h| h.getBalance(frame_caller) else self.balances.get(frame_caller) orelse 0;
                if (caller_balance < value) {
                    // Insufficient balance - call fails
                    // std.debug.print("CALL FAILED: insufficient balance (caller={any} needs {} has {})\n", .{frame_caller.bytes, value, caller_balance});
                    return makeFailure(self.arena.allocator(), gas);
                }

                // Transfer balance using snapshot mechanism for proper revert handling
                self.setBalanceWithSnapshot(frame_caller, caller_balance - value) catch {
                    self.revertTo(saved);
                    return makeFailure(self.arena.allocator(), gas);
                };
                const callee_balance = if (self.host) |h| h.getBalance(address) else self.balances.get(address) orelse 0;
                self.setBalanceWithSnapshot(address, callee_balance + value) catch {
                    self.revertTo(saved);
                    return makeFailure(self.arena.allocator(), gas);
                };
            }

            // A successful legacy CALL creates its destination even at zero
            // value. Journal the touch so an enclosing failure removes it.
            if (call_type == .Call and value == 0 and self.hardfork.isBefore(.SPURIOUS_DRAGON) and
                self.host == null and !self.balances.contains(address))
            {
                self.setBalanceWithSnapshot(address, 0) catch {
                    self.revertTo(saved);
                    return makeFailure(self.arena.allocator(), gas);
                };
            }

            // Get code for the target address
            const code = self.get_code(address);
            const is_precompile = precompiles.isPrecompile(address, self.hardfork);
            // std.debug.print("DEBUG inner_call: address={any} code.len={} frames={}\n", .{address.bytes, code.len, self.frames.items.len});
            if (code.len == 0 or is_precompile) {
                // Check for JavaScript custom precompile handler first
                const root_c = @import("root_c.zig");
                var output_len: usize = 0;
                var output_ptr: [*]u8 = undefined;
                var gas_used: u64 = 0;

                if (root_c.tryCallJsPrecompileHandler(
                    &address.bytes,
                    input.ptr,
                    input.len,
                    gas,
                    &output_len,
                    &output_ptr,
                    &gas_used,
                )) {
                    // JavaScript precompile handler executed successfully
                    const output = if (output_len > 0) output_ptr[0..output_len] else &[_]u8{};
                    return CallResult{
                        .success = true,
                        .gas_left = gas - gas_used,
                        .output = output,
                    };
                }

                // Check for config-based precompile override (native Zig handlers)
                if (self.getPrecompileOverride(address)) |override| {
                    const result = override.execute(
                        override.context,
                        self.arena.allocator(),
                        input,
                        gas,
                    ) catch |err| {
                        std.debug.print("Custom precompile execution error: {}\n", .{err});
                        self.revertTo(saved);
                        return makeFailure(self.arena.allocator(), 0);
                    };

                    return CallResult{
                        .success = true,
                        .gas_left = gas - result.gas_used,
                        .output = result.output,
                    };
                }

                // Check if this is a standard precompile address (hardfork-aware)
                if (is_precompile) {
                    // Use the precompiles module to handle all precompile execution
                    const result = precompiles.execute(
                        self.arena.allocator(),
                        address,
                        input,
                        gas,
                        self.hardfork,
                    ) catch {
                        self.revertTo(saved);
                        return makeFailure(self.arena.allocator(), 0);
                    };

                    return CallResult{
                        .success = true,
                        .gas_left = gas - result.gas_used,
                        .output = result.output,
                    };
                }

                // For non-precompile empty accounts, return success with no output
                return CallResult.success_empty(self.arena.allocator(), gas) catch CallResult{
                    .success = true,
                    .gas_left = gas,
                    .output = &.{},
                };
            }

            // Create and push frame onto stack
            // Use execution_caller and execution_address which are determined by call_type

            // Determine if this call should be static
            // STATICCALL creates a static context, and static context propagates to all nested calls
            const parent_is_static = if (self.getCurrentFrame()) |frame| frame.is_static else false;
            const is_static = parent_is_static or call_type == .StaticCall;

            // Safely cast gas to i64 - if it exceeds i64::MAX, cap it (shouldn't happen in practice)
            const frame_gas = std.math.cast(i64, gas) orelse std.math.maxInt(i64);
            // DELEGATECALL inherits msg.value without transferring funds.
            const frame_value = if (call_type == .DelegateCall and current_frame != null) current_frame.?.value else value;
            self.pushFrame(code, true, frame_gas, execution_caller, execution_address, frame_value, input, is_static) catch {
                self.revertTo(saved);
                return makeFailure(self.arena.allocator(), 0);
            };
            defer _ = self.frames.pop();

            // Execute frame (don't cache pointer - it may become invalid during nested calls)
            self.frames.items[self.frames.items.len - 1].execute() catch {
                self.revertTo(saved);
                return makeFailure(self.arena.allocator(), 0);
            };

            // Get frame results (refetch pointer after execution)
            const frame = &self.frames.items[self.frames.items.len - 1];

            // Store return data
            const output = if (frame.output.len > 0) blk: {
                const output_copy = self.arena.allocator().alloc(u8, frame.output.len) catch {
                    // Allocation failed - return empty output
                    break :blk &[_]u8{};
                };
                @memcpy(output_copy, frame.output);
                break :blk output_copy;
            } else &[_]u8{};

            // Return result
            const result = CallResult{
                .success = !frame.reverted,
                .gas_left = @as(u64, @intCast(@max(frame.gas_remaining, 0))),
                .output = output,
            };
            // std.debug.print("DEBUG inner_call result: address={any} success={} reverted={} frames={}\n", .{address.bytes, result.success, frame.reverted, self.frames.items.len});

            if (frame.reverted) self.revertTo(saved);

            // No cleanup needed - arena handles it
            return result;
        }

        /// Handle CREATE operation (contract creation)
        pub fn inner_create(
            self: *Self,
            value: u256,
            init_code: []const u8,
            gas: u64,
            salt: ?u256,
        ) errors.CallError!struct {
            address: primitives.Address,
            success: bool,
            gas_left: u64,
            output: []const u8,
            // Only createTransaction surfaces this tag. A failed child
            // CREATE or CREATE2 still returns zero to its parent.
            halt: CallResult.Halt = .none,
        } {
            // Track if this is a top-level create (contract-creation transaction)
            // We detect this when there is no active frame yet.
            // Used to avoid double-incrementing the sender's nonce (runner already increments it)
            const is_top_level_create = self.frames.items.len == 0;
            // The outer frame has depth 0, so 1,025 frames may be live.
            // Exceeding the depth limit returns the forwarded gas.
            if (self.frames.items.len > config.max_call_depth) {
                return .{
                    .address = primitives.ZERO_ADDRESS,
                    .success = false,
                    .gas_left = gas,
                    .output = &[_]u8{},
                };
            }

            // Get caller from current frame
            const caller = if (self.getCurrentFrame()) |frame| frame.address else self.origin;

            // Check sender's nonce for overflow (max nonce is 2^64 - 1)
            const sender_nonce = if (self.host) |h|
                h.getNonce(caller)
            else
                self.nonces.get(caller) orelse 0;

            // A top-level sender has already spent its nonce. The final
            // legal increment (max - 1 to max) must still run its constructor.
            if (!is_top_level_create and sender_nonce == std.math.maxInt(u64)) {
                // Nonce overflow - CREATE fails, return gas
                return .{
                    .address = primitives.ZERO_ADDRESS,
                    .success = false,
                    .gas_left = gas,
                    .output = &[_]u8{},
                };
            }

            // Handle balance transfer if value > 0
            if (value > 0) {
                const caller_balance = if (self.host) |h| h.getBalance(caller) else self.balances.get(caller) orelse 0;
                if (caller_balance < value) {
                    // Insufficient balance - CREATE fails
                    return .{
                        .address = primitives.ZERO_ADDRESS,
                        .success = false,
                        .gas_left = gas,
                        .output = &[_]u8{},
                    };
                }
                // Note: balance transfer happens after we know the new address
            }

            // Use one RLP encoder for both entry points. A nonce of 0x80
            // needs the prefix 0x81 and the complete significant byte.
            // Only the top-level runner increments the nonce before entry.
            const new_address = if (salt) |s|
                try self.computeCreate2Address(caller, s, init_code)
            else
                self.computeCreateAddress(caller, if (is_top_level_create) sender_nonce -| 1 else sender_nonce) catch return error.MemoryError;

            // EIP-3860: Check init code size limit (Shanghai and later)
            // Per Python reference (system.py:81-82): This check happens IMMEDIATELY after reading call_data
            // and BEFORE any nonce increments or child call gas calculation
            // When this check fails, it raises OutOfGasError in the PARENT frame (the frame executing CREATE)
            // This halts the entire parent frame, not just the CREATE operation
            if (self.hardfork.isAtLeast(.SHANGHAI)) {
                // Check must use >= to match reference implementation exactly
                // MAX_INITCODE_SIZE is the maximum ALLOWED, so > is correct
                if (init_code.len > primitives.GasConstants.MaxInitcodeSize) {
                    // Per Python reference: OutOfGasError is raised, halting the parent frame
                    // The initcode gas was already charged in frame.zig
                    return error.OutOfGas;
                }
            }

            // EIP-3860 initcode cost is charged in two different places depending on context:
            // 1. For top-level creates (contract creation transactions): charged in transaction intrinsic gas
            // 2. For CREATE/CREATE2 opcodes: charged in frame.zig before calling inner_create
            // Therefore, DO NOT charge it again here for top-level creates
            const child_gas: u64 = gas;

            // EIP-2929 (Berlin): Mark created address as warm
            // Per Python reference: accessed_addresses.add(contract_address) happens
            // BEFORE collision check and nonce increment
            if (self.hardfork.isAtLeast(.BERLIN)) {
                try self.access_list_manager.preWarmAddresses(&[_]primitives.Address{new_address});
            }

            // Resolve a lazy database target before testing for a collision or
            // adding the endowment to an existing balance.
            try self.loadAccount(new_address);

            // Check for address collision (code, nonce, or storage already exists)
            // Per EIP-684: If account has code or nonce, CREATE fails
            const has_collision = blk: {
                if (self.host) |h| {
                    const has_code = h.getCode(new_address).len > 0;
                    const has_nonce = h.getNonce(new_address) > 0;
                    break :blk has_code or has_nonce;
                } else {
                    const has_code = if (self.code.get(new_address)) |code| code.len > 0 else false;
                    const has_nonce = (self.nonces.get(new_address) orelse 0) > 0;
                    break :blk has_code or has_nonce;
                }
            };

            if (has_collision) {
                // Collision detected - increment caller's nonce and return failure
                // Per Python reference (system.py:107-110): nonce is incremented even on collision
                // But only for CREATE/CREATE2 opcodes, not for top-level creates (already incremented by runner)
                if (!is_top_level_create) {
                    const caller_nonce = if (self.host) |h|
                        h.getNonce(caller)
                    else
                        self.nonces.get(caller) orelse 0;

                    try self.setNonceWithSnapshot(caller, caller_nonce + 1);
                }

                // Per Python reference (system.py:105-112): On collision, the gas is NOT refunded.
                // Line 86 deducts create_message_gas, and line 111-112 returns without refunding.
                // Therefore, we return gas_left = 0 to indicate all gas was consumed.
                return .{
                    .address = primitives.ZERO_ADDRESS,
                    .success = false,
                    .halt = .create_collision,
                    .gas_left = 0,
                    .output = &[_]u8{},
                };
            }

            // Increment caller's nonce for CREATE/CREATE2 opcodes (but not top-level creates)
            // Per Python reference:
            // - fork.py:546 increments sender nonce for transactions (done by runner before calling this)
            // - system.py:113 increments caller nonce for CREATE/CREATE2 opcodes
            // For top-level creates: nonce already incremented in transaction processing (runner.zig:988-990)
            // For opcode creates: nonce must be incremented here
            if (!is_top_level_create) {
                const caller_nonce = if (self.host) |h|
                    h.getNonce(caller)
                else
                    self.nonces.get(caller) orelse 0;

                try self.setNonceWithSnapshot(caller, caller_nonce + 1);
            }

            // The caller's nonce and the warm address outlive a failed creation.
            const saved = self.checkpoint();
            errdefer self.revertTo(saved);

            // The new contract starts with empty storage.
            if (self.host == null and self.storage.storage_injector == null) {
                try self.storage.startFresh(new_address.bytes);
            }

            // EIP-161 increments the new contract nonce before its constructor runs.
            if (self.hardfork.isAtLeast(.SPURIOUS_DRAGON)) {
                try self.setNonceWithSnapshot(new_address, 1);
            } else if (self.host == null and !self.balances.contains(new_address)) {
                // Legacy CALLs must see a newly created account even when
                // its nonce, endowment and runtime are all zero.
                try self.setBalanceWithSnapshot(new_address, 0);
            }

            // EIP-6780 (Cancun): Mark account as created BEFORE execution
            // Per Python reference (interpreter.py:174): mark_account_created happens BEFORE process_message
            // "The marker is not removed even if the account creation reverts"
            // This is required for SELFDESTRUCT to correctly identify same-tx creations
            try self.created_accounts.put(new_address, {});

            // Transfer balance if value > 0 using snapshot mechanism for proper revert handling
            if (value > 0) {
                const caller_balance = if (self.host) |h| h.getBalance(caller) else self.balances.get(caller) orelse 0;
                try self.setBalanceWithSnapshot(caller, caller_balance - value);
                const new_addr_balance = if (self.host) |h| h.getBalance(new_address) else self.balances.get(new_address) orelse 0;
                try self.setBalanceWithSnapshot(new_address, new_addr_balance + value);
            }

            // Execute initialization code
            // A static context cannot create contracts, so this frame is never static.
            try self.pushFrame(init_code, false, @intCast(child_gas), caller, new_address, value, &.{}, false);
            defer _ = self.frames.pop();

            // Execute frame
            self.frames.items[self.frames.items.len - 1].execute() catch |err| {
                const halt = frameHalt(&self.frames.items[self.frames.items.len - 1], err);
                self.revertTo(saved);
                return .{
                    .address = primitives.ZERO_ADDRESS,
                    .success = false,
                    .halt = halt,
                    .gas_left = 0,
                    .output = &[_]u8{},
                };
            };

            // Get frame results
            const frame = &self.frames.items[self.frames.items.len - 1];
            const gas_left = @as(u64, @intCast(@max(frame.gas_remaining, 0)));

            if (frame.reverted) {
                self.revertTo(saved);
                return .{
                    .address = primitives.ZERO_ADDRESS,
                    .success = false,
                    .gas_left = gas_left,
                    // The next frame at this depth reuses the output's memory.
                    .output = try self.arena.allocator().dupe(u8, frame.output),
                };
            }

            // EIP-170 caps runtime size from Spurious Dragon. EIP-3541
            // reserves the 0xef prefix for new deployments from London.
            const oversized = self.hardfork.isAtLeast(.SPURIOUS_DRAGON) and frame.output.len > 24576;
            const reserved = self.hardfork.isAtLeast(.LONDON) and frame.output.len > 0 and frame.output[0] == 0xef;
            const deposit_cost = @as(u64, @intCast(frame.output.len)) * GasConstants.CreateDataGas;
            const insufficient = gas_left < deposit_cost;
            if (oversized or reserved or (insufficient and self.hardfork.isAtLeast(.HOMESTEAD))) {
                self.revertTo(saved);
                return .{
                    .address = primitives.ZERO_ADDRESS,
                    .success = false,
                    .halt = if (reserved) .reserved_prefix else if (oversized) .runtime_too_large else .basic_out_of_gas,
                    .gas_left = 0,
                    .output = &[_]u8{},
                };
            }

            // Before EIP-2 an unpaid deposit still creates the account and
            // keeps the constructor effects, with no code or deposit charge.
            const runtime = if (insufficient) &[_]u8{} else frame.output;
            try self.setCodeWithSnapshot(new_address, try self.arena.allocator().dupe(u8, runtime));

            // Per EIP-1014, a successful creation returns no data.
            return .{
                .address = new_address,
                .success = true,
                .gas_left = if (insufficient) gas_left else gas_left - deposit_cost,
                .output = &[_]u8{},
            };
        }

        /// Add gas refund (called by frame)
        pub fn add_refund(self: *Self, amount: u64) void {
            self.gas_refund += amount;
        }

        pub fn sub_refund(self: *Self, amount: u64) void {
            self.gas_refund -= amount;
        }

        /// Get balance of an address (called by frame)
        pub fn get_balance(self: *Self, address: primitives.Address) u256 {
            if (self.host) |h| return h.getBalance(address);
            return self.balances.get(address) orelse 0;
        }

        /// Loaded code is immutable for the transaction, so its location and
        /// length identify it.
        const CodeKey = struct { ptr: usize, len: usize };

        /// Hash stored code once per transaction. EXTCODEHASH costs 100 gas on
        /// a warm account whatever the code size. A host may reuse its buffers,
        /// so its code is hashed on every read.
        pub fn codeHash(self: *Self, code: []const u8) !u256 {
            if (self.host != null) return hashWord(code);
            const entry = try self.code_hashes.getOrPut(.{ .ptr = @intFromPtr(code.ptr), .len = code.len });
            if (!entry.found_existing) entry.value_ptr.* = hashWord(code);
            return entry.value_ptr.*;
        }

        fn hashWord(bytes: []const u8) u256 {
            var hash: [32]u8 = undefined;
            std.crypto.hash.sha3.Keccak256.hash(bytes, &hash, .{});
            return std.mem.readInt(u256, &hash, .big);
        }

        /// Code stored at an address. A designation is returned as is.
        fn rawCode(self: *Self, address: primitives.Address) []const u8 {
            if (self.host) |h| return h.getCode(address);
            return self.code.get(address) orelse &.{};
        }

        /// The target of an EIP-7702 designation stored at `address` (Prague+).
        pub fn delegate(self: *Self, address: primitives.Address) ?primitives.Address {
            if (self.hardfork.isBefore(.PRAGUE)) return null;
            const code = self.rawCode(address);
            if (code.len != 23 or !std.mem.startsWith(u8, code, &.{ 0xef, 0x01, 0x00 })) return null;
            return .{ .bytes = code[3..23].* };
        }

        /// Code to execute at an address. This follows one designation, so a
        /// chain of two runs the second designation's own bytes.
        /// The caller must load both accounts first.
        pub fn get_code(self: *Self, address: primitives.Address) []const u8 {
            return self.rawCode(self.delegate(address) orelse address);
        }

        /// Get current frame (top of the frame stack)
        pub fn getCurrentFrame(self: *Self) ?*FrameType {
            if (self.frames.items.len > 0) return &self.frames.items[self.frames.items.len - 1];
            return null;
        }

        /// Get current frame's PC (for tracer)
        pub fn getPC(self: *const Self) u32 {
            if (self.frames.items.len > 0) {
                return self.frames.items[self.frames.items.len - 1].pc;
            }
            return 0;
        }

        /// Get current frame's bytecode (for tracer)
        pub fn getBytecode(self: *const Self) []const u8 {
            if (self.frames.items.len > 0) {
                return self.frames.items[self.frames.items.len - 1].bytecode;
            }
            return &[_]u8{};
        }

        /// Execute a single step (for tracer)
        pub fn step(self: *Self) !void {
            if (self.getCurrentFrame()) |frame| {
                try frame.step();
            }
        }
    };
}
