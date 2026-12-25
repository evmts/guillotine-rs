"""State: what is published, how it moves, what it competes with, what is unknown."""
from datetime import date

from kit import DB, DIM, LINE, MX, PANEL, RUST, TEXT, W, WARN, ZIG, Scene, Video

SHA = "da37498"


def intro(cv, k):
    a = k(0, 0.3)
    cv.panel(MX, 170, 470, 330, edge=RUST, a=a)
    cv.text(100, 192, "Your Rust code", 28, RUST, "bold", a, PANEL)
    cv.text(100, 240, "REVM 30 types: Context,", 21, TEXT, "sans", a, PANEL)
    cv.text(100, 270, "Database, TxEnv", 21, TEXT, "sans", a, PANEL)
    cv.arrow(486, 250, 794, 250, TEXT, k(0, 1.0, 0.9))
    cv.text(640, 206, "guillotine-rs", 26, TEXT, "bold", k(0, 1.4), anchor="ma")
    cv.text(640, 268, "C ABI", 20, DIM, "sans", k(0, 1.4), anchor="ma")
    b = k(0, 1.8)
    cv.panel(810, 170, W - MX, 330, edge=ZIG, a=b)
    cv.text(838, 192, "guillotine-mini", 28, ZIG, "bold", b, PANEL)
    cv.text(838, 240, "EVM interpreter in Zig,", 21, TEXT, "sans", b, PANEL)
    cv.text(838, 270, "source vendored in repo", 21, TEXT, "sans", b, PANEL)
    c = k(1)
    cv.text(MX, 410, "25 December 2026", 44, TEXT, "head", c)
    cv.text(MX, 474, f"main at {SHA}, last commit 24 December 2026", 24, DIM, "sans", c)


def published(cv, k):
    x0, x1, y = 110, 1150, 216
    d0, d1 = date(2025, 9, 1), date(2026, 12, 31)

    def px(d):
        return x0 + (x1 - x0) * (d - d0).days / (d1 - d0).days
    cv.line((x0, y, x0 + (x1 - x0) * k(0, 0, 1.2), y), LINE, 3)
    for d, s, side in ((date(2025, 9, 9), "0.1.0", "ma"), (date(2025, 10, 24), "0.1.1 to 0.1.3", "la")):
        a = k(0, 0.4)
        cv.dot(px(d), y, 9, RUST, a)
        cv.text(px(d), y - 50, s, 22, TEXT, "monob", a, anchor=side)
        cv.text(px(d), y + 24, f"{d.day} {d:%b %Y}", 18, DIM, "sans", a, anchor=side)
    a = k(1)
    cv.dot(px(date(2026, 12, 24)), y, 9, WARN, a, hollow=True)
    cv.text(1180, y - 50, "0.1.4", 22, WARN, "monob", a, anchor="ra")
    cv.text(1180, y + 24, "on main, not in the index", 18, WARN, "sans", a, anchor="ra")
    b = k(2)
    for x, edge, head, rows in (
        (MX, RUST, "cargo add gives 0.1.3", ("Downloads the Zig engine during the build",
                                             "README asks for Zig 0.15.1 or newer",
                                             "README warns it is “currently vibes”")),
        (652, WARN, "main holds 0.1.4", ("Zig engine source ships in the crate",
                                         "Builds with exactly Zig 0.17.1",
                                         "Adds access lists and blob hashes"))):
        cv.panel(x, 318, x + 556, 530, edge=edge, a=b)
        cv.text(x + 26, 338, head, 26, edge, "bold", b, PANEL)
        for i, r in enumerate(rows):
            cv.text(x + 26, 388 + 42 * i, r, 22, TEXT, "sans", b, PANEL, maxw=510)


MONTHS = [("Oct", 42)] + [(m, 0) for m in "Nov Dec Jan Feb Mar Apr May Jun Jul Aug Sep Oct".split()] + [("Nov", 4), ("Dec", 12)]


def activity(cv, k):
    x0, base, top, step = 130, 500, 170, 72
    for v in (0, 20, 40):
        yy = base - (base - top) * v / 44
        cv.line((x0, yy, x0 + step * 15, yy), LINE, 1)
        cv.text(x0 - 14, yy, str(v), 18, DIM, anchor="rm")
    for i, (m, n) in enumerate(MONTHS):
        a = k(0, 0.2) if i < 1 else k(1) if i < 13 else k(2)
        x = x0 + step * i + step / 2
        h = (base - top) * n / 44 * a
        cv.rect(x - 22, base - h, x + 22, base, RUST)
        if n:
            cv.text(x, base - h - 34, str(n), 24, TEXT, "bold", a, anchor="ma")
        cv.text(x, base + 12, m, 18, DIM, anchor="ma")
    cv.text(x0 + step * 0.5, base + 38, "2025", 18, DIM, anchor="ma")
    cv.text(x0 + step * 3.5, base + 38, "2026", 18, DIM, anchor="ma")
    a = k(1, 0.3)
    cv.line((x0 + step + 8, 400, x0 + step * 13 - 8, 400), WARN, 2, a)
    cv.text(x0 + step * 7, 358, "no commits from 27 Oct 2025 to 23 Nov 2026", 24, WARN, "sans", a, anchor="ma")
    cv.text(W - MX, 122, "commits per month", 20, DIM, anchor="ra")


