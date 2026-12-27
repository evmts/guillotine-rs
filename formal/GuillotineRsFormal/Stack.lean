namespace GuillotineRsFormal.Stack

/-! The adapter returns stack results through memory. Model the words in
    bottom-first order, as in the bytecode generator in tests/properties.rs.
    Depth is the opcode suffix, so DUP1 reads the top and SWAP1 exchanges
    it with the preceding word. A rejected instruction has no result. -/

def dup (n : Nat) (xs : Array α) : Option (Array α) :=
  if h : 1 ≤ n ∧ n ≤ 16 ∧ n ≤ xs.size ∧ xs.size < 1024 then
    some (xs.push xs[xs.size - n])
  else none

def swap (n : Nat) (xs : Array α) : Option (Array α) :=
  if h : 1 ≤ n ∧ n ≤ 16 ∧ n < xs.size ∧ xs.size ≤ 1024 then
    some (xs.swap (xs.size - 1) (xs.size - 1 - n) (by omega) (by omega))
  else none

theorem dup_rejected (n : Nat) (xs : Array α) :
    dup n xs = none ↔ n = 0 ∨ 16 < n ∨ xs.size < n ∨ 1024 ≤ xs.size := by
  unfold dup
  split <;> simp <;> omega

theorem swap_rejected (n : Nat) (xs : Array α) :
    swap n xs = none ↔ n = 0 ∨ 16 < n ∨ xs.size ≤ n ∨ 1024 < xs.size := by
  unfold swap
  split <;> simp <;> omega

theorem dup_read (n i : Nat) (xs ys : Array α) (ok : dup n xs = some ys) :
    ys[i]? = if i = xs.size then xs[xs.size - n]? else xs[i]? := by
  unfold dup at ok
  split at ok
  · cases ok
    rw [Array.getElem?_push, getElem?_pos xs (xs.size - n) (by omega)]
  · contradiction

theorem pop_dup (n : Nat) (xs : Array α)
    (h : 1 ≤ n ∧ n ≤ 16 ∧ n ≤ xs.size ∧ xs.size < 1024) :
    (dup n xs).map Array.pop = some xs := by
  rw [dup, dite_eq_left h, Option.map_some, Array.pop_push]

theorem swap_twice (n : Nat) (xs : Array α)
    (h : 1 ≤ n ∧ n ≤ 16 ∧ n < xs.size ∧ xs.size ≤ 1024) :
    (swap n xs).bind (swap n) = some xs := by
  rw [swap, dite_eq_left h, Option.bind_some, swap]
  simp only [Array.size_swap, dite_eq_left h, Array.swap_swap]

/-- Every returned slot, including out-of-range lookups, agrees with the
    input except for the top word and the selected word. -/
theorem swap_read (n i : Nat) (xs ys : Array α) (ok : swap n xs = some ys) :
    ys[i]? = if xs.size - 1 - n = i then xs[xs.size - 1]?
      else if xs.size - 1 = i then xs[xs.size - 1 - n]? else xs[i]? := by
  unfold swap at ok
  split at ok
  · cases ok
    rw [Array.getElem?_swap, getElem?_pos xs (xs.size - 1) (by omega),
      getElem?_pos xs (xs.size - 1 - n) (by omega)]
  · contradiction

end GuillotineRsFormal.Stack
