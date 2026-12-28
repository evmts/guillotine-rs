"""Engineering: follow one storage read from Zig back into REVM's database."""
from kit import BG, DB, DIM, LINE, MX, PANEL, RUST, TEXT, W, WARN, ZIG, Scene, Video, font, rgb

SHA = "da37498"
LANES = ((190, "REVM database", "InMemoryDB", DB), (560, "Rust adapter", "guillotine_mini/evm.rs", RUST), (1040, "Zig engine", "root_c.zig, evm.zig", ZIG))
ABI_X = 800


def lanes(cv, a):
    for x, n, f, c in LANES:
        cv.panel(x - 118, 116, x + 168 if x == 1040 else x + 118, 176, edge=c, a=a)
        cx = x + 25 if x == 1040 else x
        cv.text(cx, 122, n, 22, c, "bold", a, PANEL, "ma")
        cv.text(cx, 150, f, 16, DIM, "mono", a, PANEL, "ma")
        cv.line((cx, 176, cx, 584), LINE, 2, a)
    for y in range(186, 584, 16):
        cv.line((ABI_X, y, ABI_X, y + 8), DIM, 2, a)
    cv.text(ABI_X, 150, "C ABI", 18, DIM, "bold", a, anchor="ma")


DBX, RX, ZX = 190, 560, 1065


def msg(cv, y, x0, x1, label, color, k):
    s = 1 if x1 > x0 else -1
    cv.arrow(x0 + 8 * s, y, x1 - 12 * s, y, color, k)
    mid = (max(x0, x1) + min(x0, x1)) / 2
    if k > 0.02:
        w = cv.d.textlength(label, font=font("mono", 18))
        cv.rect(mid - w / 2 - 6, y - 27, mid + w / 2 + 6, y - 5, BG)
    cv.text(mid, y - 27, label, 18, TEXT, "mono", k, anchor="ma")


def question(cv, k):
    a = k(0, 0.3)
    cv.panel(MX, 170, 500, 380, edge=ZIG, a=a)
    cv.text(100, 190, "Zig engine", 24, ZIG, "bold", a, PANEL)
    cv.code(100, 240, ["PUSH0", "SLOAD", "PUSH1 1"], a, 28, 42, hot=(1,))
    b = k(1)
    cv.arrow(520, 296, 760, 296, WARN, b)
    cv.text(640, 250, "slot 0?", 26, WARN, "bold", b, anchor="ma")
    cv.panel(780, 170, W - MX, 380, edge=DB, a=b)
    cv.text(808, 190, "REVM database (Rust)", 24, DB, "bold", b, PANEL)
    cv.text(808, 246, "slot 0", 26, DIM, "mono", b, PANEL)
    cv.text(970, 234, "41", 46, DB, "head", b, PANEL)
    cv.text(MX, 440, "The read starts in Zig. The value lives in Rust.", 34, TEXT, "bold", k(1, 0.8))


def sequence(cv, k):
    lanes(cv, k(0, 0, 0.4))
    msg(cv, 222, RX, ZX, "evm_reset", RUST, k(0, 0.6))
    msg(cv, 268, RX, DBX, "basic(caller), basic(target)", RUST, k(1))
    msg(cv, 314, RX, ZX, "evm_set_bytecode, ..._context", RUST, k(1, 0.8))
    msg(cv, 360, RX, ZX, "evm_execute", RUST, k(2))
    msg(cv, 414, ZX, RX, "StorageLoader::load(slot 0)", ZIG, k(3))
    msg(cv, 414, RX, DBX, "storage(target, 0)", RUST, k(3, 0.7))
    msg(cv, 460, DBX, RX, "41", DB, k(3, 1.4))
    msg(cv, 460, RX, ZX, "41", DB, k(3, 2.0))
    msg(cv, 514, ZX, RX, "output 42, gas 5,026", ZIG, k(4))
    msg(cv, 562, ZX, RX, "evm_get_storage_change", ZIG, k(4, 0.9))
    a = k(4, 1.6)
    cv.text(316, 534, "EvmState: 41 to 42", 20, WARN, "bold", a, anchor="la", maxw=230)


