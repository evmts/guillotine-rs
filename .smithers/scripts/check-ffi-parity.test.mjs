import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { copyFileSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import test from "node:test"

test("a commented Zig declaration cannot satisfy or override Rust FFI parity", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "ffi parity "))
  t.after(() => rmSync(dir, { recursive: true, force: true }))
  for (const path of [".smithers/scripts", "src/guillotine_mini", "vendor/guillotine-mini"]) {
    mkdirSync(join(dir, path), { recursive: true })
  }
  const checker = join(dir, ".smithers/scripts/check-ffi-parity.mjs")
  copyFileSync(new URL("./check-ffi-parity.mjs", import.meta.url), checker)
  writeFileSync(join(dir, "src/guillotine_mini/ffi.rs"), `
    pub fn evm_reset(h: *mut Handle);
    pub fn evm_destroy(h: *mut Handle);
  `)
  const check = (declarations) => {
    writeFileSync(join(dir, "vendor/guillotine-mini/root_c.zig"),
      "export fn evm_reset(h: ?*Handle) void {}\n" + declarations)
    return spawnSync(process.execPath, [checker], { encoding: "utf8" })
  }
  const live = "export fn evm_destroy(h: ?*Handle) void {}"
  const valid = check(live + "\n// export fn evm_destroy() void {}")
  assert.equal(valid.status, 0, valid.stderr)
  const missing = check("// " + live)
  assert.notEqual(missing.status, 0)
  assert.match(missing.stderr, /evm_destroy: .*missing/)
  const mismatch = check("export fn evm_destroy() void {}\n// " + live)
  assert.notEqual(mismatch.status, 0)
  assert.match(mismatch.stderr, /evm_destroy: arity mismatch/)
})
