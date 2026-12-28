import GuillotineRsFormal.Bounds
import GuillotineRsFormal.Stack
/-
  GuillotineRsFormal — Lean 4 Formal Specification for `evmts/guillotine-rs`

  Proves invariants of hand-written Lean models of the Rust <-> Zig C FFI
  boundary, with complete kernel-checked proofs and zero custom axioms.
  Nothing here is extracted from or mechanically linked to the Rust or Zig
  sources, so a green build does not verify the native implementation:
    1. Exact encode/decode round trips for FFI error-code, log-level, async-tag
       and hardfork wire values, gas-range conversion properties, and the
       surjective (not injective) REVM `SpecId` to native hardfork mapping
       (`src/native_keccak.rs`, `vendor/primitives/ffi/bn254_wrapper.rs`,
       `src/guillotine_mini/{ffi,evm,types}.rs`, `vendor/guillotine-mini/root_c.zig`).
    2. State isolation and cross-transaction non-interference of the modeled
       `evm_reset`, assuming the native function matches that model.
    3. EIP-2930 access-list flat C ABI buffer bounds & warm/cold gas invariants,
       and EIP-4844 blob-hash packing, lookup bounds, and post-reset clearing.
-/

namespace GuillotineRsFormal

/-! ## Section 1: FFI Error-Code, Status & Hardfork Bijections -/

/-- Native Keccak C ABI status codes (`src/native_keccak.rs`). -/
inductive KeccakStatus where
  | success
  | invalidInput
  | invalidOutputSize
  deriving DecidableEq, Repr

def KeccakStatus.toCode : KeccakStatus → Nat
  | .success => 0
  | .invalidInput => 1
  | .invalidOutputSize => 2

def KeccakStatus.fromCode? : Nat → Option KeccakStatus
  | 0 => some .success
  | 1 => some .invalidInput
  | 2 => some .invalidOutputSize
  | _ => none

theorem keccakStatus_left_inv (s : KeccakStatus) :
    KeccakStatus.fromCode? s.toCode = some s := by
  cases s <;> rfl

theorem keccakStatus_right_inv (n : Nat) (s : KeccakStatus)
    (h : KeccakStatus.fromCode? n = some s) : s.toCode = n := by
  match n with
  | 0 => cases h; rfl
  | 1 => cases h; rfl
  | 2 => cases h; rfl
  | n + 3 => simp [KeccakStatus.fromCode?] at h

theorem keccakStatus_code_lt (s : KeccakStatus) : s.toCode < 3 := by
  cases s <;> decide

theorem keccakStatus_injective {a b : KeccakStatus}
    (h : a.toCode = b.toCode) : a = b := by
  have ha := keccakStatus_left_inv a
  have hb := keccakStatus_left_inv b
  rw [h] at ha
  rw [ha] at hb
  exact Option.some.inj hb

/-- BN254/BLS C ABI result codes (`vendor/primitives/ffi/bn254_wrapper.rs`). -/
inductive Bn254Result where
  | success
  | invalidInput
  | invalidPoint
  | invalidScalar
  | computationFailed
  deriving DecidableEq, Repr

def Bn254Result.toCode : Bn254Result → Nat
  | .success => 0
  | .invalidInput => 1
  | .invalidPoint => 2
  | .invalidScalar => 3
  | .computationFailed => 4

def Bn254Result.fromCode? : Nat → Option Bn254Result
  | 0 => some .success
  | 1 => some .invalidInput
  | 2 => some .invalidPoint
  | 3 => some .invalidScalar
  | 4 => some .computationFailed
  | _ => none

theorem bn254Result_left_inv (r : Bn254Result) :
    Bn254Result.fromCode? r.toCode = some r := by
  cases r <;> rfl

theorem bn254Result_right_inv (n : Nat) (r : Bn254Result)
    (h : Bn254Result.fromCode? n = some r) : r.toCode = n := by
  match n with
  | 0 => cases h; rfl
  | 1 => cases h; rfl
  | 2 => cases h; rfl
  | 3 => cases h; rfl
  | 4 => cases h; rfl
  | n + 5 => simp [Bn254Result.fromCode?] at h

theorem bn254Result_injective {a b : Bn254Result}
    (h : a.toCode = b.toCode) : a = b := by
  have ha := bn254Result_left_inv a
  have hb := bn254Result_left_inv b
  rw [h] at ha
  rw [ha] at hb
  exact Option.some.inj hb

/-- Native `evm_create` log level enum (`root_c.zig:109, 127`). -/
inductive LogLevel where
  | silent
  | err
  | warn
  | info
  | debug
  deriving DecidableEq, Repr

def LogLevel.toU8 : LogLevel → Nat
  | .silent => 0
  | .err => 1
  | .warn => 2
  | .info => 3
  | .debug => 4

def LogLevel.fromU8? : Nat → Option LogLevel
  | 0 => some .silent
  | 1 => some .err
  | 2 => some .warn
  | 3 => some .info
  | 4 => some .debug
  | _ => Option.none

theorem logLevel_left_inv (l : LogLevel) :
    LogLevel.fromU8? l.toU8 = some l := by
  cases l <;> rfl

theorem logLevel_right_inv (n : Nat) (l : LogLevel)
    (h : LogLevel.fromU8? n = some l) : l.toU8 = n := by
  match n with
  | 0 => cases h; rfl
  | 1 => cases h; rfl
  | 2 => cases h; rfl
  | 3 => cases h; rfl
  | 4 => cases h; rfl
  | _ + 5 => simp [LogLevel.fromU8?] at h

theorem logLevel_out_of_range_rejected (n : Nat) (h : n ≥ 5) :
    LogLevel.fromU8? n = Option.none := by
  match n with
  | 0 | 1 | 2 | 3 | 4 => omega
  | _ + 5 => rfl

/-- `AsyncRequest.output_type` wire tags (`root_c.zig:724-777, 802`). -/
inductive AsyncOutputTag where
  | result
  | needStorage
  | needBalance
  | needCode
  | needNonce
  | readyToCommit
  | error
  deriving DecidableEq, Repr

def AsyncOutputTag.toByte : AsyncOutputTag → Nat
  | .result => 0
  | .needStorage => 1
  | .needBalance => 2
  | .needCode => 3
  | .needNonce => 4
  | .readyToCommit => 5
  | .error => 255

def AsyncOutputTag.fromByte? : Nat → Option AsyncOutputTag
  | 0 => some .result
  | 1 => some .needStorage
  | 2 => some .needBalance
  | 3 => some .needCode
  | 4 => some .needNonce
  | 5 => some .readyToCommit
  | 255 => some .error
  | _ => none

theorem asyncOutputTag_left_inv (t : AsyncOutputTag) :
    AsyncOutputTag.fromByte? t.toByte = some t := by
  cases t <;> rfl

theorem asyncOutputTag_right_inv (n : Nat) (t : AsyncOutputTag)
    (h : AsyncOutputTag.fromByte? n = some t) : t.toByte = n := by
  unfold AsyncOutputTag.fromByte? at h
  split at h <;> cases h <;> rfl

theorem asyncOutputTag_injective {a b : AsyncOutputTag}
    (h : a.toByte = b.toByte) : a = b := by
  have ha := asyncOutputTag_left_inv a
  have hb := asyncOutputTag_left_inv b
  rw [h] at ha
  rw [ha] at hb
  exact Option.some.inj hb

/-- Adapter execution outcome partition (`src/guillotine_mini/evm.rs:327-429`). -/
inductive AdapterOutcome where
  | dbError
  | ffiError
  | evmSuccess
  | evmRevert
  deriving DecidableEq, Repr

/-- Exact classification of `(execRet, hasResult, dbErr)` returned across FFI. -/
def classifyExecution (execRet hasResult dbErr : Bool) : AdapterOutcome :=
  if dbErr then
    .dbError
  else if !(execRet || hasResult) then
    .ffiError
  else if execRet then
    .evmSuccess
  else
    .evmRevert

theorem db_error_dominates (execRet hasResult : Bool) :
    classifyExecution execRet hasResult true = .dbError := by
  rfl

theorem revert_distinct_from_ffi_error :
    classifyExecution false true false = .evmRevert ∧
    classifyExecution false false false = .ffiError := by
  constructor <;> rfl

theorem success_requires_exec_true_and_no_db_err (execRet hasResult dbErr : Bool) :
    classifyExecution execRet hasResult dbErr = .evmSuccess ↔
      (execRet = true ∧ dbErr = false) := by
  cases execRet <;> cases hasResult <;> cases dbErr <;> decide

theorem revert_iff_exec_false_has_result_no_db_err (execRet hasResult dbErr : Bool) :
    classifyExecution execRet hasResult dbErr = .evmRevert ↔
      (execRet = false ∧ hasResult = true ∧ dbErr = false) := by
  cases execRet <;> cases hasResult <;> cases dbErr <;> decide

/-- `i64::MAX` gas limit boundary (`src/guillotine_mini/evm.rs:146-147`). -/
def i64MaxNat : Nat := 9223372036854775807

def gasLimitAccepted (g : Nat) : Bool := decide (g ≤ i64MaxNat)

/-- Clamping conversion matching `types::i64_to_u64_gas` (`src/guillotine_mini/types.rs:48-50`). -/
def i64ToU64Gas (g : Int) : Nat :=
  if g < 0 then 0 else g.toNat

theorem i64ToU64Gas_neg (g : Int) (h : g < 0) : i64ToU64Gas g = 0 := by
  simp [i64ToU64Gas, h]

