# FFI review

Keep audit and pins passing. Review each changed Rust lifetime contract in
MEMORY.md and compare each changed source span with its SMT counterexample
query before updating a digest. Run bash scripts/verify-models.sh.
