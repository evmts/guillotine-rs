//! EVM reads of call input and code use a zero-extended source.
//! Return data is checked separately and must never use these helpers.
const std = @import("std");

/// Clamp before narrowing the stack word. Subsequent indices are relative
/// to this suffix, so a large offset cannot wrap back into the source.
pub fn suffix(bytes: []const u8, offset: u256) []const u8 {
    const start: usize = @intCast(@min(offset, bytes.len));
    return bytes[start..];
}

pub fn byte(bytes: []const u8, index: usize) u8 {
    return if (index < bytes.len) bytes[index] else 0;
}

pub fn word(bytes: []const u8, offset: u256) u256 {
    const src = suffix(bytes, offset);
    var buf: [32]u8 = @splat(0);
    const n = @min(src.len, buf.len);
    @memcpy(buf[0..n], src[0..n]);
    return std.mem.readInt(u256, &buf, .big);
}

test "empty input is zero" {
    try std.testing.expectEqual(@as(u256, 0), word("", 0));
}
test "word preserves byte order" {
    var bytes: [32]u8 = @splat(0);
    bytes[0] = 0x12;
    bytes[1] = 0x34;
    bytes[31] = 0x56;
    try std.testing.expectEqual((@as(u256, 0x1234) << 240) | 0x56, word(&bytes, 0));
}
test "word omits trailing bytes beyond the first 32" {
    const bytes: [33]u8 = @splat(0xff);
    try std.testing.expectEqual(std.math.maxInt(u256), word(&bytes, 0));
}
test "one trailing byte occupies the highest position" {
    try std.testing.expectEqual(@as(u256, 'c') << 248, word("abc", 2));
}
test "partial word preserves embedded zero" {
    try std.testing.expectEqual(@as(u256, 0xab00cd) << 232, word("\xab\x00\xcd", 0));
}
test "exact end has no readable bytes" {
    try std.testing.expectEqual(@as(usize, 0), suffix("abc", 3).len);
}
test "indexing a suffix pads beyond remaining bytes" {
    const tail = suffix("hello", 3);
    try std.testing.expectEqualSlices(u8, "lo", tail);
    try std.testing.expectEqual(@as(u8, 'o'), byte(tail, 1));
    try std.testing.expectEqual(@as(u8, 0), byte(tail, 2));
}
test "word spanning the last 32-bit index is zero" {
    try std.testing.expectEqual(@as(u256, 0), word("foo", std.math.maxInt(u32) - 1));
}
test "high bits of an offset cannot alias an existing index" {
    try std.testing.expectEqual(@as(usize, 0), suffix("abc", (@as(u256, 1) << 200) | 1).len);
}
test "full-width offset cannot wrap into a source" {
    const tail = suffix("abc", std.math.maxInt(u256));
    for (0..32) |i| try std.testing.expectEqual(@as(u8, 0), byte(tail, i));
}