theorem i64ToU64Gas_nonneg_roundtrip (n : Nat) :
    i64ToU64Gas (Int.ofNat n) = n := by
  simp [i64ToU64Gas]
  omega

theorem gasLimit_boundary_exact :
    gasLimitAccepted i64MaxNat = true ∧
    gasLimitAccepted (i64MaxNat + 1) = false := by
  decide

/-- 19 canonical native Zig hardforks supported by `guillotine-rs`. -/
inductive NativeHardfork where
  | frontier
  | homestead
  | dao
  | tangerineWhistle
  | spuriousDragon
  | byzantium
  | constantinople
  | petersburg
  | istanbul
  | muirGlacier
  | berlin
  | london
  | arrowGlacier
  | grayGlacier
  | merge
  | shanghai
  | cancun
  | prague
  | osaka
  deriving DecidableEq, Repr

def NativeHardfork.rank : NativeHardfork → Nat
  | .frontier => 0
  | .homestead => 1
  | .dao => 2
  | .tangerineWhistle => 3
  | .spuriousDragon => 4
  | .byzantium => 5
  | .constantinople => 6
  | .petersburg => 7
  | .istanbul => 8
  | .muirGlacier => 9
  | .berlin => 10
  | .london => 11
  | .arrowGlacier => 12
  | .grayGlacier => 13
  | .merge => 14
  | .shanghai => 15
  | .cancun => 16
  | .prague => 17
  | .osaka => 18

def NativeHardfork.wireName : NativeHardfork → String
  | .frontier => "Frontier"
  | .homestead => "Homestead"
  | .dao => "DAO"
  | .tangerineWhistle => "TangerineWhistle"
  | .spuriousDragon => "SpuriousDragon"
  | .byzantium => "Byzantium"
  | .constantinople => "Constantinople"
  | .petersburg => "Petersburg"
  | .istanbul => "Istanbul"
  | .muirGlacier => "MuirGlacier"
  | .berlin => "Berlin"
  | .london => "London"
  | .arrowGlacier => "ArrowGlacier"
  | .grayGlacier => "GrayGlacier"
  | .merge => "Merge"
  | .shanghai => "Shanghai"
  | .cancun => "Cancun"
  | .prague => "Prague"
  | .osaka => "Osaka"

def NativeHardfork.fromWireName? : String → Option NativeHardfork
  | "Frontier" => some .frontier
  | "Homestead" => some .homestead
  | "DAO" => some .dao
  | "TangerineWhistle" => some .tangerineWhistle
  | "SpuriousDragon" => some .spuriousDragon
  | "Byzantium" => some .byzantium
  | "Constantinople" => some .constantinople
  | "Petersburg" => some .petersburg
  | "Istanbul" => some .istanbul
  | "MuirGlacier" => some .muirGlacier
  | "Berlin" => some .berlin
  | "London" => some .london
  | "ArrowGlacier" => some .arrowGlacier
  | "GrayGlacier" => some .grayGlacier
  | "Merge" => some .merge
  | "Shanghai" => some .shanghai
  | "Cancun" => some .cancun
  | "Prague" => some .prague
  | "Osaka" => some .osaka
  | _ => none

theorem nativeHardfork_wireName_left_inv (h : NativeHardfork) :
    NativeHardfork.fromWireName? h.wireName = some h := by
  cases h <;> rfl

theorem nativeHardfork_wireName_right_inv (s : String) (f : NativeHardfork)
    (h : NativeHardfork.fromWireName? s = some f) : f.wireName = s := by
  unfold NativeHardfork.fromWireName? at h
  split at h <;> cases h <;> rfl

theorem nativeHardfork_wireName_injective {a b : NativeHardfork}
    (h : a.wireName = b.wireName) : a = b := by
  have ha := nativeHardfork_wireName_left_inv a
  have hb := nativeHardfork_wireName_left_inv b
  rw [h] at ha
  rw [ha] at hb
  exact Option.some.inj hb

/-- Supported REVM 30 `SpecId` variants (`src/guillotine_mini/evm.rs:105-126`). -/
inductive RevmSpecId where
  | frontier
  | frontierThawing
  | homestead
  | daoFork
  | tangerine
  | spuriousDragon
  | byzantium
  | constantinople
  | petersburg
  | istanbul
  | muirGlacier
  | berlin
  | london
  | arrowGlacier
  | grayGlacier
  | merge
  | shanghai
  | cancun
  | prague
  | osaka
  deriving DecidableEq, Repr

def mapSpecId : RevmSpecId → NativeHardfork
  | .frontier | .frontierThawing => .frontier
  | .homestead => .homestead
  | .daoFork => .dao
  | .tangerine => .tangerineWhistle
  | .spuriousDragon => .spuriousDragon
  | .byzantium => .byzantium
  | .constantinople => .constantinople
  | .petersburg => .petersburg
  | .istanbul => .istanbul
  | .muirGlacier => .muirGlacier
  | .berlin => .berlin
  | .london => .london
  | .arrowGlacier => .arrowGlacier
  | .grayGlacier => .grayGlacier
  | .merge => .merge
  | .shanghai => .shanghai
  | .cancun => .cancun
  | .prague => .prague
  | .osaka => .osaka

/-- Every native hardfork has a corresponding REVM `SpecId` (surjectivity). -/
theorem mapSpecId_surjective (nf : NativeHardfork) :
    ∃ s : RevmSpecId, mapSpecId s = nf := by
  cases nf
  · exact ⟨.frontier, rfl⟩
  · exact ⟨.homestead, rfl⟩
  · exact ⟨.daoFork, rfl⟩
  · exact ⟨.tangerine, rfl⟩
  · exact ⟨.spuriousDragon, rfl⟩
  · exact ⟨.byzantium, rfl⟩
  · exact ⟨.constantinople, rfl⟩
  · exact ⟨.petersburg, rfl⟩
  · exact ⟨.istanbul, rfl⟩
  · exact ⟨.muirGlacier, rfl⟩
  · exact ⟨.berlin, rfl⟩
  · exact ⟨.london, rfl⟩
  · exact ⟨.arrowGlacier, rfl⟩
  · exact ⟨.grayGlacier, rfl⟩
  · exact ⟨.merge, rfl⟩
  · exact ⟨.shanghai, rfl⟩
  · exact ⟨.cancun, rfl⟩
  · exact ⟨.prague, rfl⟩
  · exact ⟨.osaka, rfl⟩

/-- `FRONTIER` and `FRONTIER_THAWING` are the sole pair mapped to the same native fork. -/
theorem mapSpecId_collision_characterization (a b : RevmSpecId)
    (h : mapSpecId a = mapSpecId b) :
    a = b ∨ (a = .frontier ∧ b = .frontierThawing) ∨ (a = .frontierThawing ∧ b = .frontier) := by
  cases a <;> cases b <;> simp [mapSpecId] at h ⊢

/-! ## Section 2: `evm_reset` State-Isolation Invariants -/

/-- Native storage key `(address, slot)` in `vendor/guillotine-mini/root_c.zig`. -/
structure StorageKey where
  address : Nat
  slot : Nat
  deriving DecidableEq, Repr

/-- Abstract execution result stored on `ExecutionContext.result`. -/
structure NativeResult where
  success : Bool
  gasLeft : Nat
  output : List UInt8
  logCount : Nat
  deriving DecidableEq, Repr

/-- Abstract state model of Zig `ExecutionContext` + embedded `Evm` (`root_c.zig:94-172`). -/
structure ExecutionState where
  hardfork : NativeHardfork
  result : Option NativeResult
  accessListAddresses : List Nat
  accessListStorageKeys : List StorageKey
  blobVersionedHashes : Option (List Nat)
  storage : List (StorageKey × Nat)
  originalStorage : List (StorageKey × Nat)
  balances : List (Nat × Nat)
  nonces : List (Nat × Nat)
  code : List (Nat × List UInt8)
  gasRefund : Nat
  storageLoaderInstalled : Bool
  accountLoaderInstalled : Bool
  blockHashLoaderInstalled : Bool
  deriving DecidableEq, Repr

/-- Clean post-init / post-reset state for a given hardfork. -/
def freshState (hf : NativeHardfork) : ExecutionState :=
  { hardfork := hf
    result := none
    accessListAddresses := []
    accessListStorageKeys := []
    blobVersionedHashes := none
    storage := []
    originalStorage := []
    balances := []
    nonces := []
    code := []
    gasRefund := 0
    storageLoaderInstalled := false
    accountLoaderInstalled := false
    blockHashLoaderInstalled := false }

/-- Model of `export fn evm_reset(handle)` (`vendor/guillotine-mini/root_c.zig:153-172`).
    The clearing and isolation theorems below follow from this definition. That
    the native function behaves this way is an assumption, which must be tested
    against the native code. -/
def evmReset (s : ExecutionState) : ExecutionState :=
  freshState s.hardfork

theorem evmReset_preserves_hardfork (s : ExecutionState) :
    (evmReset s).hardfork = s.hardfork := rfl

theorem evmReset_clears_transient_buffers (s : ExecutionState) :
    (evmReset s).result = none ∧
    (evmReset s).accessListAddresses = [] ∧
    (evmReset s).accessListStorageKeys = [] ∧
    (evmReset s).blobVersionedHashes = none := by
  exact ⟨rfl, rfl, rfl, rfl⟩

theorem evmReset_clears_account_and_loader_state (s : ExecutionState) :
    (evmReset s).storage = [] ∧
    (evmReset s).originalStorage = [] ∧
    (evmReset s).balances = [] ∧
    (evmReset s).nonces = [] ∧
    (evmReset s).code = [] ∧
    (evmReset s).gasRefund = 0 ∧
    (evmReset s).storageLoaderInstalled = false ∧
    (evmReset s).accountLoaderInstalled = false ∧
    (evmReset s).blockHashLoaderInstalled = false := by
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩

