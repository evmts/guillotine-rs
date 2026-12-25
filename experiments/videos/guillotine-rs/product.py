"""Product: run one contract call through the adapter and prove the answer."""
from kit import DB, DIM, LINE, MX, PANEL, RUST, TEXT, W, WARN, ZIG, Scene, Video

SHA = "da37498"


def goal(cv, k):
    a = k(0, 0.3)
    cv.panel(MX, 170, 420, 390, edge=DB, a=a)
    cv.text(246, 192, "slot 0, before", 22, DIM, "sans", a, PANEL, "ma")
    cv.text(246, 242, "41", 92, DB, "head", a, PANEL, "ma")
    b = k(1)
    cv.arrow(440, 280, 500, 280, TEXT, b)
    cv.panel(514, 170, 766, 390, edge=ZIG, a=b)
    cv.text(640, 192, "counter contract", 22, DIM, "sans", b, PANEL, "ma")
    cv.text(640, 252, "slot0 += 1", 28, ZIG, "monob", b, PANEL, "ma")
    cv.text(640, 306, "return slot0", 28, ZIG, "monob", b, PANEL, "ma")
    c = k(1, 1.0)
    cv.arrow(780, 280, 840, 280, TEXT, c)
    cv.panel(860, 170, W - MX, 390, edge=RUST, a=c)
    cv.text(1034, 192, "expected answer", 22, DIM, "sans", c, PANEL, "ma")
    cv.text(1034, 242, "42", 92, RUST, "head", c, PANEL, "ma")
    cv.text(MX, 460, "No node, no network, no keys. The state lives in memory.", 26, TEXT, "sans", k(1, 1.6))


def setup(cv, k):
    for i, (n, s) in enumerate((("Rust", "1.91 or newer"), ("Zig", "0.17.1 exactly"), ("C linker", "native, plus SDK"))):
        a, x = k(0, 0.25 * i), MX + 386 * i
        cv.panel(x, 128, x + 364, 218, edge=LINE, a=a)
        cv.text(x + 24, 140, n, 26, TEXT, "bold", a, PANEL)
        cv.text(x + 24, 176, s, 22, DIM, "sans", a, PANEL)
    b = k(1)
    cv.panel(MX, 250, W - MX, 410, edge=LINE, a=b)
    cv.code(100, 272, ["export ZIG=/path/to/zig-0.17.1/zig",
                       "cp experiments/videos/guillotine-rs/example/counter_call.rs examples/",
                       "cargo run --locked --example counter_call"], b, 22, 42, hot=(2,))
    cv.text(MX, 474, "Cargo builds the vendored Zig engine and links it for you.", 26, TEXT, "sans", k(2))
    cv.text(MX, 516, "A different Zig version stops the build with a message naming the one it wants.", 22, DIM, "sans", k(2, 0.4))


OPS = (("5f 54", "PUSH0 SLOAD", "read slot 0", 0), ("60 01 01", "PUSH1 1 ADD", "add one", 0),
       ("80 5f 55", "DUP1 PUSH0 SSTORE", "write slot 0", 1), ("5f 52", "PUSH0 MSTORE", "copy to memory", 2),
       ("60 20 5f f3", "PUSH1 32 PUSH0 RETURN", "return 32 bytes", 2))


def contract(cv, k):
    for x, s in ((100, "bytes"), (330, "instructions"), (770, "effect")):
        cv.text(x, 126, s, 20, DIM)
    for i, (hx, op, eff, cue) in enumerate(OPS):
        y, a = 164 + 72 * i, k(cue, 0.35 * (i % 2))
        cv.panel(MX, y, W - MX, y + 60, a=a)
        cv.text(100, y + 14, hx, 25, WARN, "monob", a, PANEL)
        cv.text(330, y + 14, op, 25, TEXT, "mono", a, PANEL)
        cv.text(770, y + 14, eff, 25, ZIG, "sans", a, PANEL)
    cv.text(MX, 540, "14 bytes in total", 22, DIM, "sans", k(2, 0.6))


