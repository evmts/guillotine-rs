//! Owned C ABI v4 handles and buffers. Native state is independent of mini.
//!
//! Requires a matching `libguillotine_ffi` (Guillotine commit 53dcb8f5).
//! Handles deliberately are neither Send nor Sync: host callbacks may borrow a DB.
#[path = "full/raw.rs"]
pub mod raw;
pub use raw::{
    AuthorizationFFI as Authorization, BlockInfoFFI as BlockInfo, GuillotineJitStats as JitStats,
};
use std::{ffi::CStr, marker::PhantomData, ptr::NonNull, rc::Rc, sync::Once};

/// An error copied before the native thread-local buffer can change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
fn error() -> Error {
    // SAFETY: library provides a thread-local nul-terminated string.
    Error(
        unsafe { CStr::from_ptr(raw::guillotine_get_last_error()) }
            .to_string_lossy()
            .into_owned(),
    )
}
fn check(ok: bool) -> Result<(), Error> {
    if ok {
        Ok(())
    } else {
        Err(error())
    }
}
fn init() {
    static INIT: Once = Once::new();
    INIT.call_once(|| unsafe { raw::guillotine_init() });
}

/// Select the dispatch tiers of an in-memory Osaka handle.
#[derive(Clone, Copy, Debug)]
pub enum TierMode {
    Tier0,
    Tier1,
    Jit,
}
/// Native tier settings.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub tier: TierMode,
    pub hot_threshold: u32,
    pub fusion: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            tier: TierMode::Tier0,
            hot_threshold: 2,
            fusion: true,
        }
    }
}
impl Options {
    fn raw(self) -> raw::GuillotineExecutionOptions {
        raw::GuillotineExecutionOptions {
            struct_size: std::mem::size_of::<raw::GuillotineExecutionOptions>() as u32,
            enable_cold_tier0: matches!(self.tier, TierMode::Tier0),
            enable_jit: matches!(self.tier, TierMode::Jit),
            enable_fusion: self.fusion,
            jit_hot_threshold: self.hot_threshold,
            cold_tier0_osr_gas: 50_000,
        }
    }
}
impl Default for BlockInfo {
    fn default() -> Self {
        Self {
            number: 0,
            timestamp: 0,
            gas_limit: 30_000_000,
            coinbase: [0; 20],
            base_fee: 0,
            chain_id: 1,
            difficulty: 0,
            prev_randao: [0; 32],
        }
    }
}
/// Transaction inputs; borrowed buffers are used only during execution.
#[derive(Clone, Debug)]
pub struct Transaction<'a> {
    pub tx_type: u8,
    pub from: [u8; 20],
    pub to: Option<[u8; 20]>,
    pub nonce: Option<u64>,
    pub gas_limit: u64,
    pub value: [u8; 32],
    pub gas_price: [u8; 32],
    pub max_fee: Option<[u8; 32]>,
    pub priority_fee: [u8; 32],
    pub input: &'a [u8],
    pub disable_balance_check: bool,
}
impl Default for Transaction<'_> {
    fn default() -> Self {
        Self {
            tx_type: 0,
            from: [0; 20],
            to: Some([0; 20]),
            nonce: None,
            gas_limit: 100_000,
            value: [0; 32],
            gas_price: [0; 32],
            max_fee: None,
            priority_fee: [0; 32],
            input: &[],
            disable_balance_check: false,
        }
    }
}
impl Transaction<'_> {
    fn raw(&self) -> raw::TxParamsFFI {
        raw::TxParamsFFI {
            tx_type: self.tx_type,
            from: self.from,
            to: self.to.unwrap_or_default(),
            has_to: self.to.is_some(),
            nonce: self.nonce.unwrap_or_default(),
            has_nonce: self.nonce.is_some(),
            gas_limit: self.gas_limit,
            value: self.value,
            gas_price: self.gas_price,
            max_fee_per_gas: self.max_fee.unwrap_or_default(),
            has_max_fee: self.max_fee.is_some(),
            max_priority_fee_per_gas: self.priority_fee,
            input: self.input.as_ptr(),
            input_len: self.input.len(),
            disable_balance_check: self.disable_balance_check,
        }
    }
}
/// CALL variants, including init-code CREATE and salted CREATE2.
#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub enum CallKind {
    Call,
    CallCode,
    DelegateCall,
    StaticCall,
    Create,
    Create2,
}
/// A borrowed call request.
pub struct Call<'a> {
    pub caller: [u8; 20],
    pub to: [u8; 20],
    pub value: [u8; 32],
    pub input: &'a [u8],
    pub gas: u64,
    pub kind: CallKind,
    pub salt: [u8; 32],
}
/// Owned native execution result. Accessors never expose native ownership.
pub struct Outcome(NonNull<raw::EvmResult>);
impl Outcome {
    pub fn success(&self) -> bool {
        self.raw().success
    }
    pub fn gas_left(&self) -> u64 {
        self.raw().gas_left
    }
    pub fn output(&self) -> &[u8] {
        unsafe { slice(self.raw().output, self.raw().output_len) }
    }
    pub fn error_message(&self) -> String {
        unsafe { CStr::from_ptr(self.raw().error_message) }
            .to_string_lossy()
            .into_owned()
    }
    pub fn created_address(&self) -> Option<[u8; 20]> {
        self.raw()
            .has_created_address
            .then_some(self.raw().created_address)
    }
    pub fn trace_json(&self) -> &[u8] {
        unsafe { slice(self.raw().trace_json, self.raw().trace_json_len) }
    }
    pub fn logs(&self) -> Vec<revm::primitives::Log> {
        unsafe { slice(self.raw().logs, self.raw().logs_len) }
            .iter()
            .map(|l| {
                revm::primitives::Log::new_unchecked(
                    l.address.into(),
                    unsafe { slice(l.topics, l.topics_len) }
                        .iter()
                        .copied()
                        .map(Into::into)
                        .collect(),
                    unsafe { slice(l.data, l.data_len) }.to_vec().into(),
                )
            })
            .collect()
    }
    pub fn accessed_addresses(&self) -> &[[u8; 20]] {
        unsafe {
            slice(
                self.raw().accessed_addresses,
                self.raw().accessed_addresses_len,
            )
        }
    }
    pub fn accessed_storage(&self) -> &[raw::StorageAccessRecord] {
        unsafe { slice(self.raw().accessed_storage, self.raw().accessed_storage_len) }
    }
    pub fn selfdestructs(&self) -> &[raw::SelfDestructRecord] {
        unsafe { slice(self.raw().selfdestructs, self.raw().selfdestructs_len) }
    }
    fn raw(&self) -> &raw::EvmResult {
        unsafe { self.0.as_ref() }
    }
}
impl Drop for Outcome {
    fn drop(&mut self) {
        unsafe { raw::guillotine_free_result(self.0.as_ptr()) }
    }
}
// Zero-sized arrays may carry C placeholder pointers, which need not be aligned.
unsafe fn slice<'a, T>(p: *const T, len: usize) -> &'a [T] {
    if len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(p, len) }
    }
}

