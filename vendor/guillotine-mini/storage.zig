/// Storage management for the EVM
/// Handles persistent storage, transient storage (EIP-1153), and original storage tracking
const std = @import("std");
const primitives = @import("primitives");
const host = @import("host.zig");
const errors = @import("errors.zig");
const log = @import("logger.zig");
const storage_injector = @import("storage_injector.zig");
const async_executor = @import("async_executor.zig");

// Re-export from primitives for convenience
pub const StorageKey = primitives.State.StorageKey;
pub const StorageSlotKey = StorageKey; // Backwards compatibility alias

// Re-export AsyncDataRequest from async_executor
pub const AsyncDataRequest = async_executor.AsyncDataRequest;

/// Synchronous loader for persistent storage that is absent from `Storage.storage`.
/// The callback writes a 32-byte big-endian value and returns false on failure.
pub const StorageLoader = struct {
    context: ?*anyopaque,
    load: *const fn (context: ?*anyopaque, address: *const [20]u8, slot: *const [32]u8, value_out: *[32]u8) callconv(.c) bool,
};

/// The value of one slot before a change. Null means the map had no entry.
const SlotChange = struct { key: StorageSlotKey, previous: ?u256 };

/// One reversible write to a storage map.
const Change = union(enum) {
    storage: SlotChange,
    original: SlotChange,
    transient: SlotChange,
    fresh: [20]u8,
};

