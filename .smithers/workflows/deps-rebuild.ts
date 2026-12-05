import { Flow } from "@smthrs/flow"
import { Node } from "@smthrs/plan"
import { CiJob } from "@smthrs/sandbox"
import { Schema } from "effect"

const vendorDrift = CiJob.make("vendor-drift", {
  steps: [
    {
      name: "check-upstream-guillotine-drift",
      run: [
        "gm_pinned=$(grep -Eo 'evmts/guillotine-mini/tree/[a-f0-9]{40}' vendor/README.md | head -n 1 | awk -F/ '{print $NF}')",
        "vol_pinned=$(grep -Eo 'evmts/voltaire/tree/[a-f0-9]{40}' vendor/README.md | head -n 1 | awk -F/ '{print $NF}')",
        "echo \"vendored guillotine-mini=$gm_pinned voltaire=$vol_pinned\"",
        "if command -v curl >/dev/null 2>&1; then",
        "  gm_head=$(curl -fsSL --max-time 15 -H 'Accept: application/vnd.github.sha' https://api.github.com/repos/evmts/guillotine-mini/commits/main 2>/dev/null || true)",
        "  g_head=$(curl -fsSL --max-time 15 -H 'Accept: application/vnd.github.sha' https://api.github.com/repos/evmts/guillotine/commits/main 2>/dev/null || true)",
        "  if [ -n \"$gm_head\" ]; then echo \"upstream guillotine-mini=$gm_head\"; if [ \"$gm_pinned\" != \"$gm_head\" ]; then echo \"DRIFT: evmts/guillotine-mini moved $gm_pinned -> $gm_head\"; fi; fi",
        "  if [ -n \"$g_head\" ]; then echo \"upstream guillotine=$g_head\"; fi",
        "fi",
      ].join("\n"),
    },
    {
      name: "check-ffi-abi-parity",
      run: "node .smithers/scripts/check-ffi-parity.mjs",
    },
  ],
})

const rustBuildTest = CiJob.make("rust-build-test", {
  needs: ["vendor-drift"],
  steps: [
    {
      name: "cargo-fmt",
      run: "if command -v cargo >/dev/null 2>&1; then cargo fmt --all -- --check; else echo 'cargo unavailable in container'; fi",
    },
    {
      name: "cargo-clippy",
      run: "if command -v cargo >/dev/null 2>&1 && command -v zig >/dev/null 2>&1; then cargo clippy --locked --all-targets -- -D warnings; else echo 'cargo or zig unavailable in container'; fi",
    },
    {
      name: "cargo-test-and-doc",
      run: "if command -v cargo >/dev/null 2>&1 && command -v zig >/dev/null 2>&1; then PROPTEST_CASES=1024 cargo test --locked && RUSTDOCFLAGS='-D warnings' cargo doc --locked --no-deps; else echo 'cargo or zig unavailable in container'; fi",
    },
  ],
})

export default Flow.make("deps-rebuild", {
  description:
    "Daily upstream guillotine/guillotine-mini vendor drift audit, ffi.rs <-> root_c.zig ABI parity check, and cargo fmt/clippy/test verification.",
  capabilities: ["sandbox:job"],
  modelInvocable: true,
  payload: {
    run: Schema.String,
    repo: Schema.String,
    sha: Schema.String,
    ref: Schema.String,
    event: Schema.String,
  },
  success: Schema.Struct({
    vendorDrift: CiJob.Result,
    rustBuildTest: CiJob.Result,
  }),
  body: () =>
    Node.all({
      vendorDrift: vendorDrift.call(),
      rustBuildTest: rustBuildTest.call(),
    }),
})
