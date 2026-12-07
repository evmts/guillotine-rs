#!/usr/bin/env python3
"""Compare every mirrored C struct's size, alignment and offsets against Rust."""
import pathlib
import re
import subprocess
import tempfile

root = pathlib.Path(__file__).resolve().parents[2]
raw = root / "src/full/raw.rs"
structs = re.findall(r"pub struct (\w+) \{(.*?)\n\}", raw.read_text(), re.S)
c = ['#include <stdio.h>', '#include <stddef.h>',
     f'#include "{root / "vendor/full-guillotine/guillotine.h"}"', 'int main(void) {']
rust = [f'#[path = "{raw}"] mod raw;', 'use raw::*;', 'fn main() {']
for name, body in structs:
    if name in ("EvmHandle", "BytecodeHandle"):
        continue
    c.append(f'printf("{name} %zu %zu", sizeof({name}), _Alignof({name}));')
    rust.append(f'print!("{name} {{}} {{}}", size_of::<{name}>(), align_of::<{name}>());')
    for field in re.findall(r"pub (\w+):", body):
        c.append(f'printf(" %zu", offsetof({name}, {field}));')
        rust.append(f'print!(" {{}}", std::mem::offset_of!({name}, {field}));')
    c.append('puts("");')
    rust.append('println!();')
c.append('}')
rust.append('}')
with tempfile.TemporaryDirectory(prefix="full-abi-") as directory:
    work = pathlib.Path(directory)
    (work / "check.c").write_text("\n".join(c))
    (work / "check.rs").write_text("\n".join(rust))
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", str(work / "check.c"), "-o", str(work / "c")], check=True)
    subprocess.run(["rustc", "--edition=2021", "-A", "dead_code", str(work / "check.rs"), "-o", str(work / "rust")], check=True)
    expected = subprocess.check_output([str(work / "c")])
    actual = subprocess.check_output([str(work / "rust")])
    if actual != expected:
        raise SystemExit(f"ABI mismatch\nC:\n{expected.decode()}Rust:\n{actual.decode()}")
    print(f"Full ABI layouts match: {len(structs) - 2} structs, all field offsets.")
