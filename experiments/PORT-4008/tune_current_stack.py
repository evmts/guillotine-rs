#!/usr/bin/env python3
"""Turn a disposable copy of the repository into comparison design 2: the existing
Zig engine and adapter with its avoidable per-call costs removed.

usage: tune_current_stack.py <repository copy> [--fast]

--fast also builds the engine with ReleaseFast, which drops Zig's runtime safety
checks (overflow, bounds). Without it the engine stays ReleaseSafe as published.

Never run this on a checkout you want to keep. It changes no EVM rules: only the
allocator, arena reuse in evm_reset, and the byte-per-entry memory map. Every replacement must match exactly once.
"""
import pathlib
import sys

root = pathlib.Path(sys.argv[1])
engine = root / "vendor/guillotine-mini"
EDITS = {
    engine / "root_c.zig": [
        ("var gpa = std.heap.DebugAllocator(.{}){};\nvar allocator = gpa.allocator();",
         "var allocator = std.heap.c_allocator;"),
        ("    ctx.evm.deinit();\n    Evm.init(ctx.evm, allocator, null, hardfork, null, null);\n}",
         "    _ = ctx.evm.arena.reset(.retain_capacity);\n"
         "    const arena = ctx.evm.arena;\n"
         "    Evm.init(ctx.evm, allocator, null, hardfork, null, null);\n"
         "    ctx.evm.arena = arena;\n}"),
    ],
    engine / "frame.zig": [
        ("        memory: std.AutoHashMap(u32, u8),", "        memory: std.ArrayList(u8),"),
        ("            var memory_map = std.AutoHashMap(u32, u8).init(allocator);\n"
         "            errdefer memory_map.deinit();",
         "            const memory_map: std.ArrayList(u8) = .empty;"),
        ("            self.memory.deinit();", "            self.memory.deinit(self.allocator);"),
        ("            return self.memory.get(offset) orelse 0;",
         "            return if (offset < self.memory.items.len) self.memory.items[offset] else 0;"),
        ("            try self.memory.put(offset, value);",
         "            if (offset >= self.memory.items.len) {\n"
         "                const size = (@as(usize, offset) / 32 + 1) * 32;\n"
         "                try self.memory.appendNTimes(self.allocator, 0, size - self.memory.items.len);\n"
         "            }\n"
         "            self.memory.items[offset] = value;"),
    ],
}
if "--fast" in sys.argv[2:]:
    EDITS[root / "build.rs"] = [("-Doptimize=ReleaseSafe", "-Doptimize=ReleaseFast")]
for path, edits in EDITS.items():
    text = path.read_text()
    for old, new in edits:
        if text.count(old) != 1:
            sys.exit(f"{path}: expected exactly one match for {old!r}")
        text = text.replace(old, new)
    path.write_text(text)
print("tuned", root)