SETUP = ["db.insert_account_storage(counter, U256::ZERO, U256::from(41)).unwrap();", "",
         "let ctx = Context::mainnet()",
         "    .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)",
         "    .with_db(db.clone());",
         "let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();",
         "let tx = TxEnv::builder()",
         "    .kind(TxKind::Call(counter))",
         "    .gas_limit(100_000)",
         "    .build()",
         "    .unwrap();", "",
         "let first = evm.transact(tx.clone()).unwrap();"]


def calling(cv, k):
    cv.panel(MX, 122, W - MX, 576, edge=LINE, a=k(0))
    groups = ((0,), (2, 3, 4, 5), (6, 7, 8, 9, 10, 12))
    on = 2 if k(2) > 0.02 else 1 if k(1) > 0.02 else 0
    cv.code(100, 142, SETUP, k(0), 21, 32, hot=groups[on])


def run(cv, k):
    cv.panel(MX, 128, W - MX, 440, fill="#0B0E13", edge=LINE, a=k(0))
    on = "#0B0E13"
    cv.text(100, 150, "$ cargo run --locked --example counter_call", 22, DIM, "mono", k(0), on)
    notes = ("the call did not revert", "the counter's return value", "engine gas only", "the storage change, not yet saved")
    for i, (s, note) in enumerate(zip(OUT[:4], notes)):
        y, a = 204 + 52 * i, k((1, 1, 2, 3)[i], 0.4 * (i == 1))
        cv.text(100, y, s, 25, TEXT, "monob", a, on)
        cv.text(660, y + 2, note, 22, (ZIG, RUST, WARN, DB)[i], "sans", a, on)
    cv.text(MX, 476, "2,100 cold slot read + 2,900 slot write + 26 for the other instructions = 5,026", 24, WARN, "sans", k(2, 0.5))


def compare(cv, k):
    cols = (MX, 520, 800)
    for x, s, c in zip(cols, ("", "guillotine-rs", "REVM 30.2"), (DIM, RUST, DB)):
        cv.text(x, 130, s, 26, c, "bold", k(0))
    for i, (n, a_, b_) in enumerate((("return value", "42", "42"), ("slot 0 after", "42", "42"), ("gas used", GAS, RGAS))):
        y, a = 186 + 66 * i, k(1 if i == 2 else 0, 0.3 * (i + 1) if i < 2 else 0)
        cv.line((MX, y - 10, W - MX, y - 10), LINE, 1, a)
        cv.text(cols[0], y, n, 26, TEXT, "sans", a)
        cv.text(cols[1], y, a_, 28, TEXT, "monob", a)
        cv.text(cols[2], y, b_, 28, TEXT, "monob", a)
        cv.text(1010, y, "equal" if i < 2 else "21,000 apart", 24, ZIG if i < 2 else WARN, "bold", a)
    b = k(1, 0.7)
    x0, sc = MX, 1136 / 26026
    cv.rect(x0, 420, x0 + 21000 * sc * b, 466, DB)
    cv.rect(x0 + 21000 * sc, 420, x0 + 26026 * sc, 466, RUST, b)
    cv.text(x0 + 16, 430, "21,000 base transaction cost, counted by REVM only", 22, "#0B0E13", "bold", b, DB)
    cv.text(x0 + 21000 * sc + 14, 430, "5,026 both", 22, "#0B0E13", "bold", b, RUST)
    cv.text(MX, 506, "assert_eq!(first.result.gas_used() + 21_000, expected.result.gas_used());", 22, TEXT, "mono", k(2))