theorem evmReset_idempotent (s : ExecutionState) :
    evmReset (evmReset s) = evmReset s := rfl

/--
  Cross-transaction non-interference (state isolation):
  Any two modeled states sharing the same hardfork collapse to the exact same
  clean state after `evm_reset`, so any deterministic execution step `exec`
  produces identical results regardless of prior transaction mutations.
-/
theorem evmReset_non_interference (s₁ s₂ : ExecutionState)
    (h : s₁.hardfork = s₂.hardfork) :
    evmReset s₁ = evmReset s₂ := by
  unfold evmReset
  rw [h]

theorem evmReset_tx_isolation {α : Type} (exec : ExecutionState → α)
    (s₁ s₂ : ExecutionState) (h : s₁.hardfork = s₂.hardfork) :
    exec (evmReset s₁) = exec (evmReset s₂) := by
  rw [evmReset_non_interference s₁ s₂ h]

/-- Reusing a handle for any finite history of hardfork-preserving steps
    cannot change the result of a deterministic observation after the next reset. -/
theorem evmReset_trace_isolation {α β : Type}
    (step : ExecutionState → α → ExecutionState)
    (preserves : ∀ state event, (step state event).hardfork = state.hardfork)
    (observe : ExecutionState → β) (s : ExecutionState) (history : List α) :
    observe (evmReset (history.foldl step s)) = observe (evmReset s) := by
  apply evmReset_tx_isolation
  induction history generalizing s with
  | nil => rfl
  | cons event tail ih =>
    exact (ih (step s event)).trans (preserves s event)

/-! ## Section 3: EIP-2930 Access-List & EIP-4844 Blob-Hash Bounds -/

/-- A single REVM `AccessListItem` (`address` + list of 32-byte `storage_keys`). -/
structure AccessListItem where
  address : Nat
  storageKeys : List Nat
  deriving DecidableEq, Repr

/-- Total number of `(address, slot)` pairs across an EIP-2930 access list. -/
def totalStorageKeys : List AccessListItem → Nat
  | [] => 0
  | item :: rest => item.storageKeys.length + totalStorageKeys rest

/-- Packed byte length of `addresses` passed to `evm_set_access_list_addresses`. -/
def packedAddrBytes (items : List AccessListItem) : Nat :=
  items.length * 20

/-- Packed byte length of `key_addresses` accumulated in `evm.rs:257-265`. -/
def packedKeyAddrBytes : List AccessListItem → Nat
  | [] => 0
  | item :: rest => item.storageKeys.length * 20 + packedKeyAddrBytes rest

/-- Packed byte length of `key_slots` accumulated in `evm.rs:258-265`. -/
def packedKeySlotBytes : List AccessListItem → Nat
  | [] => 0
  | item :: rest => item.storageKeys.length * 32 + packedKeySlotBytes rest

theorem packedKeyAddrBytes_eq (items : List AccessListItem) :
    packedKeyAddrBytes items = totalStorageKeys items * 20 := by
  induction items with
  | nil => rfl
  | cons item rest ih =>
    simp [packedKeyAddrBytes, totalStorageKeys, ih, Nat.add_mul]

theorem packedKeySlotBytes_eq (items : List AccessListItem) :
    packedKeySlotBytes items = totalStorageKeys items * 32 := by
  induction items with
  | nil => rfl
  | cons item rest ih =>
    simp [packedKeySlotBytes, totalStorageKeys, ih, Nat.add_mul]

/-- Exact recovery of `key_count = key_slots.len() / 32` (`src/guillotine_mini/evm.rs:274`). -/
theorem key_count_exact_division (items : List AccessListItem) :
    packedKeySlotBytes items / 32 = totalStorageKeys items ∧
    packedKeySlotBytes items % 32 = 0 := by
  rw [packedKeySlotBytes_eq]
  constructor
  · exact Nat.mul_div_cancel (totalStorageKeys items) (by decide : 0 < 32)
  · exact Nat.mul_mod_left (totalStorageKeys items) 32

/-- Every 20-byte slice `[i*20 .. (i+1)*20)` in `root_c.zig:326, 360` is in bounds. -/
theorem packed_addr_slice_in_bounds (count i : Nat) (hi : i < count) :
    (i + 1) * 20 ≤ count * 20 := by
  omega

/-- Every 32-byte slice `[i*32 .. (i+1)*32)` in `root_c.zig:366, 401` is in bounds. -/
theorem packed_word_slice_in_bounds (count i : Nat) (hi : i < count) :
    (i + 1) * 32 ≤ count * 32 := by
  omega

/-- EIP-2929 / EIP-2930 warm vs cold gas constants verified against REVM in `tests/e2e.rs`. -/
def coldSloadCost : Nat := 2100
def warmAccessCost : Nat := 100
def coldAccountAccessCost : Nat := 2600
def accessListAddressIntrinsic : Nat := 2400
def accessListStorageKeyIntrinsic : Nat := 1900

theorem eip2930_prewarm_savings :
    coldSloadCost - warmAccessCost = 2000 ∧
    coldAccountAccessCost - warmAccessCost = 2500 := by
  decide

/-- Transaction scope and immediate caller are distinct in a nested frame.
    An ordinary call supplies the parent address, a delegate call inherits CALLER. -/
structure FrameContext where
  origin : Nat
  caller : Nat

def descend (parent : FrameContext) (nextCaller : Option Nat) : FrameContext :=
  { parent with caller := nextCaller.getD parent.caller }

theorem nested_origin (sender : Nat) (path : List (Option Nat)) :
    (path.foldl descend ⟨sender, sender⟩).origin = sender := by
  suffices ∀ frame : FrameContext, (path.foldl descend frame).origin = frame.origin from
    this ⟨sender, sender⟩
  induction path with
  | nil =>
    intro frame
    rfl
  | cons next rest ih =>
    intro frame
    exact ih (descend frame next)

/-- Berlin and later. The remaining initial set includes precompiles,
    explicit access-list entries and, starting at Shanghai, coinbase. -/
def initialAccountCost (sender target : Nat) (others : List Nat) (addr : Nat) : Nat :=
  if addr ∈ sender :: target :: others then warmAccessCost else coldAccountAccessCost

theorem transaction_participants_warm (sender target : Nat) (others : List Nat) :
    initialAccountCost sender target others sender = 100 ∧
    initialAccountCost sender target others target = 100 := by
  simp [initialAccountCost, warmAccessCost]

theorem unrelated_zero_cold (sender target : Nat) (others : List Nat)
    (hs : 0 ≠ sender) (ht : 0 ≠ target) (ho : 0 ∉ others) :
    initialAccountCost sender target others 0 = 2600 := by
  simp [initialAccountCost, hs, ht, ho, coldAccountAccessCost]

/-- EIP-4844 Cancun activation predicate (`NativeHardfork.rank ≥ Cancun`). -/
def supportsEip4844 (hf : NativeHardfork) : Bool :=
  decide (hf.rank ≥ NativeHardfork.cancun.rank)

theorem eip4844_monotone (a b : NativeHardfork)
    (hle : a.rank ≤ b.rank) (ha : supportsEip4844 a = true) :
    supportsEip4844 b = true := by
  simp only [supportsEip4844, decide_eq_true_eq] at ha ⊢
  omega

theorem eip4844_shanghai_inactive_cancun_active :
    supportsEip4844 .shanghai = false ∧
    supportsEip4844 .cancun = true ∧
    supportsEip4844 .prague = true ∧
    supportsEip4844 .osaka = true := by
  decide

/-- Packed byte length of EIP-4844 blob hashes (`evm.rs:293-300`). -/
def packedBlobHashBytes (hashes : List Nat) : Nat := hashes.length * 32

theorem packedBlobHashBytes_div_exact (hashes : List Nat) :
    packedBlobHashBytes hashes / 32 = hashes.length ∧
    packedBlobHashBytes hashes % 32 = 0 := by
  unfold packedBlobHashBytes
  constructor
  · exact Nat.mul_div_cancel hashes.length (by decide : 0 < 32)
  · exact Nat.mul_mod_left hashes.length 32

/-- `BLOBHASH(idx)` opcode semantics (EIP-4844): returns hash if in bounds, else 0. -/
def blobHashAt (hashes : Option (List Nat)) (idx : Nat) : Nat :=
  match hashes with
  | none => 0
  | some hs =>
    match hs[idx]? with
    | some h => h
    | none => 0

theorem blobHashAt_oob_is_zero (hs : List Nat) (idx : Nat) (hoob : idx ≥ hs.length) :
    blobHashAt (some hs) idx = 0 := by
  have hnone : hs[idx]? = none := List.getElem?_eq_none (Nat.le_of_lt_succ (Nat.lt_succ_of_le hoob))
  simp [blobHashAt, hnone]

theorem blobHashAt_in_bounds (hs : List Nat) (idx : Nat) (h : idx < hs.length) :
    blobHashAt (some hs) idx = hs[idx] := by
  simp [blobHashAt, List.getElem?_eq_getElem h]

/-- A lookup whose complete word fits the packed buffer returns the indexed
    element. At the first incomplete word and beyond, the opcode returns zero. -/