LOAD_ZIG = ["fn loadCurrent(self: *Storage, key: StorageSlotKey) !u256 {",
            "    if (self.storage.get(key)) |value| return value;",
            "    const loader = self.loader orelse return 0;",
            "    var slot_bytes: [32]u8 = undefined;",
            "    std.mem.writeInt(u256, &slot_bytes, key.slot, .big);",
            "    var value_bytes: [32]u8 = undefined;",
            "    if (!loader.load(loader.context, &key.address, &slot_bytes, &value_bytes)) {",
            "        return errors.CallError.StorageError;",
            "    }",
            "    const value = std.mem.readInt(u256, &value_bytes, .big);",
            "    try self.storage.put(key, value);",
            "    return value;", "}"]


def load_zig(cv, k):
    cv.panel(MX, 116, W - MX, 582, edge=ZIG, a=k(0))
    cv.text(100, 126, "vendor/guillotine-mini/storage.zig", 18, ZIG, "mono", k(0), PANEL)
    hot = (9, 10) if k(2) > 0.02 else (4, 6) if k(1) > 0.02 else (1,)
    cv.code(88, 160, LOAD_ZIG, k(0), 20, 32, hot=hot, first=60)


LOAD_RS = ["match loader.db.storage(address, slot) {", "    Ok(value) => {",
           "        *value_out = u256_to_be_bytes(&value);", "        true", "    }",
           "    Err(error) => {", "        loader.error = Some(error);", "        false", "    }", "}"]


def load_rs(cv, k):
    cv.panel(MX, 116, 830, 500, edge=RUST, a=k(0))
    cv.text(100, 126, "src/guillotine_mini/database_bridge.rs", 18, RUST, "mono", k(0), PANEL)
    hot = (5, 6, 7) if k(1) > 0.02 else (0, 1, 2, 3)
    cv.code(88, 162, LOAD_RS, k(0), 21, 33, hot=hot, first=266)
    for i, (a, n, s, c) in enumerate(((k(0, 0.8), "true", "Zig continues\nwith the value", ZIG),
                                      (k(1, 0.6), "false", "Zig stops; Rust\nreturns the saved\ndatabase error", WARN))):
        y = 116 + 200 * i
        cv.panel(860, y, W - MX, y + 184, edge=c, a=a)
        cv.text(884, y + 14, n, 28, c, "monob", a, PANEL)
        for j, r in enumerate(s.split("\n")):
            cv.text(884, y + 62 + 34 * j, r, 23, TEXT, "sans", a, PANEL)
    cv.text(MX, 530, "Both callbacks are cleared as soon as evm_execute returns (evm.rs:336-337).", 24, TEXT, "sans", k(2))


def recorded(cv, k):
    whys = ("load the target's code (evm.rs:156-161)", "seed the caller's balance and nonce (191)", "seed the target account (192)",
            "SLOAD asks through the callback", "compare old and new value (461)", "fill in the changed account (468)")
    cv.text(MX, 120, "database call", 20, DIM)
    cv.text(520, 120, "why it happened", 20, DIM)
    for i, (c, w) in enumerate(zip(TRACE, whys)):
        cue = 0 if i < 3 else 1 if i == 3 else 2
        y, a = 154 + 66 * i, k(cue, 0.3 * (i % 3) if cue != 1 else 0)
        cv.panel(MX, y, W - MX, y + 54, edge=WARN if i == 3 else None, a=a)
        cv.text(96, y + 12, f"{i + 1}", 22, DIM, "mono", a, PANEL)
        cv.text(136, y + 11, c, 24, WARN if i == 3 else TEXT, "monob", a, PANEL)
        cv.text(520, y + 12, w, 22, TEXT, "sans", a, PANEL)


def lazy(cv, k):
    cv.text(MX, 122, "storage calls reaching the database, 256 slots populated", 20, DIM)
    x0, full = 330, 700
    for i, (n, c) in enumerate(LAZY):
        y, a = 172 + 72 * i, k(0, 0.2 * i, 0.9)
        cv.text(x0 - 20, y + 22, f"contract reads {n}", 23, TEXT, "sans", a, anchor="rm")
        cv.rect(x0, y, x0 + max(4, full * c / 256) * a, y + 44, ZIG)
        cv.text(x0 + full * c / 256 + 18, y + 22, str(c), 26, TEXT, "bold", a, anchor="lm")
    b = k(1)
    y = 172 + 72 * 4
    cv.text(x0 - 20, y + 22, "copying every slot", 23, DIM, "sans", b, anchor="rm")
    if b > 0.02:
        cv.d.rectangle((x0, y, x0 + full * b, y + 44), outline=rgb(DIM), width=2)
    cv.text(x0 + full + 18, y + 22, "256", 26, DIM, "bold", b, anchor="lm")
    cv.text(MX, 540, "The outlined bar is a comparison, not something the adapter does.", 20, DIM, "sans", b)