/// Owned handle. Host constructors are unsafe because callbacks outlive creation.
pub struct Evm {
    handle: NonNull<raw::EvmHandle>,
    _local: PhantomData<Rc<()>>,
}
impl Evm {
    pub fn new(block: &BlockInfo, options: Options) -> Result<Self, Error> {
        init();
        Self::from_ptr(unsafe { raw::guillotine_evm_create_with_options(block, &options.raw()) })
    }
    /// # Safety
    /// The callbacks and context must remain valid until this handle is dropped.
    /// Callbacks must not unwind, re-enter the handle, or alias mutable DB access.
    pub unsafe fn with_host(
        block: &BlockInfo,
        vtable: &raw::GuillotineHostVTable,
        ctx: *mut std::ffi::c_void,
    ) -> Result<Self, Error> {
        init();
        Self::from_ptr(unsafe { raw::guillotine_evm_create_with_host(block, vtable, ctx) })
    }
    fn from_ptr(p: *mut raw::EvmHandle) -> Result<Self, Error> {
        Ok(Self {
            handle: NonNull::new(p).ok_or_else(error)?,
            _local: PhantomData,
        })
    }
    pub fn jit_supported() -> bool {
        unsafe { raw::guillotine_jit_supported() }
    }
    pub fn jit_stats(&self) -> Result<JitStats, Error> {
        let mut stats = JitStats {
            native_frames: 0,
            interpreted_frames: 0,
            unhashed_frames: 0,
            compile_failures: 0,
        };
        check(unsafe { raw::guillotine_get_jit_stats(self.handle.as_ptr(), &mut stats) })?;
        Ok(stats)
    }
    pub fn execute_tx(&mut self, tx: &Transaction<'_>) -> Result<Outcome, Error> {
        NonNull::new(unsafe { raw::guillotine_execute_tx(self.handle.as_ptr(), &tx.raw()) })
            .map(Outcome)
            .ok_or_else(error)
    }
    pub fn call(&mut self, c: &Call<'_>) -> Result<Outcome, Error> {
        let params = raw::CallParams {
            caller: c.caller,
            to: c.to,
            value: c.value,
            input: c.input.as_ptr(),
            input_len: c.input.len(),
            gas: c.gas,
            call_type: c.kind as u8,
            salt: c.salt,
        };
        NonNull::new(unsafe { raw::guillotine_call(self.handle.as_ptr(), &params) })
            .map(Outcome)
            .ok_or_else(error)
    }
    pub fn set_balance(&mut self, address: [u8; 20], balance: [u8; 32]) -> Result<(), Error> {
        check(unsafe {
            raw::guillotine_set_balance(self.handle.as_ptr(), address.as_ptr(), balance.as_ptr())
        })
    }
    pub fn set_nonce(&mut self, address: [u8; 20], nonce: u64) -> Result<(), Error> {
        check(unsafe { raw::guillotine_set_nonce(self.handle.as_ptr(), address.as_ptr(), nonce) })
    }
    pub fn set_code(&mut self, address: [u8; 20], code: &[u8]) -> Result<(), Error> {
        check(unsafe {
            raw::guillotine_set_code(
                self.handle.as_ptr(),
                address.as_ptr(),
                code.as_ptr(),
                code.len(),
            )
        })
    }
    pub fn set_storage(
        &mut self,
        address: [u8; 20],
        key: [u8; 32],
        value: [u8; 32],
    ) -> Result<(), Error> {
        check(unsafe {
            raw::guillotine_set_storage(
                self.handle.as_ptr(),
                address.as_ptr(),
                key.as_ptr(),
                value.as_ptr(),
            )
        })
    }
    pub fn balance(&self, address: [u8; 20]) -> Result<[u8; 32], Error> {
        let mut out = [0; 32];
        check(unsafe {
            raw::guillotine_get_balance(self.handle.as_ptr(), address.as_ptr(), out.as_mut_ptr())
        })?;
        Ok(out)
    }
    pub fn nonce(&self, address: [u8; 20]) -> Result<u64, Error> {
        let mut out = 0;
        check(unsafe {
            raw::guillotine_get_nonce(self.handle.as_ptr(), address.as_ptr(), &mut out)
        })?;
        Ok(out)
    }
    pub fn storage(&self, address: [u8; 20], key: [u8; 32]) -> Result<[u8; 32], Error> {
        let mut out = [0; 32];
        check(unsafe {
            raw::guillotine_get_storage(
                self.handle.as_ptr(),
                address.as_ptr(),
                key.as_ptr(),
                out.as_mut_ptr(),
            )
        })?;
        Ok(out)
    }
    pub fn code(&self, address: [u8; 20]) -> Result<Vec<u8>, Error> {
        let mut p = std::ptr::null_mut();
        let mut len = 0;
        check(unsafe {
            raw::guillotine_get_code(self.handle.as_ptr(), address.as_ptr(), &mut p, &mut len)
        })?;
        let out = unsafe { slice(p, len) }.to_vec();
        unsafe { raw::guillotine_free_code(p, len) };
        Ok(out)
    }
    pub fn set_access_list(&mut self, list: &[([u8; 20], Vec<[u8; 32]>)]) -> Result<(), Error> {
        let entries: Vec<_> = list
            .iter()
            .map(|(address, keys)| raw::AccessListEntryFFI {
                address: *address,
                storage_keys: keys.as_ptr(),
                storage_keys_len: keys.len(),
            })
            .collect();
        check(unsafe {
            raw::guillotine_set_access_list(self.handle.as_ptr(), entries.as_ptr(), entries.len())
        })
    }
    pub fn set_authorization_list(&mut self, list: &[Authorization]) -> Result<(), Error> {
        check(unsafe {
            raw::guillotine_set_authorization_list(self.handle.as_ptr(), list.as_ptr(), list.len())
        })
    }
    pub fn set_blob_hashes(&mut self, hashes: &[[u8; 32]]) -> Result<(), Error> {
        check(unsafe {
            raw::guillotine_set_blob_hashes(self.handle.as_ptr(), hashes.as_ptr(), hashes.len())
        })
    }
    pub fn set_blob_base_fee(&mut self, value: [u8; 32]) -> Result<(), Error> {
        check(unsafe { raw::guillotine_set_blob_base_fee(self.handle.as_ptr(), value.as_ptr()) })
    }
    pub fn set_max_fee_per_blob_gas(&mut self, value: Option<[u8; 32]>) -> Result<(), Error> {
        check(unsafe {
            raw::guillotine_set_max_fee_per_blob_gas(
                self.handle.as_ptr(),
                value.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            )
        })
    }
    pub fn set_block_hashes(&mut self, hashes: &[[u8; 32]]) -> Result<(), Error> {
        check(unsafe {
            raw::guillotine_set_block_hashes(self.handle.as_ptr(), hashes.as_ptr(), hashes.len())
        })
    }
    /// Execute legacy transactions atomically through Block-STM.
    pub fn execute_block_parallel(
        &mut self,
        txs: &[Transaction<'_>],
        threads: u32,
    ) -> Result<BlockOutcome, Error> {
        let envelopes: Vec<_> = txs
            .iter()
            .map(|tx| BlockTransaction {
                tx,
                access_list: &[],
                blob_hashes: &[],
                max_fee_per_blob_gas: None,
                authorizations: &[],
            })
            .collect();
        self.execute_block(&envelopes, threads)
    }
    /// Execute typed envelopes. The library validates which lists each type may carry.
    pub fn execute_block(
        &mut self,
        txs: &[BlockTransaction<'_>],
        threads: u32,
    ) -> Result<BlockOutcome, Error> {
        let access: Vec<Vec<_>> = txs
            .iter()
            .map(|tx| {
                tx.access_list
                    .iter()
                    .map(|(address, keys)| raw::AccessListEntryFFI {
                        address: *address,
                        storage_keys: keys.as_ptr(),
                        storage_keys_len: keys.len(),
                    })
                    .collect()
            })
            .collect();
        let raw: Vec<_> = txs
            .iter()
            .zip(&access)
            .map(|(tx, access)| raw::GuillotineBlockTx {
                params: tx.tx.raw(),
                access_list: access.as_ptr(),
                access_list_len: access.len(),
                blob_hashes: tx.blob_hashes.as_ptr(),
                blob_hashes_len: tx.blob_hashes.len(),
                max_fee_per_blob_gas: tx
                    .max_fee_per_blob_gas
                    .map_or(std::ptr::null(), |v| v.as_ptr()),
                authorizations: tx.authorizations.as_ptr(),
                authorizations_len: tx.authorizations.len(),
            })
            .collect();
        NonNull::new(unsafe {
            raw::guillotine_execute_block_parallel(
                self.handle.as_ptr(),
                raw.as_ptr(),
                raw.len(),
                threads,
            )
        })
        .map(BlockOutcome)
        .ok_or_else(error)
    }
}
impl Drop for Evm {
    fn drop(&mut self) {
        unsafe { raw::guillotine_evm_destroy(self.handle.as_ptr()) }
    }
}
/// Block-STM result, in transaction order.
pub struct BlockOutcome(NonNull<raw::GuillotineBlockResult>);
impl BlockOutcome {
    pub fn gas_used(&self) -> u64 {
        unsafe { self.0.as_ref() }.gas_used
    }
    pub fn results(&self) -> Vec<BlockTransactionOutcome> {
        let r = unsafe { self.0.as_ref() };
        unsafe { slice(r.results, r.results_len) }
            .iter()
            .map(|tx| BlockTransactionOutcome {
                success: tx.success,
                gas_used: tx.gas_used,
                gas_left: tx.gas_left,
                output: unsafe { slice(tx.output, tx.output_len) }.to_vec(),
                logs: unsafe { slice(tx.logs, tx.logs_len) }
                    .iter()
                    .map(|log| {
                        revm::primitives::Log::new_unchecked(
                            log.address.into(),
                            unsafe { slice(log.topics, log.topics_len) }
                                .iter()
                                .copied()
                                .map(Into::into)
                                .collect(),
                            unsafe { slice(log.data, log.data_len) }.to_vec().into(),
                        )
                    })
                    .collect(),
                created_address: tx.has_created_address.then_some(tx.created_address),
            })
            .collect()
    }
    pub fn scheduling_stats(&self) -> BlockStats {
        let r = unsafe { self.0.as_ref() };
        BlockStats {
            threads: r.threads,
            executions: r.executions,
            reexecutions: r.reexecutions,
            validations: r.validations,
        }
    }
}
impl Drop for BlockOutcome {
    fn drop(&mut self) {
        unsafe { raw::guillotine_free_block_result(self.0.as_ptr()) }
    }
}

/// Borrowed typed transaction and its per-transaction extension lists.
pub struct BlockTransaction<'a> {
    pub tx: &'a Transaction<'a>,
    pub access_list: &'a [([u8; 20], Vec<[u8; 32]>)],
    pub blob_hashes: &'a [[u8; 32]],
    pub max_fee_per_blob_gas: Option<&'a [u8; 32]>,
    pub authorizations: &'a [Authorization],
}

/// Copied transaction outcome; independent of the native block buffer.
#[derive(Debug, Clone)]
pub struct BlockTransactionOutcome {
    pub success: bool,
    pub gas_used: u64,
    pub gas_left: u64,
    pub output: Vec<u8>,
    pub logs: Vec<revm::primitives::Log>,
    pub created_address: Option<[u8; 20]>,
}
/// Scheduling counters; unlike transaction results, these are nondeterministic.
#[derive(Debug, Clone, Copy)]
pub struct BlockStats {
    pub threads: u32,
    pub executions: u64,
    pub reexecutions: u64,
    pub validations: u64,
}
