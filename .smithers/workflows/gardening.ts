import { Flow } from "@smthrs/flow"
import { Node } from "@smthrs/plan"
import { CiJob } from "@smthrs/sandbox"
import { Schema } from "effect"

const promptCheck = CiJob.make("gardening-prompt", {
  steps: [
    {
      name: "verify-prompt",
      run: "test -s .smithers/prompts/gardening.md && head -n 5 .smithers/prompts/gardening.md",
    },
    {
      name: "verify-docs-and-manifests",
      run: "test -s README.md && test -s AGENTS.md && test -s SECURITY.md && test -s docs/architecture.md && test -s formal/GuillotineRsFormal.lean && test -s vendor/README.md && test -s Cargo.toml && test -s Cargo.lock",
    },
  ],
})

const ffiParity = CiJob.make("ffi-abi-parity", {
  steps: [
    {
      name: "check-ffi-parity",
      run: "node .smithers/scripts/check-ffi-parity.mjs",
    },
  ],
})

const rustHygiene = CiJob.make("rust-hygiene", {
  steps: [
    {
      name: "cargo-fmt-check",
      run: "if command -v cargo >/dev/null 2>&1; then cargo fmt --all -- --check; else echo 'cargo unavailable in container'; fi",
    },
    {
      name: "cargo-clippy-and-test",
      run: "if command -v cargo >/dev/null 2>&1 && command -v zig >/dev/null 2>&1; then cargo clippy --locked --all-targets -- -D warnings && PROPTEST_CASES=256 cargo test --locked; else echo 'cargo or zig unavailable in container'; fi",
    },
  ],
})

export default Flow.make("gardening", {
  description:
    "Daily repository gardening for evmts/guillotine-rs: prompt integrity, FFI C ABI parity, docs/vendor provenance, and Cargo hygiene.",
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
    promptCheck: CiJob.Result,
    ffiParity: CiJob.Result,
    rustHygiene: CiJob.Result,
  }),
  body: () =>
    Node.all({
      promptCheck: promptCheck.call(),
      ffiParity: ffiParity.call(),
      rustHygiene: rustHygiene.call(),
    }),
})
