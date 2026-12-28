#!/usr/bin/env node
import fs from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..")
const ffiText = fs.readFileSync(path.join(root, "src/guillotine_mini/ffi.rs"), "utf8")
const zigText = fs.readFileSync(path.join(root, "vendor/guillotine-mini/root_c.zig"), "utf8")

function extractFunctions(text, prefixPattern) {
  const re = new RegExp(`^[ \t]*${prefixPattern}\\s+(evm_[a-z0-9_]+)\\s*\\(`, "gm")
  const out = new Map()
  let match
  while ((match = re.exec(text)) !== null) {
    const name = match[1]
    let i = match.index + match[0].length
    let depth = 1
    let cur = ""
    const args = []
    while (i < text.length && depth > 0) {
      if (text[i] === "/" && text[i + 1] === "/") {
        const nl = text.indexOf("\n", i)
        i = nl === -1 ? text.length : nl + 1
        continue
      }
      const ch = text[i]
      if (ch === "(" || ch === "[") {
        depth++
        cur += ch
      } else if (ch === ")" || ch === "]") {
        depth--
        if (depth > 0) cur += ch
      } else if (ch === "," && depth === 1) {
        if (cur.trim().length > 0) args.push(cur.trim())
        cur = ""
      } else {
        cur += ch
      }
      i++
    }
    if (cur.trim().length > 0) args.push(cur.trim())
    out.set(name, args.length)
  }
  return out
}

const rustFns = extractFunctions(ffiText, "pub\\s+fn")
const zigFns = extractFunctions(zigText, "export\\s+fn")

if (rustFns.size === 0 || zigFns.size === 0) {
  console.error(`Failed to parse FFI declarations (rust=${rustFns.size}, zig=${zigFns.size})`)
  process.exit(1)
}

const mismatches = []
for (const [name, rsArity] of [...rustFns.entries()].sort((a, b) => a[0].localeCompare(b[0]))) {
  if (!zigFns.has(name)) {
    mismatches.push(`${name}: declared in ffi.rs (${rsArity} args) but missing from vendor/guillotine-mini/root_c.zig`)
  } else if (zigFns.get(name) !== rsArity) {
    mismatches.push(`${name}: arity mismatch (ffi.rs=${rsArity}, root_c.zig=${zigFns.get(name)})`)
  }
}

if (mismatches.length > 0) {
  console.error(`FFI ABI parity failed:\n  ${mismatches.join("\n  ")}`)
  process.exit(1)
}

console.log(`FFI ABI parity ok: ${rustFns.size} Rust extern symbols match vendor/guillotine-mini/root_c.zig (${zigFns.size} exports)`)