def cost(cv, k):
    names = {"revm_baseline_add": ("REVM, small ADD call", DB), "arith_add_return": ("adapter, same call", RUST),
             "evm_reset_stop": ("adapter, empty contract", RUST), "cold_add": ("adapter, new handle", RUST)}
    top = max(v for _, v in BENCH)
    cv.text(MX, 122, "median time per call, microseconds", 20, DIM)
    x0, full = 370, 700
    for i, (n, v) in enumerate(BENCH):
        y, a = 162 + 68 * i, k((0, 0, 1, 2)[i], 0.4 * (i == 1), 0.9)
        lab, c = names[n]
        cv.text(x0 - 20, y + 23, lab, 23, TEXT, "sans", a, anchor="rm")
        cv.rect(x0, y, x0 + full * v / top * a, y + 46, c)
        cv.text(x0 + full * v / top + 18, y + 23, f"{v / 1000:.1f}", 28, TEXT, "bold", a, anchor="lm")
    b = k(2)
    cv.panel(MX, 446, W - MX, 566, edge=LINE, a=b)
    cv.text(100, 460, "How to read this", 22, WARN, "bold", b, PANEL)
    cv.text(100, 494, "One run of benches/evm_bench.rs, 1,000 samples each, on a busy shared machine.", 22, TEXT, "sans", b, PANEL)
    cv.text(100, 526, "The new-handle case also clones the small test database.", 22, TEXT, "sans", b, PANEL)


TRACE, LAZY, BENCH = [], [], []


def build(ev):
    global TRACE, LAZY, BENCH
    TRACE, LAZY, BENCH = ev["db_calls"], ev["lazy_reads"], ev["bench_p50_ns"]
    r = {n: v for n, v in BENCH}
    return Video("engineering", [
        Scene("One storage read, two languages", "Example: the counter contract from example/trace_request.rs", question, [
            "A contract running in Zig asks for storage slot 0.",
            "The answer is in a Rust database. Let's follow the request."]),
        Scene("The whole request", f"Sources: evm.rs:145-510 and database_bridge.rs at {SHA}", sequence, [
            "Every call first resets the Zig engine.",
            "The adapter reads both accounts, then passes code and context over a C ABI.",
            "Then it starts execution.",
            "When the contract reads slot 0, Zig calls back into Rust for the value.",
            "Afterwards the adapter turns changed slots into REVM state."]),
        Scene("The engine looks locally first", f"Excerpt: storage.zig:60-72 at {SHA}", load_zig, [
            "Zig checks its own map first.",
            "On a miss, it encodes the slot as 32 bytes and calls the loader.",
            "It keeps the value, so the next read stays in Zig."]),
        Scene("Rust answers the callback", f"Excerpt: database_bridge.rs:266-275 at {SHA}", load_rs, [
            "The loader is a Rust function. It writes the value back through a pointer.",
            "A database error is saved, and returned after execution stops.",
            "The callbacks live only as long as the execution."]),
        Scene("What the database actually saw", f"Recorded by example/trace_request.rs at {SHA}, 25 Dec 2026", recorded, [
            "We recorded one counter call. It starts with three account reads.",
            "Then comes one storage read, from the contract.",
            "Two more lookups build the reported state change."]),
        Scene("Only the slots you touch", "Measured by example/trace_request.rs, 25 Dec 2026", lazy, [
            "The database holds 256 slots. Reading four of them makes four calls.",
            "Cost follows what the contract reads, not what it stores."]),
        Scene("What a tiny call costs", f"Measured: BENCH_ITERS=1000 cargo bench --locked --bench evm_bench at {SHA}, 25 Dec 2026", cost, [
            f"A tiny call took {r['arith_add_return'] / 1000:.1f} microseconds here, against {r['revm_baseline_add'] / 1000:.1f} in REVM.",
            f"An empty contract took {r['evm_reset_stop'] / 1000:.1f}, so nearly all of that is fixed cost per call.",
            "This is one run of very small calls. It does not show how longer contracts compare."]),
    ])
