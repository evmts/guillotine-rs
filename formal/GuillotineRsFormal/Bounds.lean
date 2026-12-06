namespace GuillotineRsFormal

/-- Every complete topic fits in the 128-byte buffer passed to evm_get_log. -/
theorem topic_end (i count : Nat) (hi : i < count) (hc : count ≤ 4) :
    i * 32 + 32 ≤ 128 := by omega

/-- Maximum signed slice length on a 64-bit Rust target, in hash words. -/
theorem hash_capacity (n : Nat) :
    n * 32 ≤ 9223372036854775807 ↔ n ≤ 288230376151711743 := by omega

end GuillotineRsFormal