theorem blobHashAt_packed_boundary (hs : List Nat) (idx : Nat) :
    (idx * 32 + 32 ≤ packedBlobHashBytes hs →
      ∃ h : idx < hs.length, blobHashAt (some hs) idx = hs[idx]) ∧
    (packedBlobHashBytes hs < idx * 32 + 32 → blobHashAt (some hs) idx = 0) := by
  have fits : idx * 32 + 32 ≤ packedBlobHashBytes hs ↔ idx < hs.length := by
    rw [← Nat.succ_mul, word_capacity _ _ _ (by decide), (packedBlobHashBytes_div_exact hs).1]
    exact Nat.succ_le_iff
  exact ⟨fun h => ⟨fits.mp h, blobHashAt_in_bounds hs idx (fits.mp h)⟩,
    fun h => blobHashAt_oob_is_zero hs idx (by omega)⟩

theorem blobHashAt_after_reset_is_zero (s : ExecutionState) (idx : Nat) :
    blobHashAt (evmReset s).blobVersionedHashes idx = 0 := by
  rfl

/-! ## CALL value arithmetic

Model the two account balances at entry to a top-level call, before executing
bytecode. The two observations coincide for a self-call. No fees are included.
-/

def transferValue (sender recipient value : Nat) (same : Bool) : Option (Nat × Nat) :=
  if sender < value then none
  else if same then some (sender, recipient)
  else if recipient + value < 2^256 then some (sender - value, recipient + value)
  else none

theorem transfer_insufficient (s r v : Nat) (same : Bool) (h : s < v) :
    transferValue s r v same = none := by
  simp [transferValue, h]

theorem transfer_self (s v : Nat) (h : v ≤ s) :
    transferValue s s v true = some (s, s) := by
  simp [transferValue, Nat.not_lt.mpr h]

theorem transfer_overflow (s r v : Nat) (h : 2^256 ≤ r + v) :
    transferValue s r v false = none := by
  simp [transferValue, Nat.not_lt.mpr h]

theorem transfer_conserves_balance (s r v a b : Nat) (same : Bool)
    (h : transferValue s r v same = some (a, b)) :
    a + b = s + r := by
  unfold transferValue at h
  split at h
  · contradiction
  split at h
  · simp at h
    omega
  split at h
  · simp at h
    omega
  · contradiction

theorem transfer_bounded (s r v a b : Nat) (hs : s < 2^256) (hr : r < 2^256)
    (same : Bool) (h : transferValue s r v same = some (a, b)) :
    a < 2^256 ∧ b < 2^256 := by
  unfold transferValue at h
  split at h
  · contradiction
  split at h
  · simp at h
    omega
  split at h
  · simp at h
    omega
  · contradiction

/-- Height guard used before the historical block lookup in handlers_block.zig. -/
def BlockhashAllowed (requested current : Nat) : Prop :=
  requested < current ∧ current - requested ≤ 256

theorem blockhashAllowed_iff_interval (r c : Nat) :
    BlockhashAllowed r c ↔ c - 256 ≤ r ∧ r < c := by
  unfold BlockhashAllowed; omega

/-- At genesis, no block is available. -/
theorem blockhash_at_genesis (r : Nat) : ¬ BlockhashAllowed r 0 := by
  unfold BlockhashAllowed; omega

/-- Block 0 is available exactly from heights 1 through 256. -/
theorem blockhash_of_genesis (c : Nat) :
    BlockhashAllowed 0 c ↔ 1 ≤ c ∧ c ≤ 256 := by
  unfold BlockhashAllowed; omega

/-- An allowed request converts to `u64` without truncation. -/
theorem blockhash_u64_sound (r : Nat) (c : UInt64)
    (h : BlockhashAllowed r c.toNat) : (UInt64.ofNat r).toNat = r := by
  have hc : c.toNat < 2 ^ 64 := c.toNat_lt
  unfold BlockhashAllowed at h
  exact Nat.mod_eq_of_lt (show r < 2 ^ 64 by omega)

/-- Model a word as bits in most-significant-first order. -/
def leadingZeroBits : List Bool → Nat
  | [] => 0
  | true :: _ => 0
  | false :: xs => leadingZeroBits xs + 1

theorem clz_bounded (xs : List Bool) :
    leadingZeroBits xs ≤ xs.length := by
  induction xs with
  | nil => simp [leadingZeroBits]
  | cons x xs ih =>
    cases x <;> simp [leadingZeroBits] <;> omega

/-- The first set bit fixes the count independently of all lower bits. -/
theorem clz_first_set (n : Nat) (tail : List Bool) :
    leadingZeroBits (List.replicate n false ++ true :: tail) = n := by
  induction n with
  | zero => simp [leadingZeroBits]
  | succ n ih => simp [List.replicate_succ, leadingZeroBits, ih]

theorem clz_zero_bits (n : Nat) : leadingZeroBits (List.replicate n false) = n := by
  induction n with
  | zero => simp [leadingZeroBits]
  | succ n ih => simp [List.replicate_succ, leadingZeroBits, ih]

/-- A funded self-transfer can skip both journal writes, including at the word limit. -/
theorem callcode_self_transfer (balance value : Nat) (funded : value ≤ balance)
    (bound : balance < 2^256) :
    balance - value + value = balance ∧ balance - value + value < 2^256 := by
  rw [Nat.sub_add_cancel funded]
  exact ⟨rfl, bound⟩

/-- Size and funding conditions for depositing all bytes, before the prefix check. -/
def acceptsRuntime (active : Bool) (size gas : Nat) : Prop :=
  (active = true → size ≤ 24576) ∧ size * 200 ≤ gas

theorem create_before_limit (size gas : Nat) :
    acceptsRuntime false size gas ↔ size ≤ gas / 200 := by
  simp [acceptsRuntime, Nat.le_div_iff_mul_le]

theorem create_after_limit (size gas : Nat) :
    acceptsRuntime true size gas ↔ size ≤ min 24576 (gas / 200) := by
  simp [acceptsRuntime, Nat.le_div_iff_mul_le, Nat.le_min]

/-- A successful constructor returns its deployed size and remaining gas.
    Model the deposit stage after a separate size check. -/
def depositResult (homestead london : Bool) (runtime : List UInt8) (gas : Nat) :
    Option (Nat × Nat) :=
  if london = true ∧ runtime.head? = some 239 then none
  else if gas < runtime.length * 200 then
    if homestead then none else some (0, gas)
  else some (runtime.length, gas - runtime.length * 200)

theorem frontier_keeps_gas (code : List UInt8) (gas : Nat) (h : gas < code.length * 200) :
    depositResult false false code gas = some (0, gas) := by
  simp [depositResult, h]

theorem homestead_rejects_unpaid (code : List UInt8) (gas : Nat) (h : gas < code.length * 200) :
    depositResult true false code gas = none := by
  simp [depositResult, h]

theorem london_rejects_reserved (rest : List UInt8) (gas : Nat) :
    depositResult true true (239 :: rest) gas = none := by
  simp [depositResult]

theorem empty_runtime_free (homestead london : Bool) (gas : Nat) :
    depositResult homestead london [] gas = some (0, gas) := by
  simp [depositResult]

/-- A surviving nonce write leaves the deployment flag alone. Only a
    surviving runtime deposit (which may be empty) changes the flag. -/
def deploymentSeen (seen : Bool) : List Bool → Bool
  | [] => seen
  | deposit :: tail => deploymentSeen (seen || deposit) tail

theorem deployment_iff_deposit (seen : Bool) (entries : List Bool) :
    deploymentSeen seen entries = true ↔ seen = true ∨ true ∈ entries := by
  induction entries generalizing seen with
  | nil => simp [deploymentSeen]
  | cons deposit tail ih =>
    cases deposit <;> simp [deploymentSeen, ih]

theorem rolled_back_deposits_ignored (live discarded : List Bool) :
    deploymentSeen false ((live ++ discarded).take live.length) = deploymentSeen false live := by
  simp

theorem deposit_cursor_in_bounds (cursor size : Nat) (nonzero : 0 < cursor)
    (bound : cursor ≤ size) : cursor - 1 < size := by
  omega

/-- Account existence for legacy CALL. A true entry records a successful
    touch. A failed call leaves no entry in the surviving journal. -/
def presentAfter (present : Bool) : List Bool → Bool
  | [] => present
  | touch :: rest => presentAfter (present || touch) rest

def legacyCharges (present : Bool) : List Bool → Nat
  | [] => 0
  | touch :: rest =>
    (if present then 0 else 25000) + legacyCharges (present || touch) rest

theorem no_charge_after_touch (rest : List Bool) :
    legacyCharges true rest = 0 := by
  induction rest with
  | nil => rfl
  | cons _ _ ih => simp [legacyCharges, ih]

theorem failed_then_successful_charge (failures : Nat) (rest : List Bool) :
    legacyCharges false (List.replicate failures false ++ (true :: rest)) =
      25000 * (failures + 1) := by
  induction failures with
  | zero => simp [legacyCharges, no_charge_after_touch]
  | succ n ih =>
    rw [List.replicate_succ, List.cons_append, legacyCharges]
    simp only [Bool.false_or, Bool.false_eq_true, ↓reduceIte, ih]
    omega

theorem rollback_preserves_presence (present : Bool) (kept discarded : List Bool) :
    presentAfter present ((kept ++ discarded).take kept.length) =
      presentAfter present kept := by
  simp

/-- Model the beneficiary surcharge separately from the opcode and cold access costs. -/
inductive DestructEra where
  | original
  | tangerine
  | spuriousOrLater

def beneficiaryCharge (era : DestructEra) (present empty : Bool) (sent : Nat) : Nat :=
  match era with
  | .original => 0
  | .tangerine => if present then 0 else 25000
  | .spuriousOrLater => if sent > 0 ∧ empty then 25000 else 0

