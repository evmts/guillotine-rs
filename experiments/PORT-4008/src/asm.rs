//! Tiny assembler for the hand-written workload contracts.
//!
//! Tokens: mnemonics, decimal or `0x` literals (shortest PUSH), `@label` (PUSH2) and
//! `label:` (JUMPDEST). `;` starts a comment.

use revm::primitives::{Bytes, U256};
use std::collections::HashMap;

const NAMES: &[(&str, u8)] = &[
    ("STOP", 0x00), ("ADD", 0x01), ("MUL", 0x02), ("SUB", 0x03), ("DIV", 0x04), ("SDIV", 0x05),
    ("MOD", 0x06), ("SMOD", 0x07), ("ADDMOD", 0x08), ("MULMOD", 0x09), ("EXP", 0x0a),
    ("SIGNEXTEND", 0x0b), ("LT", 0x10), ("GT", 0x11), ("SLT", 0x12), ("SGT", 0x13), ("EQ", 0x14),
    ("ISZERO", 0x15), ("AND", 0x16), ("OR", 0x17), ("XOR", 0x18), ("NOT", 0x19), ("BYTE", 0x1a),
    ("SHL", 0x1b), ("SHR", 0x1c), ("SAR", 0x1d), ("KECCAK256", 0x20), ("CALLER", 0x33),
    ("CALLDATALOAD", 0x35), ("CALLDATASIZE", 0x36), ("POP", 0x50), ("MLOAD", 0x51),
    ("MSTORE", 0x52), ("SLOAD", 0x54), ("SSTORE", 0x55), ("JUMP", 0x56), ("JUMPI", 0x57),
    ("GAS", 0x5a), ("LOG3", 0xa3), ("STATICCALL", 0xfa), ("RETURN", 0xf3), ("REVERT", 0xfd),
    ("INVALID", 0xfe),
];

pub fn assemble(source: &str) -> Bytes {
    let mut out: Vec<u8> = vec![];
    let mut labels = HashMap::new();
    let mut fixups = vec![];
    for token in source.lines().flat_map(|l| l.split(';').next().unwrap().split_whitespace()) {
        let numbered = |p: &str| token.strip_prefix(p).and_then(|n| n.parse::<u8>().ok());
        if let Some(name) = token.strip_suffix(':') {
            assert!(labels.insert(name, out.len()).is_none(), "duplicate label {name}");
            out.push(0x5b);
        } else if let Some(name) = token.strip_prefix('@') {
            out.push(0x61);
            fixups.push((out.len(), name));
            out.extend([0, 0]);
        } else if token.starts_with(|c: char| c.is_ascii_digit()) {
            let v: U256 = token.parse().unwrap_or_else(|_| panic!("bad literal {token}"));
            let bytes = v.to_be_bytes_trimmed_vec();
            out.push(0x5f + bytes.len() as u8);
            out.extend(bytes);
        } else if let Some(n) = numbered("DUP") {
            out.push(0x7f + n);
        } else if let Some(n) = numbered("SWAP") {
            out.push(0x8f + n);
        } else {
            let op = NAMES.iter().find(|(n, _)| *n == token);
            out.push(op.unwrap_or_else(|| panic!("unknown token {token}")).1);
        }
    }
    for (at, name) in fixups {
        let to = *labels.get(name).unwrap_or_else(|| panic!("no label {name}")) as u16;
        out[at..at + 2].copy_from_slice(&to.to_be_bytes());
    }
    out.into()
}