def commit(cv, k):
    cv.panel(MX, 128, W - MX, 206, edge=LINE, a=k(1))
    cv.text(100, 150, "evm.ctx.journaled_state.database.commit(first.state);", 25, TEXT, "monob", k(1), PANEL)
    for i, (n, v, note, cue) in enumerate((("call 1", "42", "", 0), ("call 2", "42", "no commit between", 0), ("call 3", "43", "after commit", 1))):
        a, x = k(cue, 0.4 * i if cue == 0 else 0.6), MX + 386 * i
        cv.panel(x, 244, x + 364, 466, edge=RUST if i == 2 else LINE, a=a)
        cv.text(x + 182, 262, n, 24, DIM, "sans", a, PANEL, "ma")
        cv.text(x + 182, 304, v, 84, RUST if i == 2 else TEXT, "head", a, PANEL, "ma")
        cv.text(x + 182, 424, note, 22, DIM, "sans", a, PANEL, "ma")
    cv.text(MX, 500, "transact() reports changes. Saving them is the caller's decision.", 26, TEXT, "sans", k(0, 0.9))


def worked(cv, k):
    for i, s in enumerate(("success is true, and the output is 42", "slot 0 reads 41 -> 42 in the returned state",
                           "REVM agrees on output, slot and gas (after the 21,000 offset)", "the program ends with “all checks passed”")):
        y, a = 136 + 56 * i, k(0, 0.35 * i)
        cv.line((MX + 4, y + 16, MX + 12, y + 25, MX + 28, y + 6), ZIG, 4, a)
        cv.text(MX + 50, y, s, 26, TEXT, "sans", a)
    b = k(1)
    cv.panel(MX, 390, W - MX, 556, edge=WARN, a=b)
    cv.text(100, 408, "Stay with REVM for", 26, WARN, "bold", b, PANEL)
    cv.text(100, 454, "contract creation at the top level, nonce and fee accounting,", 24, TEXT, "sans", b, PANEL)
    cv.text(100, 490, "and full transaction validation.", 24, TEXT, "sans", b, PANEL)


OUT, GAS, RGAS = [], "", ""


def build(ev):
    global OUT, GAS, RGAS
    OUT, GAS, RGAS = ev["counter_output"], f"{ev['gas']:,}", f"{ev['revm_gas']:,}"
    assert ev["gas"] == 5026 == 2100 + 2900 + 26 and ev["revm_gas"] == 26026
    return Video("product", [
        Scene("Call a contract, then check the answer", "Example: example/counter_call.rs in this bundle", goal, [
            "We will call a counter contract that currently holds 41.",
            "The call should add one, store the result, and return 42."]),
        Scene("Set up the build", f"Sources: README.md and build.rs:23-34 at {SHA}", setup, [
            "You need Rust, a C linker and Zig 0.17.1.",
            "Copy the example into a checkout and run it.",
            "The first build is slow, because it compiles the Zig engine."]),
        Scene("The input: 14 bytes of contract code", "Example: example/counter_call.rs", contract, [
            "The contract reads slot 0 and adds one.",
            "It writes the new value back to slot 0.",
            "Then it returns the same value."]),
        Scene("Make the call from Rust", "Excerpt: example/counter_call.rs, whitespace compacted", calling, [
            "Put 41 into REVM's in-memory database.",
            "Hand that database to the adapter, using Cancun rules.",
            "Build a normal REVM transaction and pass it to transact."]),
        Scene("Read the result", f"Recorded output, run at {SHA} on Linux x86_64, 25 Dec 2026", run, [
            "This is output from a real run.",
            "The call succeeded and returned 42.",
            "It used 5,026 gas, almost all on the storage slot.",
            "Slot 0 went from 41 to 42."]),
        Scene("Check it against REVM", "Recorded output, same run; the program asserts every row", compare, [
            "The example repeats the call in REVM. Output and storage match.",
            "Gas differs by 21,000: the adapter leaves out the base transaction cost.",
            "The example asserts that exact offset."]),
        Scene("Save the change yourself", "Recorded output, same run: uncommitted 42, committed 43", commit, [
            "Call it again and you still get 42. Nothing was saved.",
            "Commit the returned state, and the next call gives 43."]),
        Scene("How to tell it worked", f"Sources: recorded run; README.md at {SHA}", worked, [
            "Look for these four signs in your own run.",
            "For fees, nonces or deployment, keep using REVM."]),
    ])