theorem funded_beneficiary_no_surcharge (era : DestructEra) (sent : Nat) :
    beneficiaryCharge era true false sent = 0 := by
  cases era <;> simp [beneficiaryCharge]

theorem zero_value_missing_charge (era : DestructEra) :
    beneficiaryCharge era false true 0 = 25000 ↔ era = .tangerine := by
  cases era <;> simp [beneficiaryCharge]

theorem empty_existing_charge (era : DestructEra) (sent : Nat) :
    beneficiaryCharge era true true sent = 25000 ↔
      era = .spuriousOrLater ∧ sent > 0 := by
  cases era <;> simp [beneficiaryCharge]
  omega

/-- Successful payouts to a distinct beneficiary use its latest balance.
    Natural-number totals model transfers within the representable supply. -/
def payBeneficiary (stored : Nat) (loaded : Option Nat) (sent : Nat) : Nat :=
  loaded.getD stored + sent

theorem successive_beneficiary_payments (stored first second : Nat) :
    payBeneficiary stored (some (payBeneficiary stored none first)) second =
      stored + (first + second) := by
  simp [payBeneficiary, Nat.add_assoc]

/-- A committed balance write always installs a map entry. Finalization
    can remove it, whereas rollback removes the write from the journal. -/
def finalBalanceEntry (cancun created destroyed : Bool) (balance : Nat) : Option Nat :=
  if destroyed && (!cancun || created) then none else some balance

/-- An absent original account needs no tombstone in the commit delta. -/
def deletionDelta (present committed : Bool) (entry : Option Nat) : Bool :=
  present && committed && entry.isNone

theorem deletion_exact (present committed cancun created destroyed : Bool) (balance : Nat) :
    deletionDelta present committed (finalBalanceEntry cancun created destroyed balance) =
      (present && committed && destroyed && (!cancun || created)) := by
  cases destroyed <;> cases cancun <;> cases created <;>
    simp [deletionDelta, finalBalanceEntry]

theorem surviving_zero_preserves_account (present committed : Bool) :
    deletionDelta present committed (some 0) = false := by
  simp [deletionDelta]

theorem rollback_never_deletes (present : Bool) (entry : Option Nat) :
    deletionDelta present false entry = false := by
  simp [deletionDelta]

theorem cancun_retains_existing_code (balance : Nat) :
    finalBalanceEntry true false true balance = some balance := by
  simp [finalBalanceEntry]

/-- The C result query represents an unavailable completion by 256,
    outside the opcode range. A completed call has exactly one reason. -/
inductive Completion where
  | stop | returned | destruct
  deriving DecidableEq, Repr

def completionCode : Option Completion → Nat
  | none => 256
  | some .stop => 0
  | some .returned => 243
  | some .destruct => 255

def completionFromCode : Nat → Option Completion
  | 0 => some .stop
  | 243 => some .returned
  | 255 => some .destruct
  | _ => none

theorem completion_round_trip (c : Option Completion) :
    completionFromCode (completionCode c) = c := by
  cases c with
  | none => rfl
  | some reason => cases reason <;> rfl

theorem absent_completion_outside_byte (c : Option Completion) :
    completionCode c ≥ 256 ↔ c = none := by
  cases c with
  | none => decide
  | some reason => cases reason <;> decide

theorem completion_code_unique (a b : Option Completion) (h : completionCode a = completionCode b) :
    a = b := by
  have same := congrArg completionFromCode h
  simpa only [completion_round_trip] using same


/-- A source offset is clamped before it becomes a native slice index.
    The inner read uses the index relative to the resulting suffix. -/
def paddedIndex (size offset i : Nat) : Option Nat :=
  let start := min size offset
  if i < size - start then some (start + i) else none

theorem padded_index_matches_absolute (size offset i : Nat) :
    paddedIndex size offset i = (if offset + i < size then some (offset + i) else none) := by
  unfold paddedIndex
  dsimp
  split <;> split <;> first | rfl | omega | (congr 1; omega)

theorem past_end_always_padded (size offset i : Nat) (h : size ≤ offset) :
    paddedIndex size offset i = none := by
  rw [padded_index_matches_absolute]
  split
  · omega
  · rfl

theorem padded_index_in_bounds (size offset i index : Nat)
    (h : paddedIndex size offset i = some index) :
    index = offset + i ∧ index < size := by
  rw [padded_index_matches_absolute] at h
  split at h <;> simp_all

/-- A top-level constructor starts after spending the sender nonce. The
    native address derivation subtracts one again, even at the last legal nonce. -/
theorem create_nonce_round_trip (n : Nat) (h : n < 18446744073709551615) :
    n + 1 ≤ 18446744073709551615 ∧ n + 1 - 1 = n := by omega

/-- Model the sender and prefunded target during deployment. This covers
    only the initial endowment, with no fees or other transfers. -/
def createBalances (sender target value : Nat) (committed : Bool) : Nat × Nat :=
  if committed then (sender - value, target + value) else (sender, target)

theorem create_conserves_endowment (sender target value : Nat)
    (funded : value ≤ sender) (ok : Bool) :
    let balances := createBalances sender target value ok
    balances.1 + balances.2 = sender + target := by
  cases ok <;> simp [createBalances] <;> omega

/-- A failed constructor rolls back value while retaining the nonce spent
    before the constructor checkpoint. -/
theorem create_revert_keeps_nonce (sender target value nonce : Nat) :
    (nonce + 1, createBalances sender target value false) =
      (nonce + 1, (sender, target)) ∧ nonce < nonce + 1 := by
  exact ⟨rfl, Nat.lt_succ_self _⟩

/-- Total transaction gas includes the intrinsic charge. The capped
    refund is applied before the calldata floor. -/
def chargedGas (intrinsic execution refund floor : Nat) : Nat :=
  max (intrinsic + execution - refund) floor

theorem charged_gas_bounds (intrinsic execution refund floor limit : Nat)
    (budget : intrinsic + execution ≤ limit) (valid : floor ≤ limit) :
    floor ≤ chargedGas intrinsic execution refund floor ∧
    chargedGas intrinsic execution refund floor ≤ limit := by
  unfold chargedGas
  omega

theorem floor_masks_refund (intrinsic execution refund floor : Nat)
    (binds : intrinsic + execution ≤ floor + refund) :
    chargedGas intrinsic execution refund floor = floor := by
  unfold chargedGas
  omega

/-- Up-front gas splits into reimbursement, priority fee and base fee burn.
    Valid for both successful calls and reverts. -/
theorem fee_split (limit used base tip : Nat) (h : used ≤ limit) :
    (limit - used) * (base + tip) + used * base + used * tip =
      limit * (base + tip) := by
  rw [Nat.add_assoc, ← Nat.mul_add, ← Nat.add_mul, Nat.sub_add_cancel h]

theorem sender_net_fee (balance limit used price : Nat)
    (funded : limit * price ≤ balance) (h : used ≤ limit) :
    balance - limit * price + (limit - used) * price + used * price = balance := by
  rw [Nat.add_assoc, ← Nat.add_mul, Nat.sub_add_cancel h, Nat.sub_add_cancel funded]

/-- REVM 30 multiplies the blob units by the per-unit price with u128 saturation. -/
def blobCharge (count price : Nat) : Nat :=
  min (count * 131072 * price) (2^128 - 1)

theorem blob_budget_covers_prepayment (count cap price limit maxPrice effective : Nat)
    (execution : effective ≤ maxPrice) (blobs : price ≤ cap) :
    limit * effective + blobCharge count price ≤
      limit * maxPrice + blobCharge count cap := by
  apply Nat.add_le_add (Nat.mul_le_mul_left limit execution)
  have h := Nat.mul_le_mul_left (count * 131072) blobs
  unfold blobCharge
  omega

/-- Only the execution gas component has a tip and reimbursement. -/
theorem blob_fee_split (count price limit used base tip : Nat) (h : used ≤ limit) :
    (limit - used) * (base + tip) + used * base + used * tip + blobCharge count price =
      limit * (base + tip) + blobCharge count price := by
  rw [fee_split limit used base tip h]

/-- Sender balance after a revert, including the nonrefundable blob charge. -/
theorem reverted_blob_payment (balance limit used price count blobPrice : Nat)
    (funded : limit * price + blobCharge count blobPrice ≤ balance) (h : used ≤ limit) :
    balance - (limit * price + blobCharge count blobPrice) +
      (limit - used) * price + used * price + blobCharge count blobPrice = balance := by
  rw [Nat.add_assoc (balance - _) _ _, ← Nat.add_mul, Nat.sub_add_cancel h,
      Nat.add_assoc, Nat.sub_add_cancel funded]

/-- An exceptional exit spends the execution budget plus intrinsic gas. -/
theorem halt_full_charge (limit intrinsic price : Nat) (h : intrinsic ≤ limit) :
    ((limit - intrinsic) + intrinsic) * price = limit * price := by
  rw [Nat.sub_add_cancel h]

/-- A calldata floor cannot justify accepting a partial native spend. -/
theorem halt_partial_budget (limit intrinsic spent : Nat)
    (h : spent < limit - intrinsic) :
    0 < limit - (intrinsic + spent) := by
  omega

/-- For an instruction rejected by its fork guard, the interpreter tests
    the table cost before entering the handler. The native failure reports
    tag 7 for a shortfall and tag 6 for a disabled instruction. -/
def inactiveTag (remaining cost : Nat) : Nat :=
  if remaining < cost then 7 else 6

