/// EIP-2929 Warm/Cold Access Tracking
///
/// This module manages the warm/cold access state for addresses and storage slots
/// according to EIP-2929. It's EVM-specific logic, not a primitive type.
const std = @import("std");
const primitives = @import("primitives");
const Address = primitives.Address.Address;
const StorageKey = primitives.State.StorageKey;
const AccessList = primitives.AccessList.AccessList;
const Hash = primitives.Hash.Hash;
const gas_constants = primitives.GasConstants;
const Allocator = std.mem.Allocator;

/// Context for hashing Address in hash maps
const AddressContext = struct {
    pub fn hash(_: @This(), addr: Address) u32 {
        return @truncate(std.hash.Wyhash.hash(0, &addr.bytes));
    }
    pub fn eql(_: @This(), a: Address, b: Address, _: usize) bool {
        return a.eql(b);
    }
};

/// Context for hashing StorageKey in hash maps
const StorageKeyContext = struct {
    pub fn hash(_: @This(), key: StorageKey) u32 {
        var hasher = std.hash.Wyhash.init(0);
        key.hash(&hasher);
        return @truncate(hasher.final());
    }
    pub fn eql(_: @This(), a: StorageKey, b: StorageKey, _: usize) bool {
        return StorageKey.eql(a, b);
    }
};

// Insertion order lets a failed frame drop exactly the entries it added.
const Addresses = std.array_hash_map.Custom(Address, void, AddressContext, false);
const StorageSlots = std.array_hash_map.Custom(StorageKey, void, StorageKeyContext, false);

/// Manages warm/cold access state for EIP-2929
pub const AccessListManager = struct {
    allocator: Allocator,
    warm_addresses: Addresses,
    warm_storage_slots: StorageSlots,

    /// Initialize empty access list manager
    pub fn init(allocator: Allocator) AccessListManager {
        return .{
            .allocator = allocator,
            .warm_addresses = .empty,
            .warm_storage_slots = .empty,
        };
    }

    /// Clean up resources
    pub fn deinit(self: *AccessListManager) void {
        self.warm_addresses.deinit(self.allocator);
        self.warm_storage_slots.deinit(self.allocator);
    }

    /// Access an address and return gas cost (warm=100, cold=2600)
    /// EIP-2929: First access is cold, subsequent accesses are warm
    pub fn accessAddress(self: *AccessListManager, addr: Address) !u64 {
        const entry = try self.warm_addresses.getOrPut(self.allocator, addr);
        return if (entry.found_existing)
            gas_constants.WarmStorageReadCost
        else
            gas_constants.ColdAccountAccessCost;
    }

    /// Access a storage slot and return gas cost (warm=100, cold=2100)
    /// EIP-2929: First access is cold, subsequent accesses are warm
    pub fn accessStorageSlot(self: *AccessListManager, addr: Address, slot: u256) !u64 {
        const key = StorageKey{ .address = addr.bytes, .slot = slot };
        const entry = try self.warm_storage_slots.getOrPut(self.allocator, key);
        return if (entry.found_existing)
            gas_constants.WarmStorageReadCost
        else
            gas_constants.ColdSloadCost;
    }

    /// Pre-warm multiple addresses (marks them as already accessed)
    pub fn preWarmAddresses(self: *AccessListManager, addresses: []const Address) !void {
        for (addresses) |addr| {
            _ = try self.warm_addresses.getOrPut(self.allocator, addr);
        }
    }

    /// Pre-warm multiple storage slots (marks them as already accessed)
    pub fn preWarmStorageSlots(self: *AccessListManager, slots: []const StorageKey) !void {
        for (slots) |slot| {
            _ = try self.warm_storage_slots.getOrPut(self.allocator, slot);
        }
    }

    /// Pre-warm from EIP-2930 access list
    pub fn preWarmFromAccessList(self: *AccessListManager, access_list: AccessList) !void {
        for (access_list) |entry| {
            // Pre-warm address
            _ = try self.warm_addresses.getOrPut(self.allocator, entry.address);

            // Pre-warm storage keys (convert Hash to u256)
            for (entry.storage_keys) |key_hash| {
                const slot = std.mem.readInt(u256, &key_hash, .big);
                const key = StorageKey{ .address = entry.address.bytes, .slot = slot };
                _ = try self.warm_storage_slots.getOrPut(self.allocator, key);
            }
        }
    }

    /// Check if address is warm
    pub fn isAddressWarm(self: *const AccessListManager, addr: Address) bool {
        return self.warm_addresses.contains(addr);
    }

    /// Check if storage slot is warm
    pub fn isStorageSlotWarm(self: *const AccessListManager, addr: Address, slot: u256) bool {
        const key = StorageKey{ .address = addr.bytes, .slot = slot };
        return self.warm_storage_slots.contains(key);
    }

    /// Clear all warm sets (used at transaction boundaries)
    pub fn clear(self: *AccessListManager) void {
        self.warm_addresses.clearRetainingCapacity();
        self.warm_storage_slots.clearRetainingCapacity();
    }

    /// Mark the current set sizes for nested call revert handling.
    pub fn snapshot(self: *const AccessListManager) AccessListSnapshot {
        return .{
            .addresses = self.warm_addresses.count(),
            .slots = self.warm_storage_slots.count(),
        };
    }

    /// Drop every entry added since the snapshot. This never allocates.
    pub fn restore(self: *AccessListManager, snap: AccessListSnapshot) void {
        // The sets can already be empty when a finished transaction rolls back.
        self.warm_addresses.shrinkRetainingCapacity(@min(snap.addresses, self.warm_addresses.count()));
        self.warm_storage_slots.shrinkRetainingCapacity(@min(snap.slots, self.warm_storage_slots.count()));
    }
};

/// Sizes of the warm sets when a frame starts. Entries are only appended.
pub const AccessListSnapshot = struct {
    addresses: usize,
    slots: usize,
};
