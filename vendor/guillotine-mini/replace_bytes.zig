const std = @import("std");

pub fn replace(alloc: std.mem.Allocator, dst: *[]const u8, src: []const u8) bool {
    const next = alloc.dupe(u8, src) catch return false;
    alloc.free(dst.*);
    dst.* = next;
    return true;
}

test "bytecode survives allocation failure and can be replaced again" {
    const backing = std.testing.allocator;
    var bytes: []const u8 = try backing.dupe(u8, "old");
    defer backing.free(bytes);
    var failing = std.testing.FailingAllocator.init(backing, .{ .fail_index = 0 });
    const data = @as([4096]u8, @splat(0xff));
    for (1..data.len + 1) |n| {
        try std.testing.expect(!replace(failing.allocator(), &bytes, data[0..n]));
        try std.testing.expectEqualStrings("old", bytes);
    }
    try std.testing.expect(replace(backing, &bytes, "new"));
    try std.testing.expectEqualStrings("new", bytes);
}
