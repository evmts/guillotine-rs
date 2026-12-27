namespace GuillotineRsFormal

/-- Every complete topic fits in the 128-byte buffer passed to evm_get_log. -/
theorem topic_end (i count : Nat) (hi : i < count) (hc : count ≤ 4) :
    i * 32 + 32 ≤ 128 := by omega

/-- The last complete word ends within the byte limit exactly when the
    word count fits the quotient, including a partial final word of slack. -/
theorem word_capacity (limit width n : Nat) (hw : 0 < width) :
    n * width ≤ limit ↔ n ≤ limit / width :=
  (Nat.le_div_iff_mul_le hw).symm

/-- Maximum signed slice length on a 64-bit Rust target, in hash words. -/
theorem hash_capacity (n : Nat) :
    n * 32 ≤ 9223372036854775807 ↔ n ≤ 288230376151711743 :=
  word_capacity 9223372036854775807 32 n (by decide)

end GuillotineRsFormal