# First publication of each REVM major version: crates.io index, x.0.0 rows.
MAJORS = [(30, date(2025, 10, 7)), (31, date(2025, 10, 30)), (32, date(2025, 11, 10)), (33, date(2025, 11, 12)),
          (34, date(2026, 1, 15)), (35, date(2026, 3, 3)), (36, date(2026, 3, 4)), (37, date(2026, 4, 10)),
          (38, date(2026, 4, 17)), (39, date(2026, 5, 19)), (40, date(2026, 5, 20)), (41, date(2026, 6, 11)),
          (42, date(2026, 7, 23)), (43, date(2026, 8, 26))]


def drift(cv, k):
    x0, x1, base, top = 140, 1000, 510, 165
    d0, d1 = date(2025, 10, 1), date(2026, 12, 25)

    def px(d):
        return x0 + (x1 - x0) * (d - d0).days / (d1 - d0).days

    def py(v):
        return base - (base - top) * (v - 29) / 14.5
    for v in (30, 35, 40):
        cv.line((x0, py(v), x1, py(v)), LINE, 1)
        cv.text(x0 - 14, py(v), str(v), 18, DIM, anchor="rm")
    for y, m, s in ((2025, 10, "Oct 2025"), (2026, 1, "Jan 2026"), (2026, 4, "Apr"), (2026, 7, "Jul"), (2026, 10, "Oct")):
        cv.text(px(date(y, m, 1)), base + 14, s, 18, DIM, anchor="ma" if s != "Oct 2025" else "la")
    cv.text(MX, 122, "REVM major version, by first release date", 20, DIM)
    a = k(0, 0, 1.2)
    cv.line((px(MAJORS[0][1]), py(30), px(MAJORS[0][1]) + (x1 - px(MAJORS[0][1])) * a, py(30)), RUST, 4)
    cv.text(x1 + 16, py(30), "guillotine-rs", 20, RUST, "bold", a, anchor="lm")
    cv.text(x1 + 16, py(30) + 26, "REVM 30.2.0", 18, DIM, "sans", a, anchor="lm")
    lim = px(d0) + (x1 - px(d0)) * k(1, 0, 2.0)
    pts = [(px(MAJORS[0][1]), py(30))]
    for (v, d) in MAJORS[1:]:
        if px(d) <= lim:
            pts += [(px(d), pts[-1][1]), (px(d), py(v))]
    if k(1) > 0.02:
        cv.line(pts + [(max(lim, pts[-1][0]), pts[-1][1])], DB, 4)
    b = k(1, 1.2)
    cv.text(x1 + 16, py(43), "REVM", 20, DB, "bold", b, anchor="lm")
    cv.text(x1 + 16, py(43) + 26, "43.0.3", 18, DIM, "sans", b, anchor="lm")
    c = k(2)
    cv.line((x1 + 6, py(42.3), x1 + 6, py(30.6)), WARN, 2, c)
    cv.text(x1 + 24, py(37), "13 majors", 26, WARN, "bold", c, anchor="lm")
    cv.text(x1 + 24, py(37) + 30, "apart", 20, WARN, "sans", c, anchor="lm")


def rivals(cv, k):
    cols = (MX, 430, 720, 1000)
    for x, s in zip(cols, ("Crate", "Latest release", "Published", "Releases in 2026")):
        cv.text(x, 128, s, 20, DIM, "sans", k(0))
    rows = (("revm", "43.0.3", "24 Sep 2026", 17, DB, 0), ("evm", "1.2.0", "27 Nov 2026", 3, TEXT, 0),
            ("guillotine-rs", "0.1.3", "24 Oct 2025", 0, RUST, 1))
    for i, (n, v, d, c, col, cue) in enumerate(rows):
        y, a = 172 + 56 * i, k(cue, 0.2 * i if cue == 0 else 0)
        cv.line((MX, y - 8, W - MX, y - 8), LINE, 1, a)
        cv.text(cols[0], y, n, 26, col, "monob", a)
        cv.text(cols[1], y, v, 26, TEXT, "mono", a)
        cv.text(cols[2], y, d, 24, TEXT, "sans", a)
        cv.text(cols[3], y, str(c), 26, TEXT, "bold", a)
    b = k(2)
    cv.text(MX, 372, "Use guillotine-rs for", 24, ZIG, "bold", b)
    for i, s in enumerate(("Contract calls with output, logs and gas", "Changed storage slots, loaded on demand",
                           "Access lists and blob hashes")):
        cv.text(MX, 416 + 38 * i, s, 22, TEXT, "sans", b)
    c = k(3)
    cv.text(652, 372, "Its README says to use REVM for", 24, DB, "bold", c)
    for i, s in enumerate(("Full transaction validation", "Fee and nonce accounting", "Contract creation and complete state")):
        cv.text(652, 416 + 38 * i, s, 22, TEXT, "sans", c)