theorem inactive_after_prefix (budget spent cost : Nat) (h : spent ≤ budget) :
    (inactiveTag (budget - spent) cost = 7 ↔ budget < spent + cost) ∧
    (inactiveTag (budget - spent) cost = 6 ↔ spent + cost ≤ budget) := by
  unfold inactiveTag
  split <;> omega

theorem inactive_no_refund (budget spent cost : Nat) (h : spent ≤ budget) :
    (inactiveTag (budget - spent) cost = 6 ∨ inactiveTag (budget - spent) cost = 7) ∧
    spent + (budget - spent) = budget := by
  unfold inactiveTag
  split <;> omega

/-- A charge before expansion (base or copying), then expansion, then
    a possible final charge such as account access or contract creation.
    Zero indicates all three charges fit. -/
def chargeTag (budget pre expansion post : Nat) : Nat :=
  if budget < pre then 7
  else if budget - pre < expansion then 8
  else if budget - pre - expansion < post then 7
  else 0

theorem expansion_exact_interval (budget pre expansion post : Nat) :
    chargeTag budget pre expansion post = 8 ↔
      pre ≤ budget ∧ budget < pre + expansion := by
  unfold chargeTag
  split
  · omega
  · split
    · omega
    · split <;> omega

theorem charge_success_equivalent (budget pre expansion post : Nat) :
    chargeTag budget pre expansion post = 0 ↔ pre + expansion + post ≤ budget := by
  unfold chargeTag
  split
  · omega
  · split
    · omega
    · split <;> omega

theorem expansion_no_double_charge (budget pre expansion post : Nat)
    (ok : chargeTag budget pre expansion post = 0) :
    budget - pre - expansion - post + (pre + expansion + post) = budget := by
  have h := (charge_success_equivalent budget pre expansion post).mp ok
  omega

/-- SSTORE after stack validation, Istanbul and later. The stipend check
    precedes the ordinary charge even if the ordinary charge would fit. -/
def storeTag (budget cost : Nat) : Nat :=
  if budget ≤ 2300 then 9 else if budget < cost then 7 else 0

theorem sentry_after_prefix (budget spent cost : Nat) (h : spent ≤ budget) :
    (storeTag (budget - spent) cost = 9 ↔ budget ≤ spent + 2300) ∧
    (storeTag (budget - spent) cost = 0 ↔ spent + 2300 < budget ∧ spent + cost ≤ budget) := by
  unfold storeTag
  split
  · omega
  · split <;> omega

/-- MCOPY after the fork and stack checks. Tag 0 admits expansion
    or an empty copy. Tags 7 and 11 match the native halt codes. -/
def mcopyCost (len : Nat) : Nat :=
  3 + 3 * (len / 32 + if len % 32 = 0 then 0 else 1)

def mcopyTag (maxIndex len src dest budget : Nat) : Nat :=
  if maxIndex < len then 11
  else if budget < mcopyCost len then 7
  else if len = 0 then 0
  else if maxIndex < src ∨ maxIndex < dest then 11
  else 0

theorem mcopy_rounded_cost (len : Nat) :
    mcopyCost len = 3 + 3 * ((len + 31) / 32) := by
  unfold mcopyCost
  split <;> omega

theorem mcopy_cost_fits (len : Nat) (fits : len < 2^64) :
    mcopyCost len < 2^64 := by
  rw [mcopy_rounded_cost]
  omega

theorem mcopy_empty (maxIndex src dest budget : Nat) :
    mcopyTag maxIndex 0 src dest budget = if budget < 3 then 7 else 0 := by
  simp [mcopyTag, mcopyCost]

theorem mcopy_nonempty (maxIndex len src dest budget : Nat) (nonempty : 0 < len) :
    mcopyTag maxIndex len src dest budget = 0 ↔
      len ≤ maxIndex ∧ mcopyCost len ≤ budget ∧ max src dest ≤ maxIndex := by
  unfold mcopyTag
  repeat' first | split | omega

/-- CALLDATACOPY and CODECOPY pay a base of three. EXTCODECOPY
    pays zero here and charges account access after this stage.
    The source is deliberately unrestricted since reads are padded. -/
def paddedCopyCost (base len : Nat) : Nat :=
  base + 3 * (len / 32 + if len % 32 = 0 then 0 else 1)

def paddedCopyTag (maxIndex base len dest budget expansion : Nat) : Nat :=
  if maxIndex < len then 11
  else if budget < paddedCopyCost base len then 7
  else if len = 0 then 0
  else if maxIndex < dest then 11
  else if budget - paddedCopyCost base len < expansion then 8
  else 0

theorem padded_copy_cost_fits (base len : Nat) (small : base ≤ 3) (fits : len < 2^64) :
    paddedCopyCost base len < 2^64 := by
  have h := mcopy_cost_fits len fits
  unfold mcopyCost at h
  unfold paddedCopyCost
  omega

theorem padded_copy_empty (maxIndex base dest budget expansion : Nat) :
    paddedCopyTag maxIndex base 0 dest budget expansion =
      if budget < base then 7 else 0 := by
  simp [paddedCopyTag, paddedCopyCost]

theorem padded_copy_fee_first (maxIndex base len dest budget expansion : Nat) :
    paddedCopyTag maxIndex base len dest budget expansion = 7 ↔
      len ≤ maxIndex ∧ budget < paddedCopyCost base len := by
  unfold paddedCopyTag
  repeat' first | split | omega

theorem padded_copy_expansion (maxIndex base len dest budget expansion : Nat) :
    paddedCopyTag maxIndex base len dest budget expansion = 8 ↔
      0 < len ∧ len ≤ maxIndex ∧ dest ≤ maxIndex ∧
      paddedCopyCost base len ≤ budget ∧ budget < paddedCopyCost base len + expansion := by
  unfold paddedCopyTag
  repeat' first | split | omega

/-- RETURN and REVERT after activation and stack checks. Zero admits
    the selected completion. Tags 11 and 8 denote exceptional exits. -/
def outputRangeTag (maxIndex nativeLimit len off budget expansion : Nat) : Nat :=
  if maxIndex < len then 11
  else if len = 0 then 0
  else if maxIndex < off then 11
  else if budget < expansion ∨ nativeLimit < (off + len + 31) / 32 * 32 then 8
  else 0

theorem output_range_empty (maxIndex nativeLimit off budget expansion : Nat) :
    outputRangeTag maxIndex nativeLimit 0 off budget expansion = 0 := by
  simp [outputRangeTag]

theorem output_operand_failure (maxIndex nativeLimit len off budget expansion : Nat) :
    outputRangeTag maxIndex nativeLimit len off budget expansion = 11 ↔
      maxIndex < len ∨ (0 < len ∧ maxIndex < off) := by
  unfold outputRangeTag
  repeat' first | split | omega

theorem output_range_nonempty (maxIndex nativeLimit len off budget expansion : Nat)
    (nonempty : 0 < len) :
    outputRangeTag maxIndex nativeLimit len off budget expansion = 0 ↔
      len ≤ maxIndex ∧ off ≤ maxIndex ∧ expansion ≤ budget ∧
      (off + len + 31) / 32 * 32 ≤ nativeLimit := by
  unfold outputRangeTag
  repeat' first | split | omega

theorem output_read_fits (maxIndex nativeLimit len off budget expansion i : Nat)
    (ok : outputRangeTag maxIndex nativeLimit len off budget expansion = 0)
    (inside : i < len) :
    off + i < nativeLimit := by
  have h := (output_range_nonempty maxIndex nativeLimit len off budget expansion (by omega)).mp ok
  omega

/-- LOG0 through LOG4 after the static and two range stack checks.
    Pay for topics and bytes before checking the range. Zero permits
    reading the topics, which can still fail with stack underflow. -/
def logCharge (topics len : Nat) : Nat := 375 + 375 * topics + 8 * len

def logRangeTag (maxIndex nativeLimit topics len off budget expansion : Nat) : Nat :=
  if maxIndex < len then 11
  else if budget < logCharge topics len then 7
  else outputRangeTag maxIndex nativeLimit len off (budget - logCharge topics len) expansion

theorem log_empty_charge (maxIndex nativeLimit topics off budget expansion : Nat) :
    logRangeTag maxIndex nativeLimit topics 0 off budget expansion =
      if budget < 375 + 375 * topics then 7 else 0 := by
  simp [logRangeTag, logCharge, output_range_empty]

theorem log_basic_failure (maxIndex nativeLimit topics len off budget expansion : Nat) :
    logRangeTag maxIndex nativeLimit topics len off budget expansion = 7 ↔
      len ≤ maxIndex ∧ budget < logCharge topics len := by
  unfold logRangeTag outputRangeTag
  repeat' first | split | omega

theorem log_nonempty_budget (maxIndex nativeLimit topics len off budget expansion : Nat)
    (nonempty : 0 < len) :
    logRangeTag maxIndex nativeLimit topics len off budget expansion = 0 ↔
      len ≤ maxIndex ∧ off ≤ maxIndex ∧ logCharge topics len + expansion ≤ budget ∧
      (off + len + 31) / 32 * 32 ≤ nativeLimit := by
  unfold logRangeTag outputRangeTag
  repeat' first | split | omega

theorem log_read_fits (maxIndex nativeLimit topics len off budget expansion i : Nat)
    (ok : logRangeTag maxIndex nativeLimit topics len off budget expansion = 0)
    (inside : i < len) :
    off + i < nativeLimit := by
  have h := (log_nonempty_budget maxIndex nativeLimit topics len off budget expansion (by omega)).mp ok
  omega

/-- RETURNDATACOPY after activation and stack checks. The return buffer
    length fits a machine word. A zero tag admits the memory phase. -/