/// Storage manager - handles all storage operations for the EVM
pub const Storage = struct {
    /// Persistent storage (current transaction state)
    storage: std.AutoHashMap(StorageSlotKey, u256),
    /// Contracts whose storage starts empty, independent of the database.
    fresh: std.AutoHashMap([20]u8, void),
    /// Original storage values (snapshot at transaction start)
    original_storage: std.AutoHashMap(StorageSlotKey, u256),
    /// Transient storage (EIP-1153, cleared at transaction boundaries)
    transient: std.AutoHashMap(StorageSlotKey, u256),
    /// Every change to the maps above, oldest first. A failed frame undoes its
    /// own suffix, so starting a frame costs the same however much is stored.
    journal: std.ArrayList(Change),
    /// Host interface (optional, for external state backends)
    host: ?host.HostInterface,
    /// Storage injector for async data fetching
    storage_injector: ?*storage_injector.StorageInjector,
    /// Async data request state
    async_data_request: AsyncDataRequest,
    /// Loader for slots absent from `storage`. With a loader, `storage` keeps
    /// written zeros so that absence always means "not yet loaded".
    loader: ?StorageLoader,
    /// Arena allocator for transaction-scoped memory
    allocator: std.mem.Allocator,

    /// Initialize storage manager
    pub fn init(allocator: std.mem.Allocator, h: ?host.HostInterface, injector: ?*storage_injector.StorageInjector) Storage {
        return Storage{
            .storage = std.AutoHashMap(StorageSlotKey, u256).init(allocator),
            .original_storage = std.AutoHashMap(StorageSlotKey, u256).init(allocator),
            .fresh = std.AutoHashMap([20]u8, void).init(allocator),
            .transient = std.AutoHashMap(StorageSlotKey, u256).init(allocator),
            .journal = .empty,
            .host = h,
            .storage_injector = injector,
            .async_data_request = .none,
            .loader = null,
            .allocator = allocator,
        };
    }

    /// Forget the previous transaction's originals, transient slots and journal.
    pub fn beginTransaction(self: *Storage) void {
        self.original_storage.clearRetainingCapacity();
        self.clearTransient();
        self.journal.clearRetainingCapacity();
    }

    /// Journal the current entry of `map`, then replace it. Null removes it.
    fn change(
        self: *Storage,
        comptime name: std.meta.Tag(Change),
        key: StorageSlotKey,
        value: ?u256,
    ) !void {
        const map = &@field(self, switch (name) {
            .storage => "storage",
            .original => "original_storage",
            .transient => "transient",
            .fresh => @compileError("fresh is not a slot map"),
        });
        const previous = map.get(key);
        if (previous == null and value == null) return;
        try self.journal.append(self.allocator, @unionInit(Change, @tagName(name), .{ .key = key, .previous = previous }));
        if (value) |word| try map.put(key, word) else _ = map.remove(key);
    }

    /// Undo changes, newest first, until `count` remain. Each restored entry
    /// reuses the capacity that it had before its removal, so this never allocates.
    pub fn revertTo(self: *Storage, count: usize) void {
        while (self.journal.items.len > count) {
            switch (self.journal.pop().?) {
                .storage => |slot| if (self.host) |h| {
                    h.setStorage(.{ .bytes = slot.key.address }, slot.key.slot, slot.previous orelse 0);
                } else restoreSlot(&self.storage, slot),
                .original => |slot| restoreSlot(&self.original_storage, slot),
                .transient => |slot| restoreSlot(&self.transient, slot),
                .fresh => |address| _ = self.fresh.remove(address),
            }
        }
    }

    fn restoreSlot(map: *std.AutoHashMap(StorageSlotKey, u256), slot: SlotChange) void {
        if (slot.previous) |value| map.putAssumeCapacity(slot.key, value) else _ = map.remove(slot.key);
    }

    /// Give a new contract empty storage, whatever the database holds.
    pub fn startFresh(self: *Storage, address: [20]u8) !void {
        if (self.loader != null and !self.fresh.contains(address)) {
            try self.journal.append(self.allocator, .{ .fresh = address });
            try self.fresh.put(address, {});
        }
        try self.removeSlots(.storage, &self.storage, address);
        try self.removeSlots(.original, &self.original_storage, address);
    }

    fn removeSlots(
        self: *Storage,
        comptime name: std.meta.Tag(Change),
        map: *std.AutoHashMap(StorageSlotKey, u256),
        address: [20]u8,
    ) !void {
        const start = self.journal.items.len;
        var slots = map.iterator();
        while (slots.next()) |slot| {
            if (!std.mem.eql(u8, &slot.key_ptr.address, &address)) continue;
            const entry: SlotChange = .{ .key = slot.key_ptr.*, .previous = slot.value_ptr.* };
            try self.journal.append(self.allocator, @unionInit(Change, @tagName(name), entry));
        }
        // Removing during iteration would invalidate the iterator.
        for (self.journal.items[start..]) |entry| _ = map.remove(@field(entry, @tagName(name)).key);
    }

    /// Read the current value from `storage`, loading and caching a missing slot.
    fn loadCurrent(self: *Storage, key: StorageSlotKey) !u256 {
        if (self.storage.get(key)) |value| return value;
        if (self.fresh.contains(key.address)) return 0;
        const loader = self.loader orelse return 0;
        var slot_bytes: [32]u8 = undefined;
        std.mem.writeInt(u256, &slot_bytes, key.slot, .big);
        var value_bytes: [32]u8 = undefined;
        if (!loader.load(loader.context, &key.address, &slot_bytes, &value_bytes)) {
            return errors.CallError.StorageError;
        }
        const value = std.mem.readInt(u256, &value_bytes, .big);
        try self.change(.storage, key, value);
        return value;
    }

    /// Clear injector cache (call at transaction start)
    pub fn clearInjectorCache(self: *Storage) void {
        if (self.storage_injector) |injector| {
            log.debug("Storage: Clearing injector cache", .{});
            injector.clearCache();
        }
    }

    /// Get storage value
    pub fn get(self: *Storage, address: primitives.Address, slot: u256) !u256 {
        const key = StorageSlotKey{ .address = address.bytes, .slot = slot };

        // If using storage injector, check cache first
        if (self.storage_injector) |injector| {
            log.debug("get_storage: Using storage injector for slot {}", .{slot});
            // Check cache first
            if (injector.storage_cache.get(key)) |value| {
                log.debug("get_storage: Cache HIT for slot {}, value={}", .{ slot, value });
                return value; // Cache hit
            }

            // Cache miss - yield to fetch from async source
            log.debug("get_storage: Cache MISS for slot {}, yielding", .{slot});
            self.async_data_request = .{ .storage = .{
                .address = address,
                .slot = slot,
            } };
            return errors.CallError.NeedAsyncData;
        }

        // No injector - use host or internal HashMap
        if (self.host) |h| {
            return h.getStorage(address, slot);
        }
        return self.loadCurrent(key);
    }

    /// Set storage value
    pub fn set(self: *Storage, address: primitives.Address, slot: u256, value: u256) !void {
        const key = StorageSlotKey{ .address = address.bytes, .slot = slot };

        // Track original value on first write in transaction
        if (!self.original_storage.contains(key)) {
            const current = if (self.host) |h|
                h.getStorage(address, slot)
            else
                try self.loadCurrent(key);
            try self.change(.original, key, current);
        }

        // Mark dirty if using injector
        if (self.storage_injector) |injector| {
            try injector.markStorageDirty(address, slot);
        }

        if (self.host) |h| {
            const previous = h.getStorage(address, slot);
            try self.journal.append(self.allocator, .{ .storage = .{ .key = key, .previous = previous } });
            h.setStorage(address, slot, value);
            return;
        }

        // EVM spec: storage slots with value 0 should be deleted, not stored.
        // A loader treats an absent slot as unloaded, so keep the written zero.
        try self.change(.storage, key, if (value == 0 and self.loader == null) null else value);
    }

    /// Get original storage value (before transaction modifications)
    pub fn getOriginal(self: *Storage, address: primitives.Address, slot: u256) !u256 {
        const key = StorageSlotKey{ .address = address.bytes, .slot = slot };
        // If we have tracked the original, return it
        if (self.original_storage.get(key)) |original| {
            return original;
        }
        // Otherwise return current value (unchanged in this transaction)
        // Use host if available
        if (self.host) |h| {
            return h.getStorage(address, slot);
        }
        return self.loadCurrent(key);
    }

    /// Get transient storage value (EIP-1153)
    pub fn getTransient(self: *Storage, address: primitives.Address, slot: u256) u256 {
        const key = StorageSlotKey{ .address = address.bytes, .slot = slot };
        return self.transient.get(key) orelse 0;
    }

    /// Set transient storage value (EIP-1153)
    pub fn setTransient(self: *Storage, address: primitives.Address, slot: u256, value: u256) !void {
        const key = StorageSlotKey{ .address = address.bytes, .slot = slot };
        try self.change(.transient, key, if (value == 0) null else value);
    }

    /// Put storage value directly in cache (for async continuation)
    pub fn putInCache(self: *Storage, address: primitives.Address, slot: u256, value: u256) !void {
        const key = StorageSlotKey{ .address = address.bytes, .slot = slot };

        // Store value in both cache and storage
        if (self.storage_injector) |injector| {
            _ = try injector.storage_cache.put(key, value);
        }

        // Also put in self.storage so get() can find it
        try self.change(.storage, key, value);
    }

    /// Clear transient storage (called at transaction boundaries)
    pub fn clearTransient(self: *Storage) void {
        self.transient.clearRetainingCapacity();
    }

    /// Clear async data request
    pub fn clearAsyncRequest(self: *Storage) void {
        self.async_data_request = .none;
    }
};