def unknown(cv, k):
    rows = (("Crate downloads", "crates.io API refused by this sandbox"),
            ("Stars, forks, open issues, CI runs", "GitHub API and pages refused"),
            ("Dependent crates", "the crates.io index does not list them"),
            ("Production users", "none named in the repository"))
    for i, (n, why) in enumerate(rows):
        y, a = 136 + 62 * i, k(0, 0.25 * i)
        cv.text(MX, y, n, 26, TEXT, "bold", a)
        cv.text(560, y, "unavailable" if i < 3 else "unknown", 24, WARN, "mono", a)
        cv.text(766, y + 2, why, 21, DIM, "sans", a)
        cv.line((MX, y + 46, W - MX, y + 46), LINE, 1, a)
    b = k(1)
    cv.panel(MX, 412, W - MX, 560, edge=LINE, a=b)
    cv.text(100, 430, "docs/foundry-and-reth.md, on the optional full backend", 20, DIM, "mono", b, PANEL)
    cv.text(100, 470, "“Stock forge does not load this crate as a runtime EVM plugin.”", 24, TEXT, "sans", b, PANEL)
    cv.text(100, 510, "“This is experimental, not a production consensus execution integration.”", 24, TEXT, "sans", b, PANEL)


def close(cv, k):
    rows = (("Working", "TESTS tests pass at this commit, run here on Linux x86_64", ZIG),
            ("Waiting", "0.1.4 is a release candidate; 0.1.3 is what Cargo installs", WARN),
            ("Unproven", "No public evidence of adoption was reachable", DIM))
    for i, (n, s, c) in enumerate(rows):
        y, a = 170 + 116 * i, k(i)
        cv.rect(MX, y, MX + 6, y + 76, c, a)
        cv.text(MX + 30, y - 2, n, 34, c if c != DIM else TEXT, "bold", a)
        cv.text(MX + 30, y + 46, s.replace("TESTS", str(N_TESTS)), 25, TEXT if c != DIM else DIM, "sans", a)


N_TESTS = 0  # set from evidence.json by build()


def build(ev):
    global N_TESTS
    N_TESTS = ev["tests_passed"]
    return Video("state", [
        Scene("Where guillotine-rs stands", f"Source: README.md and commit log, evmts/guillotine-rs at {SHA}", intro, [
            "guillotine-rs runs Ethereum contract calls on a Zig engine, behind REVM's types.",
            "This is its public state on 25 December 2026."]),
        Scene("The published crate trails the repository",
              f"Sources: crates.io index, 25 Dec 2026; guillotine-rs 0.1.3 archive; repository at {SHA}", published, [
                  "crates.io has four versions. The newest, 0.1.3, is from October 2025.",
                  "The repository has moved on to 0.1.4, still a release candidate.",
                  "So Cargo users get an older build with fewer features."]),
        Scene("A burst, a 13-month pause, a restart", "Source: public git history, author dates, 58 commits, read 25 Dec 2026", activity, [
            "42 of 58 public commits landed in October 2025.",
            "Then almost thirteen months passed with none.",
            "Work resumed in late November 2026, with 16 commits so far."]),
        Scene("REVM moved on while it waited", f"Sources: crates.io index for revm, 25 Dec 2026; Cargo.lock at {SHA}", drift, [
            "The adapter targets REVM 30.2, from October 2025.",
            "REVM kept releasing, and reached 43.0.3 by September 2026.",
            "Apps on current REVM cannot pass their types straight in."]),
        Scene("The alternatives", f"Sources: crates.io index, 25 Dec 2026 (yanked releases counted); README.md at {SHA}", rivals, [
            "REVM and the evm crate are two Rust alternatives. Both shipped in 2026.",
            "guillotine-rs has not published this year.",
            "It executes calls and reports what changed.",
            "For the rest of a transaction, its README points to REVM."]),
        Scene("What we could not establish", f"Sources: requests made 25 Dec 2026; docs/foundry-and-reth.md at {SHA}", unknown, [
            "Downloads, stars, issues and dependents were unavailable to us.",
            "The docs also say it is not a drop-in engine for Foundry."]),
        Scene("The short version", f"Sources: cargo test --locked at {SHA}, 25 Dec 2026; crates.io index", close, [
            f"All {N_TESTS} tests passed when we ran them at this commit.",
            "The release is still pending, and it targets an older REVM.",
            "Adoption remains an open question."]),
    ])