def returnCopyTag (maxIndex size src len dest budget cost : Nat) : Nat :=
  if maxIndex < len then 11
  else if size < src ∨ size - src < len then 10
  else if budget < cost then 7
  else if len = 0 then 0
  else if maxIndex < dest then 11
  else 0

theorem return_copy_bounds (maxIndex size src len dest budget cost : Nat) :
    returnCopyTag maxIndex size src len dest budget cost = 10 ↔
      len ≤ maxIndex ∧ size < src + len := by
  unfold returnCopyTag
  repeat' first | split | omega

theorem return_copy_empty (maxIndex size src dest budget : Nat) :
    returnCopyTag maxIndex size src 0 dest budget 3 =
      if size < src then 10 else if budget < 3 then 7 else 0 := by
  unfold returnCopyTag
  simp

theorem return_copy_admitted (maxIndex size src len dest budget cost : Nat) (fits : size ≤ maxIndex) :
    returnCopyTag maxIndex size src len dest budget cost = 0 ↔
      src + len ≤ size ∧ cost ≤ budget ∧ (len = 0 ∨ dest ≤ maxIndex) := by
  unfold returnCopyTag
  repeat' first | split | omega

theorem return_copy_each_read (maxIndex size src len dest budget cost i : Nat)
    (fits : size ≤ maxIndex)
    (ok : returnCopyTag maxIndex size src len dest budget cost = 0) (inside : i < len) :
    src + i < size ∧ src + i ≤ maxIndex := by
  have h := (return_copy_admitted maxIndex size src len dest budget cost fits).mp ok
  omega

/-- A successful constructor still has three ordered deposit checks.
    The height of the fork controls which checks are active. -/
def depositHaltTag (homestead spurious london : Bool) (runtime : List UInt8) (gas : Nat) : Nat :=
  if london = true ∧ runtime.head? = some 239 then 13
  else if spurious = true ∧ 24576 < runtime.length then 14
  else if homestead = true ∧ gas < runtime.length * 200 then 7
  else 0

theorem deposit_prefix_precedes_size_and_price (tail : List UInt8) (gas : Nat) :
    depositHaltTag true true true (239 :: tail) gas = 13 := by
  simp [depositHaltTag]

theorem deposit_size_precedes_price (code : List UInt8) (gas : Nat)
    (ok : code.head? ≠ some 239) (large : 24576 < code.length) :
    depositHaltTag true true true code gas = 14 := by
  simp [depositHaltTag, ok, large]

theorem deposit_unpaid_tag (code : List UInt8) (gas : Nat) :
    depositHaltTag true true true code gas = 7 ↔
      code.head? ≠ some 239 ∧ code.length ≤ 24576 ∧ gas < code.length * 200 := by
  unfold depositHaltTag
  simp only [true_and]
  repeat' first | split | omega | grind

theorem deposit_success_iff (homestead spurious london : Bool) (code : List UInt8) (gas : Nat) :
    depositHaltTag homestead spurious london code gas = 0 ↔
      (spurious = true → code.length ≤ 24576) ∧
      (depositResult homestead london code gas).isSome = true := by
  unfold depositHaltTag depositResult
  cases homestead <;> cases spurious <;> cases london <;> simp <;> split <;> simp_all <;> grind

/-- Sender validation after the basic account read. A missing result
    from a required lookup models a database error.
    Delegated denotes a canonical designation with a matching account hash.
    Malformed covers inconsistent marker fields or a mismatched hash. -/
inductive SenderCode where
  | empty | ordinary | delegated | malformed
  deriving DecidableEq

inductive SenderDecision where
  | database | rejectCode | nonce | unsupported | accept
  deriving DecidableEq

def resolveSender (inlineCode : Option SenderCode) (emptyHash : Bool)
    (lookup : Option SenderCode) : Option SenderCode :=
  match inlineCode with
  | some code => some code
  | none => if emptyHash then some .empty else lookup

def senderDecision (code : Option SenderCode) (emptyHash checkCode checkNonce : Bool)
    (tx state : Nat) : SenderDecision :=
  match code with
  | none => .database
  | some kind =>
    if checkCode = true ∧ kind = .ordinary then .rejectCode
    else if checkNonce = true ∧ tx ≠ state then .nonce
    else if (emptyHash = true ∧ kind = .empty) ∨
            (emptyHash = false ∧ kind = .delegated) then .accept
    else .unsupported

theorem sender_lookup_independence (inlineCode : Option SenderCode) (emptyHash : Bool)
    (a b : Option SenderCode) (skip : inlineCode ≠ none ∨ emptyHash = true) :
    resolveSender inlineCode emptyHash a = resolveSender inlineCode emptyHash b := by
  cases inlineCode <;> simp_all [resolveSender]

theorem sender_lookup_failure (checkCode checkNonce : Bool) (tx state : Nat) :
    senderDecision (resolveSender none false none) false checkCode checkNonce tx state = .database := by
  rfl

theorem sender_code_before_nonce (emptyHash checkNonce : Bool) (tx state : Nat) :
    senderDecision (some .ordinary) emptyHash true checkNonce tx state = .rejectCode := by
  simp [senderDecision]

theorem sender_admission (code : Option SenderCode) (emptyHash checkCode checkNonce : Bool)
    (tx state : Nat) :
    senderDecision code emptyHash checkCode checkNonce tx state = .accept ↔
      ((code = some .empty ∧ emptyHash = true) ∨
       (code = some .delegated ∧ emptyHash = false)) ∧
       (checkNonce = true → tx = state) := by
  cases code with
  | none => simp [senderDecision]
  | some kind =>
    cases kind <;> simp [senderDecision] <;> grind

theorem malformed_sender_never_admitted (emptyHash checkCode checkNonce : Bool) (tx state : Nat) :
    senderDecision (some .malformed) emptyHash checkCode checkNonce tx state ≠ .accept := by
  simp [Ne, sender_admission]

theorem designated_sender_nonce (checkCode : Bool) (tx state : Nat) (bad : tx ≠ state) :
    senderDecision (some .delegated) false checkCode true tx state = .nonce := by
  simp [senderDecision, bad]

/-- The settled nonce includes the transaction itself and any committed
    creations. Reverting the frame removes its extra increments. -/
def settleSenderNonce (before : Nat) (reported : Nat) : Nat :=
  max reported (before + 1)

theorem sender_keeps_child_nonces (before children : Nat) :
    settleSenderNonce before (before + 1 + children) = before + 1 + children := by
  simp [settleSenderNonce]

theorem sender_rollback_nonce (before : Nat) :
    settleSenderNonce before before = before + 1 := by
  simp [settleSenderNonce]

/-- A typed first-frame designation selects instructions once, while
    state changes continue to use the transaction destination. -/
inductive EntryCode where
  | legacy (bytes : List UInt8)
  | designation (source : Nat)
  deriving DecidableEq

structure InitialCall where
  stateAddress : Nat
  code : EntryCode
  warm : List Nat

def initialCall (db : Nat → EntryCode) (dst : Nat) (addresses : List Nat) : InitialCall :=
  match db dst with
  | .legacy bytes => ⟨dst, .legacy bytes, addresses⟩
  | .designation src =>
    ⟨dst, db src, if src ∈ addresses then addresses else addresses ++ [src]⟩

theorem initial_call_preserves_state_address (db : Nat → EntryCode) (dst : Nat) (a : List Nat) :
    (initialCall db dst a).stateAddress = dst := by
  unfold initialCall
  split <;> rfl

theorem initial_call_single_hop (db : Nat → EntryCode) (dst src : Nat) (a : List Nat)
    (h : db dst = .designation src) :
    (initialCall db dst a).code = db src := by
  simp [initialCall, h]

theorem initial_call_warm_exact (db : Nat → EntryCode) (dst src other : Nat) (a : List Nat)
    (h : db dst = .designation src) :
    other ∈ (initialCall db dst a).warm ↔ other ∈ a ∨ other = src := by
  by_cases hs : src ∈ a <;> simp [initialCall, h, hs] <;> grind

theorem initial_call_keeps_explicit_duplicates (db : Nat → EntryCode) (dst src : Nat)
    (a : List Nat) (h : db dst = .designation src) (listed : src ∈ a) :
    (initialCall db dst a).warm = a := by
  simp [initialCall, h, listed]

theorem initial_call_legacy (db : Nat → EntryCode) (dst : Nat) (bytes : List UInt8)
    (a : List Nat) (h : db dst = .legacy bytes) :
    initialCall db dst a = ⟨dst, .legacy bytes, a⟩ := by
  simp [initialCall, h]

/-- Identity charges for complete and partial 32-byte words. -/
def identityGas (n : Nat) : Nat := 15 + 3 * ((n + 31) / 32)

/-- Outer call outcome as the tag, remaining gas and returned bytes. -/
def identityOutcome (input : List UInt8) (budget : Nat) : Nat × Nat × List UInt8 :=
  if budget < identityGas input.length then (15, 0, [])
  else (0, budget - identityGas input.length, input)

theorem identity_word_step (n : Nat) :
    identityGas (n + 32) = identityGas n + 3 := by
  unfold identityGas
  omega

theorem identity_partial_word (n k : Nat) (lo : 0 < k) (hi : k ≤ 32) :
    identityGas (32 * n + k) = 18 + 3 * n := by
  unfold identityGas
  omega

theorem identity_halt_iff (input : List UInt8) (budget : Nat) :
    identityOutcome input budget = (15, 0, []) ↔ budget < identityGas input.length := by
  unfold identityOutcome
  split <;> simp_all

