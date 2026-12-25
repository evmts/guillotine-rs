#!/usr/bin/env bash
# Plant one arithmetic fault in a copy of the native engine, then ask each check about it.
#   engine_mutant.sh EMPTY_DIR
# Needs ZIG, SOLC_DIR, z3 for Python, and lake on PATH.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd -P)
root=$(cd "$here/../.." && pwd -P)
copy=$(cd "$1" && pwd -P)
tar -C "$root" --exclude=target --exclude=.lake -cf - . | tar -C "$copy" -xf -
python3 - "$copy/vendor/guillotine-mini/instructions/handlers_bitwise.zig" <<'P'
import pathlib, sys
path = pathlib.Path(sys.argv[1])
text = path.read_text()
right = "@as(u256, @bitCast(@as(i256, -1)))"
assert text.count(right) == 1
path.write_text(text.replace(right, "@as(u256, 1)"))
P
unset ALLINPUTS_REPLAY
export CARGO_TARGET_DIR="${MUTANT_TARGET_DIR:-$copy/target}"
check() {
  local name=$1; shift
  if "$@"; then echo "$name: PASSES, fault not noticed"; else echo "$name: FAILS, fault noticed"; fi
}
cd "$copy"
# Everything must build first, so that a FAILS below can only come from a check.
cargo test --locked --no-run
cargo build --release --manifest-path experiments/PORT-4071/replay/Cargo.toml
check "lake --dir formal build" lake --dir formal build
check "cargo test --locked" cargo test --locked --no-fail-fast
export ALLINPUTS_REPLAY="$CARGO_TARGET_DIR/release/allinputs-replay"
cd experiments/PORT-4071
check "conformance of the symbolic semantics" python3 -m unittest test_allinputs.Conformance.test_operators_on_edges
