# guillotine-rs videos

Three silent, captioned 1280x720 videos at 24 fps, drawn with Pillow and encoded with ffmpeg:

| Video | Question it answers |
|---|---|
| `state` | What is published, how is the project moving, and what is unknown? |
| `product` | How do I run one contract call and confirm the answer? |
| `engineering` | How does a storage read travel from the Zig engine to a REVM database and back? |

The renderer burns captions into each video and generates its output VTT
from the same cues. Use `--captions` to refresh the tracked caption files.
All facts describe commit `da37498460e31c92a0f1c2ccb9c192d0d76438ea` on 25 December 2026.

## Render and check

```sh
python3 render.py --captions                      # after editing any caption
python3 checks.py --repo ../../..                 # layout, captions, quoted code
python3 render.py --out /tmp/guillotine-videos    # MP4 and VTT files, one encoder thread
python3 checks.py --repo ../../.. --videos /tmp/guillotine-videos
python3 render.py --stills /tmp/stills product    # one PNG per caption
```

Made with Python 3, Pillow 13.0.0, ffmpeg 6.1.1 (libx264), Inter and JetBrains Mono from
`/usr/share/fonts`. The renderer also searches the user and system font folders on macOS.
It falls back to DejaVu Sans and DejaVu Sans Mono, then Arial and Courier New.
Rerun the layout check when fonts change.

`checks.py` fails on text outside its area, overlapping text, caption gaps, captions above 17
characters a second, a length outside 45 to 90 seconds, excerpts that differ from the checkout, any
audio stream, or a decoded frame that does not match its scene and caption.

## Rerun the evidence

`evidence.json` holds the recorded results. To reproduce them from the repository root:

```sh
export ZIG=/path/to/zig-0.17.1/zig
cp experiments/videos/guillotine-rs/example/*.rs examples/
cargo run --locked --example counter_call     # product video
cargo run --locked --example trace_request    # engineering: database calls, lazy reads
cargo test --locked                           # state: test count
BENCH_ITERS=1000 cargo bench --locked --bench evm_bench   # engineering: timings (p50 column)
```

Recorded on Linux x86_64 with rustc 1.100.1 and Zig 0.17.1 (the `ziglang` package on PyPI).
Timings come from one run on a busy shared machine and will differ elsewhere.

## Sources

All read on 25 December 2026. Repository paths are at `da37498`.

| Claim | Primary source |
|---|---|
| Published versions and dates of guillotine-rs | <https://index.crates.io/gu/il/guillotine-rs> (`vers`, `pubtime`) |
| REVM versions and dates | <https://index.crates.io/re/vm/revm> |
| evm crate versions and dates | <https://index.crates.io/3/e/evm> |
| What 0.1.3 contains | <https://static.crates.io/crates/guillotine-rs/guillotine-rs-0.1.3.crate>: `README.md`, `build.zig.zon`, `build.rs` |
| 0.1.4 is a release candidate; scope; when to use REVM | `Cargo.toml`, `README.md` |
| Vendored engine, exact Zig version | `vendor/README.md`, `build.rs:23-34` |
| Pinned REVM 30.2.0 | `Cargo.lock` |
| Commits per month | Public history of `main` and `native-ffi-build`, author dates: 42 in Oct 2025, 4 in Nov 2026, 12 in Dec 2026 |
| Foundry and full-backend limits | `docs/foundry-and-reth.md` |
| Request path | `src/guillotine_mini/evm.rs:145-510`, `src/guillotine_mini/database_bridge.rs:243-277`, `vendor/guillotine-mini/storage.zig:60-72`, `vendor/guillotine-mini/instructions/handlers_storage.zig:12-24` |

Release counts include yanked versions. In the REVM chart, each step is the date of the `x.0.0` release.

## Unavailable

- Crate downloads: the crates.io API was refused by the sandbox network.
- Stars, forks, issues, pull requests and CI results: the GitHub API and web pages were refused.
- Dependent crates: the crates.io index does not list them.
- Production users: the repository names none.

The `full-guillotine` backend was not built or run. It needs an external library.