theorem identity_success_iff (input : List UInt8) (budget remaining : Nat) :
    identityOutcome input budget = (0, remaining, input) ↔
      budget = identityGas input.length + remaining := by
  unfold identityOutcome
  split <;> simp <;> omega

/-- Metering for opcode 0x20 after both stack reads, independent of the digest. -/
def hashCharge (len : Nat) : Nat := 30 + 6 * ((len + 31) / 32)

def hashRangeTag (maxIndex nativeLimit len off budget expansion : Nat) : Nat :=
  if maxIndex < len then 11
  else if budget < hashCharge len then 7
  else outputRangeTag maxIndex nativeLimit len off (budget - hashCharge len) expansion

theorem hash_rounding (len : Nat) :
    hashCharge len = 30 + 6 * (len / 32 + if len % 32 = 0 then 0 else 1) := by
  unfold hashCharge
  split <;> omega

theorem hash_charge_fits (len : Nat) (fits : len < 2^64) :
    hashCharge len < 2^63 := by
  unfold hashCharge
  omega

theorem hash_empty_charge (maxIndex nativeLimit off budget expansion : Nat) :
    hashRangeTag maxIndex nativeLimit 0 off budget expansion =
      if budget < 30 then 7 else 0 := by
  simp [hashRangeTag, hashCharge, output_range_empty]

theorem hash_basic_failure (maxIndex nativeLimit len off budget expansion : Nat) :
    hashRangeTag maxIndex nativeLimit len off budget expansion = 7 ↔
      len ≤ maxIndex ∧ budget < hashCharge len := by
  unfold hashRangeTag outputRangeTag
  repeat' first | split | omega

theorem hash_nonempty_budget (maxIndex nativeLimit len off budget expansion : Nat)
    (nonempty : 0 < len) :
    hashRangeTag maxIndex nativeLimit len off budget expansion = 0 ↔
      len ≤ maxIndex ∧ off ≤ maxIndex ∧ hashCharge len + expansion ≤ budget ∧
      (off + len + 31) / 32 * 32 ≤ nativeLimit := by
  unfold hashRangeTag outputRangeTag
  repeat' first | split | omega

theorem hash_read_fits (maxIndex nativeLimit len off budget expansion i : Nat)
    (ok : hashRangeTag maxIndex nativeLimit len off budget expansion = 0)
    (inside : i < len) :
    off + i < nativeLimit := by
  have h := (hash_nonempty_budget maxIndex nativeLimit len off budget expansion (by omega)).mp ok
  omega

/-- Initial range checks for CREATE and CREATE2. The salt and creation
    charges are considered only after a zero result from this stage. -/
def initRangeTag (shanghai : Bool) (maxIndex nativeLimit len off budget expansion : Nat) : Nat :=
  let fee := if shanghai then 2 * ((len + 31) / 32) else 0
  if maxIndex < len then 11
  else if shanghai = true ∧ 49152 < len then 16
  else if budget < fee then 7
  else outputRangeTag maxIndex nativeLimit len off (budget - fee) expansion

theorem init_range_empty (shanghai : Bool) (maxIndex nativeLimit off budget expansion : Nat) :
    initRangeTag shanghai maxIndex nativeLimit 0 off budget expansion = 0 := by
  cases shanghai <;> simp [initRangeTag, output_range_empty]

theorem init_range_before_shanghai (maxIndex nativeLimit len off budget expansion : Nat) :
    initRangeTag false maxIndex nativeLimit len off budget expansion =
      outputRangeTag maxIndex nativeLimit len off budget expansion := by
  simp [initRangeTag, outputRangeTag]
  omega

theorem init_size_halt_iff (maxIndex nativeLimit len off budget expansion : Nat) :
    initRangeTag true maxIndex nativeLimit len off budget expansion = 16 ↔
      49152 < len ∧ len ≤ maxIndex := by
  simp [initRangeTag, outputRangeTag]
  repeat' first | split | omega

theorem init_range_fee_bound (len : Nat) (allowed : len ≤ 49152) :
    2 * ((len + 31) / 32) ≤ 3072 := by omega

theorem init_paid_range (maxIndex nativeLimit len off budget expansion : Nat)
    (nonempty : 0 < len) :
    initRangeTag true maxIndex nativeLimit len off budget expansion = 0 ↔
      len ≤ maxIndex ∧ len ≤ 49152 ∧ off ≤ maxIndex ∧
      2 * ((len + 31) / 32) + expansion ≤ budget ∧
      (off + len + 31) / 32 * 32 ≤ nativeLimit := by
  simp [initRangeTag, outputRangeTag, Nat.ne_of_gt nonempty]
  repeat' first | split | omega

theorem init_read_fits (shanghai : Bool) (maxIndex nativeLimit len off budget expansion i : Nat)
    (ok : initRangeTag shanghai maxIndex nativeLimit len off budget expansion = 0)
    (inside : i < len) : off + i < nativeLimit := by
  cases shanghai with
  | false =>
    rw [init_range_before_shanghai] at ok
    exact output_read_fits maxIndex nativeLimit len off budget expansion i ok inside
  | true =>
    have h := (init_paid_range maxIndex nativeLimit len off budget expansion (by omega)).mp ok
    omega

/-- Call ranges are checked in execution order. The output charge is the
    incremental cost beyond the expanded input, not a second full bill. -/
def callRangeTag (idx limit il io ol oo gas inputCost outputCost : Nat) : Nat :=
  let first := outputRangeTag idx limit il io gas inputCost
  if first ≠ 0 then first
  else outputRangeTag idx limit ol oo (gas - (if il = 0 then 0 else inputCost)) outputCost

theorem call_input_fault_first (idx limit il io ol oo gas ic oc : Nat)
    (bad : outputRangeTag idx limit il io gas ic ≠ 0) :
    callRangeTag idx limit il io ol oo gas ic oc =
      outputRangeTag idx limit il io gas ic := by
  simp [callRangeTag, bad]

theorem call_empty_input_free (idx limit io ol oo gas ic oc : Nat) :
    callRangeTag idx limit 0 io ol oo gas ic oc =
      outputRangeTag idx limit ol oo gas oc := by
  simp [callRangeTag, output_range_empty]

theorem call_empty_output_free (idx limit il io oo gas ic oc : Nat) :
    callRangeTag idx limit il io 0 oo gas ic oc =
      outputRangeTag idx limit il io gas ic := by
  simp [callRangeTag, output_range_empty]
  exact Eq.symm

theorem call_nonempty_ranges (idx limit il io ol oo gas ic oc : Nat)
    (hi : 0 < il) (ho : 0 < ol) :
    callRangeTag idx limit il io ol oo gas ic oc = 0 ↔
      il ≤ idx ∧ io ≤ idx ∧ (io + il + 31) / 32 * 32 ≤ limit ∧
      ol ≤ idx ∧ oo ≤ idx ∧ (oo + ol + 31) / 32 * 32 ≤ limit ∧ ic + oc ≤ gas := by
  have input := output_range_nonempty idx limit il io gas ic hi
  have output := output_range_nonempty idx limit ol oo (gas - ic) oc ho
  simp only [callRangeTag, Nat.ne_of_gt hi, ite_false]
  split <;> omega

theorem call_expansion_charged_once (before input output : Nat)
    (grows : before ≤ input) :
    (input - before) + (max input output - input) = max input output - before := by
  omega

theorem call_copy_bounds (idx limit len off gas expansion returned i : Nat)
    (ok : outputRangeTag idx limit len off gas expansion = 0)
    (copy : i < min len returned) :
    i < returned ∧ off + i < limit :=
  ⟨by omega, output_read_fits idx limit len off gas expansion i ok (by omega)⟩

/-- Last contiguous precompile address by milestone: 0 Frontier, 1 Byzantium,
    2 Istanbul, 3 Cancun, 4 Prague and 5 Osaka. -/
def lastPrecompile (fork : Nat) : Nat :=
  if 4 ≤ fork then 17 else if fork = 3 then 10 else if fork = 2 then 9
  else if fork = 1 then 8 else 4

/-- The dispatcher and the initial warm set share this predicate. -/
def activePrecompile (fork addr : Nat) : Prop :=
  (1 ≤ addr ∧ addr ≤ lastPrecompile fork) ∨ (addr = 256 ∧ 5 ≤ fork)

theorem precompile_stays_active (f g addr : Nat) (h : f ≤ g)
    (active : activePrecompile f addr) : activePrecompile g addr := by
  unfold activePrecompile lastPrecompile at *
  split at active <;> split <;> (repeat' split at active) <;> (repeat' split) <;> omega

theorem p256_active_iff (fork : Nat) : activePrecompile fork 256 ↔ 5 ≤ fork := by
  unfold activePrecompile lastPrecompile
  (repeat' split) <;> omega

theorem no_precompile_in_gap (fork addr : Nat) (low : 17 < addr) (p256 : addr ≠ 256) :
    ¬ activePrecompile fork addr := by
  unfold activePrecompile lastPrecompile
  (repeat' split) <;> omega

/-- Before EIP-150 a call pays its fixed cost and its whole gas request. -/
def legacyCall (remaining cost request : Nat) : Option Nat :=
  if cost + request ≤ remaining then some (remaining - cost - request) else none

theorem legacy_call_exhausts_iff (remaining cost request : Nat) :
    legacyCall remaining cost request = none ↔ remaining < cost + request := by
  unfold legacyCall
  split <;> simp <;> omega

theorem legacy_call_conserves (remaining cost request rest : Nat)
    (h : legacyCall remaining cost request = some rest) :
    rest + cost + request = remaining := by
  unfold legacyCall at h
  split at h <;> simp at h
  omega

end GuillotineRsFormal
