//! GuillotineMiniEvm - REVM-compatible EVM wrapper
//!
//! Provides a high-level interface to guillotine-mini that integrates with
//! REVM's Database trait for state management.
//!
//! The adapter executes calls and deployments and returns native execution gas, output, logs,
//! changed balances, storage slots and nested deployments. It forwards EIP-2930 access lists and EIP-4844
//! blob versioned hashes, seeds caller and destination account data, loads each
//! nested call target's balance, nonce and code from the database when
//! execution first calls it, and loads each storage slot when execution first
//! reads it.
//!
//! Use [GuillotineMiniEvm::transact_with_accounting] for standard sender fees and nonces.
//! Additional transaction types, failure classification, and native configuration
//! are tracked in [issue #2](https://github.com/evmts/guillotine-rs/issues/2).
//!
//! # Examples
//!
//! ## Basic Transaction Execution
//!
//! ```rust,no_run
//! use guillotine_rs::guillotine_mini::GuillotineMiniEvm;
//! use revm::{context::TxEnv, primitives::{address, TxKind}, Context, MainContext};
//!
//! let ctx = Context::mainnet();
//! let mut evm = GuillotineMiniEvm::new(ctx);
//!
//! let tx = TxEnv::builder()
//!     .caller(address!("a94f5374fce5edbc8e2a8697c15331677e6ebf0b"))
//!     .kind(TxKind::Call(address!("0000000000000000000000000000000000000001")))
//!     .gas_limit(100_000)
//!     .build()
//!     .unwrap();
//!
//! let result = evm.transact(tx).unwrap();
//! ```
//!
//! ## Error Handling with try_new
//!
//! ```rust,no_run
//! use guillotine_rs::guillotine_mini::{GuillotineMiniEvm, EvmAdapterError};
//! use revm::{Context, MainContext};
//!
//! let ctx = Context::mainnet();
//! let evm = match GuillotineMiniEvm::try_new(ctx) {
//!     Ok(evm) => evm,
//!     Err(EvmAdapterError::Ffi(name)) => {
//!         eprintln!("FFI call failed: {}", name);
//!         return;
//!     }
//!     Err(EvmAdapterError::Db(e)) => {
//!         eprintln!("Database error: {:?}", e);
//!         return;
//!     }
//! };
//! ```

use super::authorization::{Accounts, Overlay};
use super::{database_bridge, error::EvmAdapterError, ffi, types};
use revm::{
    context::{Context, TxEnv},
    context_interface::{
        result::{
            ExecutionResult, HaltReason, OutOfGasError, Output, ResultAndState, SuccessReason,
        },
        Cfg, Transaction,
    },
    database_interface::Database,
    primitives::{hardfork::SpecId, Address, Bytes, Log as RevmLog, LogData, TxKind, B256, U256},
    state::{Account, AccountInfo, Bytecode, EvmState, EvmStorageSlot},
};

fn stored_code<DB: Database>(
    db: &mut DB,
    account: Option<&AccountInfo>,
) -> Result<Bytecode, DB::Error> {
    let Some(info) = account else {
        return Ok(Bytecode::default());
    };
    match &info.code {
        Some(code) => Ok(code.clone()),
        None if info.is_empty_code_hash() => Ok(Bytecode::default()),
        None => db.code_by_hash(info.code_hash),
    }
}

// Match REVM 30 first_frame_input. Follow a typed designation once. The
// source is warm, but only its instructions replace those of the destination.
fn initial_code<DB: Database>(
    db: &mut DB,
    destination: Option<&AccountInfo>,
) -> Result<(Bytecode, Option<Address>), DB::Error> {
    match stored_code(db, destination)? {
        Bytecode::Eip7702(marker) => {
            let source = marker.delegated_address;
            let account = db.basic(source)?;
            Ok((stored_code(db, account.as_ref())?, Some(source)))
        }
        code => Ok((code, None)),
    }
}

/// Stack that one transaction can need. Every nested call and creation recurses
/// natively, and a chain of 1,025 frames takes up to about 5 MiB. The rest is
/// room for a precompile at the deepest frame.
const REQUIRED_STACK: usize = 7 << 20;

/// Size of the temporary stack for a caller with less than `REQUIRED_STACK`
/// left. It stays on the same thread, and unused pages are never committed.
const TEMPORARY_STACK: usize = 16 << 20;

/// REVM-compatible EVM using guillotine-mini as the execution engine
pub struct GuillotineMiniEvm<CTX> {
    /// REVM context (contains database, config, transaction)
    pub ctx: CTX,
    /// Hardfork selected when allocating the native handle.
    pub(super) spec: SpecId,
    /// FFI handle to guillotine-mini EVM instance
    handle: *mut ffi::EvmHandle,
}

impl<BLOCK, TX, CFG, DB, JOURNAL, CHAIN>
    GuillotineMiniEvm<Context<BLOCK, TX, CFG, DB, JOURNAL, CHAIN>>
where
    BLOCK: revm::context_interface::Block,
    TX: revm::context_interface::Transaction,
    CFG: Cfg<Spec = SpecId>,
    DB: Database,
    JOURNAL: revm::context_interface::JournalTr<Database = DB>,
{
    /// Create a new adapter using the hardfork selected by the REVM context.
    ///
    /// # Panics
    ///
    /// Panics for an unsupported hardfork or a failed native allocation. Use [Self::try_new]
    /// to handle the error.
    pub fn new(ctx: Context<BLOCK, TX, CFG, DB, JOURNAL, CHAIN>) -> Self {
        Self::try_new(ctx).unwrap_or_else(|_| panic!("Failed to create guillotine-mini EVM"))
    }

    /// Create a new adapter using the hardfork selected by the REVM context.
    ///
    /// # Errors
    ///
    /// Returns an FFI error for an unsupported hardfork or a failed native allocation.
    pub fn try_new(
        ctx: Context<BLOCK, TX, CFG, DB, JOURNAL, CHAIN>,
    ) -> Result<Self, EvmAdapterError<DB::Error>> {
        // Map REVM SpecId to hardfork name
        let hardfork_name = match ctx.cfg.spec() {
            SpecId::FRONTIER | SpecId::FRONTIER_THAWING => "Frontier",
            SpecId::HOMESTEAD => "Homestead",
            SpecId::DAO_FORK => "DAO",
            SpecId::TANGERINE => "TangerineWhistle",
            SpecId::SPURIOUS_DRAGON => "SpuriousDragon",
            SpecId::BYZANTIUM => "Byzantium",
            SpecId::CONSTANTINOPLE => "Constantinople",
            SpecId::PETERSBURG => "Petersburg",
            SpecId::ISTANBUL => "Istanbul",
            SpecId::MUIR_GLACIER => "MuirGlacier",
            SpecId::BERLIN => "Berlin",
            SpecId::LONDON => "London",
            SpecId::ARROW_GLACIER => "ArrowGlacier",
            SpecId::GRAY_GLACIER => "GrayGlacier",
            SpecId::MERGE => "Merge",
            SpecId::SHANGHAI => "Shanghai",
            SpecId::CANCUN => "Cancun",
            SpecId::PRAGUE => "Prague",
            SpecId::OSAKA => "Osaka",
            _ => return Err(EvmAdapterError::Ffi("unsupported hardfork")),
        };

        let handle = unsafe { ffi::evm_create(hardfork_name.as_ptr(), hardfork_name.len(), 0) };
        if handle.is_null() {
            return Err(EvmAdapterError::Ffi("evm_create"));
        }
        Ok(Self {
            spec: ctx.cfg.spec(),
            ctx,
            handle,
        })
    }

    /// Execute a call or deploy a contract using the current database and block context.
    ///
    /// For creation the sender nonce comes from the database. A successful
    /// constructor returns the runtime and address in [Output::Create].
    /// The sender spends a nonce even on constructor revert. The supplied
    /// gas limit is an execution budget, excluding transaction intrinsic gas.
    ///
    /// The result includes changed balances, storage, nested deployments
    /// and the nonces spent by contract factories. The caller chooses whether
    /// to commit the changes to its database. Call and constructor stack errors, bad
    /// jumps, invalid opcodes, out-of-range return data and gas exhaustion
    /// (basic, memory expansion, SSTORE sentry or invalid RETURNDATACOPY
    /// operand) return [ExecutionResult::Halt]. Address collisions, reserved
    /// runtime prefixes, oversized code and failed deposits also halt.
    /// Other native failures with a result still use [ExecutionResult::Revert].
    ///
    /// # Errors
    ///
    /// Returns a database or FFI error if pre-state, execution, or result
    /// extraction fails.
    pub fn transact(&mut self, tx: TxEnv) -> Result<ResultAndState, EvmAdapterError<DB::Error>> {
        self.reset();
        self.execute(tx, None, &Accounts::default(), &[])
    }

    pub(super) fn reset(&mut self) {
        // SAFETY: this adapter owns the live handle and holds an exclusive borrow.
        unsafe { ffi::evm_reset(self.handle) };
    }

    // Both entry points reset before validation. The prepaid account carries
    // the post-deduction balance and, for calls only, the incremented nonce.
    // `changed` replaces stored accounts and `authorities` start out warm.
    pub(super) fn execute(
        &mut self,
        tx: TxEnv,
        prepaid: Option<&AccountInfo>,
        changed: &Accounts,
        authorities: &[Address],
    ) -> Result<ResultAndState, EvmAdapterError<DB::Error>> {
        let number = u64::try_from(self.ctx.block.number())
            .map_err(|_| EvmAdapterError::Ffi("block number exceeds the native range"))?;
        let timestamp = u64::try_from(self.ctx.block.timestamp())
            .map_err(|_| EvmAdapterError::Ffi("block timestamp exceeds the native range"))?;
        let gas_limit = i64::try_from(tx.gas_limit)
            .map_err(|_| EvmAdapterError::Ffi("gas limit exceeds the native range"))?;

        let mut creator = None;
        let mut touched_destination = None;
        let (contract_addr, bytecode, warm_source) = match tx.kind {
            TxKind::Call(addr) => {
                let mut db = Overlay {
                    db: self.ctx.journaled_state.db_mut(),
                    accounts: changed,
                };
                let destination = db.basic(addr).map_err(EvmAdapterError::Db)?;
                let (code, source) =
                    initial_code(&mut db, destination.as_ref()).map_err(EvmAdapterError::Db)?;
                if prepaid.is_some() && tx.value.is_zero() && addr != tx.caller {
                    touched_destination = destination;
                }
                (addr, code.original_byte_slice().to_vec(), source)
            }
            TxKind::Create => {
                let mut sender = match prepaid {
                    Some(info) => info.clone(),
                    None => self
                        .ctx
                        .journaled_state
                        .db_mut()
                        .basic(tx.caller)
                        .map_err(EvmAdapterError::Db)?
                        .unwrap_or_default(),
                };
                if !self.ctx.cfg.is_nonce_check_disabled() && sender.nonce != tx.nonce {
                    return Err(EvmAdapterError::Ffi("creation nonce mismatch"));
                }
                if sender.balance < tx.value {
                    return Err(EvmAdapterError::Ffi("insufficient creation balance"));
                }
                if self.ctx.cfg.spec() >= SpecId::SHANGHAI && tx.data.len() > 49_152 {
                    return Err(EvmAdapterError::Ffi("init code too large"));
                }
                let target = tx.caller.create(sender.nonce);
                sender.nonce = sender
                    .nonce
                    .checked_add(1)
                    .ok_or(EvmAdapterError::Ffi("creation nonce overflow"))?;
                creator = Some(sender);
                (target, tx.data.to_vec(), None)
            }
        };

        // Sync account pre-state from REVM database to guillotine-mini
        // SAFETY: both calls have exclusive access to the adapter's live handle.
        unsafe {
            let mut db = Overlay {
                db: self.ctx.journaled_state.db_mut(),
                accounts: changed,
            };
            database_bridge::sync_account_to_ffi(self.handle, &mut db, tx.caller)?;
            // The creation path loads its target on demand for collision checks.
            if creator.is_none() {
                database_bridge::sync_account_to_ffi(self.handle, &mut db, contract_addr)?;
            }
        }

        // Override both eager seeds (including a self-call). The setter copies
        // fixed-size values into native pre-state, outside the frame checkpoint.
        if let Some(info) = prepaid {
            let addr = types::address_to_bytes(&tx.caller);
            let amount = types::u256_to_be_bytes(&info.balance);
            // SAFETY: the exclusive live handle and 20/32-byte arrays remain
            // valid for both synchronous calls. No pointers are retained.
            unsafe {
                if !ffi::evm_set_balance(self.handle, addr.as_ptr(), amount.as_ptr()) {
                    return Err(EvmAdapterError::Ffi("evm_set_balance"));
                }
                if !ffi::evm_set_nonce(self.handle, addr.as_ptr(), info.nonce) {
                    return Err(EvmAdapterError::Ffi("evm_set_nonce"));
                }
            }
        }

        // Set bytecode
        let bytecode_set =
            unsafe { ffi::evm_set_bytecode(self.handle, bytecode.as_ptr(), bytecode.len()) };
        if !bytecode_set {
            return Err(EvmAdapterError::Ffi("evm_set_bytecode"));
        }

        // Convert addresses and values to FFI format
        let caller_bytes = types::address_to_bytes(&tx.caller);
        let address_bytes = types::address_to_bytes(&contract_addr);
        let value_bytes = types::u256_to_be_bytes(&tx.value);
        let calldata = if creator.is_some() {
            &[][..]
        } else {
            types::bytes_to_slice(&tx.data)
        };

        // Set execution context
        let ctx_set = unsafe {
            ffi::evm_set_execution_context(
                self.handle,
                gas_limit,
                caller_bytes.as_ptr(),
                address_bytes.as_ptr(),
                value_bytes.as_ptr(),
                calldata.as_ptr(),
                calldata.len(),
            )
        };
        if !ctx_set {
            return Err(EvmAdapterError::Ffi("evm_set_execution_context"));
        }

        // Set blockchain context
        let block = &self.ctx.block;
        let cfg = &self.ctx.cfg;

        let chain_id_bytes = types::u256_to_be_bytes(&U256::from(cfg.chain_id()));
        let difficulty_bytes = types::u256_to_be_bytes(&block.difficulty());
        let prevrandao = block.prevrandao().unwrap_or_default();
        let prevrandao_bytes: [u8; 32] = prevrandao.into();
        let coinbase_bytes = types::address_to_bytes(&block.beneficiary());
        let base_fee = block.basefee();
        let base_fee_bytes = types::u256_to_be_bytes(&U256::from(base_fee));
        let gas_price = tx.effective_gas_price(u128::from(base_fee));
        let gas_price_bytes = types::u256_to_be_bytes(&U256::from(gas_price));

        // SAFETY: the live handle is exclusively borrowed and the setter copies the word.
        if !unsafe { ffi::evm_set_gas_price(self.handle, &gas_price_bytes) } {
            return Err(EvmAdapterError::Ffi("evm_set_gas_price"));
        }

        // EIP-4844: blob_base_fee
        let blob_base_fee = U256::from(block.blob_gasprice().unwrap_or_default());
        let blob_base_fee_bytes = types::u256_to_be_bytes(&blob_base_fee);

        unsafe {
            ffi::evm_set_blockchain_context(
                self.handle,
                chain_id_bytes.as_ptr(),
                number,
                timestamp,
                difficulty_bytes.as_ptr(),
                prevrandao_bytes.as_ptr(),
                coinbase_bytes.as_ptr(),
                block.gas_limit(),
                base_fee_bytes.as_ptr(),
                blob_base_fee_bytes.as_ptr(),
            );
        }

        // REVM warms the authorities and the first frame's code source.
        // Extend only the native warm set, leaving the priced transaction
        // and all explicit EIP-2930 storage keys intact.
        let extra: Vec<_> = authorities
            .iter()
            .copied()
            .chain(warm_source)
            .filter(|extra| !tx.access_list.0.iter().any(|item| item.address == *extra))
            .collect();
        if !tx.access_list.0.is_empty() || !extra.is_empty() {
            let mut addresses = Vec::with_capacity((tx.access_list.0.len() + extra.len()) * 20);
            let mut key_addresses = Vec::new();
            let mut key_slots = Vec::new();
            for item in &tx.access_list.0 {
                addresses.extend_from_slice(item.address.as_slice());
                for key in &item.storage_keys {
                    key_addresses.extend_from_slice(item.address.as_slice());
                    key_slots.extend_from_slice(key.as_slice());
                }
            }
            for address in &extra {
                addresses.extend_from_slice(address.as_slice());
            }
            let addr_count = addresses.len() / 20;
            // SAFETY: `self.handle` is live and exclusively borrowed, and `addresses` has `addr_count * 20` bytes.
            let addrs_set = unsafe {
                ffi::evm_set_access_list_addresses(self.handle, addresses.as_ptr(), addr_count)
            };
            if !addrs_set {
                return Err(EvmAdapterError::Ffi("evm_set_access_list_addresses"));
            }
            let key_count = key_slots.len() / 32;
            if key_count > 0 {
                // SAFETY: `key_addresses` has `key_count * 20` bytes and `key_slots` has `key_count * 32` bytes.
                let keys_set = unsafe {
                    ffi::evm_set_access_list_storage_keys(
                        self.handle,
                        key_addresses.as_ptr(),
                        key_slots.as_ptr(),
                        key_count,
                    )
                };
                if !keys_set {
                    return Err(EvmAdapterError::Ffi("evm_set_access_list_storage_keys"));
                }
            }
        }

        // Forward EIP-4844 blob versioned hashes.
        if !tx.blob_hashes.is_empty() {
            let mut hashes = Vec::with_capacity(tx.blob_hashes.len() * 32);
            for hash in &tx.blob_hashes {
                hashes.extend_from_slice(hash.as_slice());
            }
            // SAFETY: `hashes` has `tx.blob_hashes.len() * 32` bytes.
            let hashes_set = unsafe {
                ffi::evm_set_blob_hashes(self.handle, hashes.as_ptr(), tx.blob_hashes.len())
            };
            if !hashes_set {
                return Err(EvmAdapterError::Ffi("evm_set_blob_hashes"));
            }
        }

        // Execute, loading each storage slot and each call target from the
        // database on first access.
        let mut view = Overlay {
            db: self.ctx.journaled_state.db_mut(),
            accounts: changed,
        };
        let mut loader = database_bridge::StorageLoader::new(&mut view);
        // SAFETY: `loader` outlives execution, and all loaders are cleared before it drops.
        let completed = unsafe {
            let context = (&raw mut loader).cast();
            let result = if !ffi::evm_set_storage_loader(
                self.handle,
                Some(database_bridge::StorageLoader::<Overlay<DB>>::load),
                context,
            ) {
                Err(EvmAdapterError::Ffi("evm_set_storage_loader"))
            } else if !ffi::evm_set_account_loader(
                self.handle,
                Some(database_bridge::StorageLoader::<Overlay<DB>>::load_account),
                context,
            ) {
                Err(EvmAdapterError::Ffi("evm_set_account_loader"))
            } else if !ffi::evm_set_block_hash_loader(
                self.handle,
                Some(database_bridge::StorageLoader::<Overlay<DB>>::load_block_hash),
                context,
            ) {
                Err(EvmAdapterError::Ffi("evm_set_block_hash_loader"))
            } else {
                let handle = self.handle;
                let success = stacker::maybe_grow(REQUIRED_STACK, TEMPORARY_STACK, || {
                    if creator.is_some() {
                        ffi::evm_execute_create(handle)
                    } else {
                        ffi::evm_execute(handle)
                    }
                });
                Ok(success || ffi::evm_has_result(handle))
            };
            // Also covers a failure partway through registration.
            ffi::evm_set_block_hash_loader(self.handle, None, std::ptr::null_mut());
            ffi::evm_set_account_loader(self.handle, None, std::ptr::null_mut());
            ffi::evm_set_storage_loader(self.handle, None, std::ptr::null_mut());
            result?
        };
        if let Some(error) = loader.into_error() {
            return Err(EvmAdapterError::Db(error));
        }
        if !completed {
            return Err(EvmAdapterError::Ffi(
                "evm_execute failed - execution did not complete",
            ));
        }

        // Get results
        let gas_used = unsafe { ffi::evm_get_gas_used(self.handle) };
        let is_success = unsafe { ffi::evm_is_success(self.handle) };

        // Get output data
        let output_len = unsafe { ffi::evm_get_output_len(self.handle) };
        let mut output_buf = vec![0u8; output_len];
        if output_len > 0 {
            unsafe {
                ffi::evm_get_output(self.handle, output_buf.as_mut_ptr(), output_len);
            }
        }

        // Extract gas refund from guillotine-mini
        let gas_refund = unsafe { ffi::evm_get_gas_refund(self.handle) };

        // Extract logs from guillotine-mini
        let log_count = unsafe { ffi::evm_get_log_count(self.handle) };
        let mut logs: Vec<RevmLog> = Vec::with_capacity(log_count);
        for i in 0..log_count {
            let mut log_address = [0u8; 20];
            let mut topics_count: usize = 0;
            let mut topics_buf = [0u8; 128]; // 4 topics * 32 bytes
            let mut data_len: usize = 0;
            let mut data_buf = Vec::new();

            let ok = unsafe {
                ffi::evm_get_log(
                    self.handle,
                    i,
                    log_address.as_mut_ptr(),
                    &mut topics_count,
                    topics_buf.as_mut_ptr(),
                    &mut data_len,
                    data_buf.as_mut_ptr(),
                    data_buf.len(),
                )
            };

            if !ok {
                return Err(EvmAdapterError::Ffi("evm_get_log"));
            }
            if data_len > 0 {
                data_buf.resize(data_len, 0);
                let ok = unsafe {
                    ffi::evm_get_log(
                        self.handle,
                        i,
                        log_address.as_mut_ptr(),
                        &mut topics_count,
                        topics_buf.as_mut_ptr(),
                        &mut data_len,
                        data_buf.as_mut_ptr(),
                        data_buf.len(),
                    )
                };
                if !ok {
                    return Err(EvmAdapterError::Ffi("evm_get_log"));
                }
            }
            let address = types::address_from_bytes(&log_address);
            let topics = topics_buf
                .as_chunks::<32>()
                .0
                .iter()
                .take(topics_count)
                .map(|chunk| B256::from(*chunk))
                .collect();
            let data = LogData::new(topics, Bytes::from(data_buf))
                .ok_or(EvmAdapterError::Ffi("invalid topics from evm_get_log"))?;
            logs.push(RevmLog { address, data });
        }

        let gas_used_u = types::i64_to_u64_gas(gas_used);
        let result = if is_success {
            let output = if creator.is_some() {
                Output::Create(Bytes::from(output_buf), Some(contract_addr))
            } else {
                Output::Call(Bytes::from(output_buf))
            };
            // SAFETY: the completed synchronous call still owns the live handle.
            // Empty output can come from any of the three successful exits.
            let reason = match unsafe { ffi::evm_completion_opcode(self.handle) } {
                0x00 => SuccessReason::Stop,
                0xf3 => SuccessReason::Return,
                0xff => SuccessReason::SelfDestruct,
                _ => return Err(EvmAdapterError::Ffi("evm_completion_opcode")),
            };
            ExecutionResult::Success {
                reason,
                gas_used: gas_used_u,
                gas_refunded: gas_refund,
                logs,
                output,
            }
        } else {
            // SAFETY: the result belongs to this live handle until reset.
            // REVERT can consume the full budget with no data, so consult
            // CallResult.Halt even if the call used all its gas and returned no bytes.
            let halt = match unsafe { ffi::evm_halt_reason(self.handle) } {
                0 => None,
                1 => Some(HaltReason::InvalidFEOpcode),
                2 => Some(HaltReason::InvalidJump),
                3 => Some(HaltReason::StackUnderflow),
                4 => Some(HaltReason::StackOverflow),
                5 => Some(HaltReason::OpcodeNotFound),
                6 => Some(HaltReason::NotActivated),
                7 => Some(HaltReason::OutOfGas(OutOfGasError::Basic)),
                8 => Some(HaltReason::OutOfGas(OutOfGasError::Memory)),
                9 => Some(HaltReason::OutOfGas(OutOfGasError::ReentrancySentry)),
                10 => Some(HaltReason::OutOfOffset),
                11 => Some(HaltReason::OutOfGas(OutOfGasError::InvalidOperand)),
                12 => Some(HaltReason::CreateCollision),
                13 => Some(HaltReason::CreateContractStartingWithEF),
                14 => Some(HaltReason::CreateContractSizeLimit),
                15 => Some(HaltReason::OutOfGas(OutOfGasError::Precompile)),
                16 => Some(HaltReason::CreateInitCodeSizeLimit),
                17 => Some(HaltReason::PrecompileErrorWithContext(
                    crate::native_precompile::take_error().unwrap_or_default(),
                )),
                _ => return Err(EvmAdapterError::Ffi("evm_halt_reason")),
            };
            if let Some(reason) = halt {
                ExecutionResult::Halt {
                    reason,
                    gas_used: gas_used_u,
                }
            } else {
                ExecutionResult::Revert {
                    gas_used: gas_used_u,
                    output: Bytes::from(output_buf),
                }
            }
        };

        let mut state = EvmState::default();
        if is_success {
            let change_count = unsafe { ffi::evm_get_storage_change_count(self.handle) };
            let db = &mut Overlay {
                db: self.ctx.journaled_state.db_mut(),
                accounts: changed,
            };
            {
                let mut seen = std::collections::HashSet::new();
                let mut cursor = 0;
                let mut address = [0; 20];
                let mut balance = [0; 32];
                // SAFETY: execution has completed, the handle is live and the
                // cursor and both exact-width buffers are exclusively writable.
                while unsafe {
                    ffi::evm_next_balance_change(
                        self.handle,
                        &mut cursor,
                        address.as_mut_ptr(),
                        balance.as_mut_ptr(),
                    )
                } {
                    let addr = types::address_from_bytes(&address);
                    if !seen.insert(addr) {
                        continue;
                    }
                    let value = types::u256_from_be_bytes(&balance);
                    let before = db.basic(addr).map_err(EvmAdapterError::Db)?;
                    // A zero balance alone does not remove code and storage on commit.
                    // SAFETY: the handle and post-read cursor have not changed since
                    // the successful balance read. No buffers are borrowed.
                    if unsafe { ffi::evm_balance_account_deleted(self.handle, cursor) } {
                        // A created and deleted account absent from the original
                        // database has no persistent state to remove.
                        if let Some(mut info) = before {
                            info.balance = U256::ZERO;
                            let mut account = Account::from(info);
                            account.mark_touch();
                            account.mark_selfdestruct();
                            state.insert(addr, account);
                        }
                        continue;
                    }
                    // Before EIP-161 even a zero-value CALL can create an empty account.
                    // SAFETY: same live handle and cursor as the successful iterator read.
                    let created_empty = before.is_none()
                        && value.is_zero()
                        && unsafe { ffi::evm_legacy_touch_survives(self.handle, cursor) };
                    let mut info = before.unwrap_or_default();
                    // A payment back to a prepaid sender can exactly restore
                    // its original balance. Keep that write for reimbursement.
                    if created_empty
                        || info.balance != value
                        || (prepaid.is_some() && addr == tx.caller)
                    {
                        info.balance = value;
                        let mut account = Account::from(info);
                        account.mark_touch();
                        state.insert(addr, account);
                    }
                }
            }
            // A delegated self-call can write storage or create a child without
            // changing its balance. Seed those updates from the prepaid account.
            // Keep any transfer already reported by the native balance journal.
            if let Some(sender) = prepaid {
                state
                    .entry(tx.caller)
                    .or_insert_with(|| Account::from(sender.clone()));
            }
            Self::merge_contract_changes(self.handle, db, &mut state)?;
            for index in 0..change_count {
                let mut addr_bytes = [0; 20];
                let mut slot_bytes = [0; 32];
                let mut value_bytes = [0; 32];
                if !unsafe {
                    ffi::evm_get_storage_change(
                        self.handle,
                        index,
                        addr_bytes.as_mut_ptr(),
                        slot_bytes.as_mut_ptr(),
                        value_bytes.as_mut_ptr(),
                    )
                } {
                    return Err(EvmAdapterError::Ffi("evm_get_storage_change"));
                }
                let addr = types::address_from_bytes(&addr_bytes);
                let slot = types::u256_from_be_bytes(&slot_bytes);
                let value = types::u256_from_be_bytes(&value_bytes);
                // Committing a created account clears its prior storage. A
                // constructor write equal to a stale database slot is still new.
                let original = if state.get(&addr).is_some_and(Account::is_created) {
                    U256::ZERO
                } else {
                    db.storage(addr, slot).map_err(EvmAdapterError::Db)?
                };
                if original == value {
                    continue;
                }
                let account = match state.entry(addr) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let info = db
                            .basic(addr)
                            .map_err(EvmAdapterError::Db)?
                            .unwrap_or_default();
                        entry.insert(Account::from(info))
                    }
                };
                account.mark_touch();
                account
                    .storage
                    .insert(slot, EvmStorageSlot::new_changed(original, value, 0));
            }

            // A successful zero-value transfer touches an existing target
            // even without a journaled write. Keep any post-execution state
            // and never replace the stored designation with executable code.
            if let Some(info) = touched_destination {
                state
                    .entry(contract_addr)
                    .or_insert_with(|| Account::from(info))
                    .mark_touch();
            }
        }

        // A failed constructor rolls back the transfer and child writes.
        // The sender nonce is spent outside that checkpoint, even on failure.
        if let Some(sender) = creator {
            let nonce = sender.nonce;
            let account = state
                .entry(tx.caller)
                .or_insert_with(|| Account::from(sender));
            account.info.nonce = nonce;
            account.mark_touch();
        }

        Ok(ResultAndState { result, state })
    }

    /// Merge journaled metadata without replacing any successful transfers.
    /// A failed constructor can still leave its factory's nonce increment.
    fn merge_contract_changes(
        handle: *mut ffi::EvmHandle,
        db: &mut Overlay<DB>,
        state: &mut EvmState,
    ) -> Result<(), EvmAdapterError<DB::Error>> {
        let mut cursor = 0;
        let mut address = [0; 20];
        let mut nonce = 0;
        let mut deployed = false;
        let mut len = 0;
        // SAFETY: transact owns the live handle throughout this read. Outputs
        // are separate writable scalars and a full 20-byte address.
        while unsafe {
            ffi::evm_next_contract_change(
                handle,
                &mut cursor,
                address.as_mut_ptr(),
                &mut nonce,
                &mut deployed,
                &mut len,
            )
        } {
            let addr = types::address_from_bytes(&address);
            let account = match state.entry(addr) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let info = db
                        .basic(addr)
                        .map_err(EvmAdapterError::Db)?
                        .unwrap_or_default();
                    entry.insert(Account::from(info))
                }
            };
            account.mark_touch();
            account.info.nonce = nonce;
            if deployed {
                let mut runtime = vec![0; len];
                // SAFETY: the cursor still refers to this deposit. Zig checks
                // the exact buffer length before copying. No native borrow escapes.
                if len != 0
                    && !unsafe {
                        ffi::evm_copy_deployed_code(handle, cursor, runtime.as_mut_ptr(), len)
                    }
                {
                    return Err(EvmAdapterError::Ffi("evm_copy_deployed_code"));
                }
                // Pre-London runtime can begin with 0xef and must remain legacy code.
                let code = Bytecode::new_legacy(runtime.into());
                account.info.code_hash = code.hash_slow();
                account.info.code = Some(code);
                account.mark_created();
            }
        }
        Ok(())
    }
}

impl<CTX> Drop for GuillotineMiniEvm<CTX> {
    fn drop(&mut self) {
        unsafe {
            ffi::evm_destroy(self.handle);
        }
    }
}

// Safety: The handle is only used from the same thread
unsafe impl<CTX> Send for GuillotineMiniEvm<CTX> where CTX: Send {}
unsafe impl<CTX> Sync for GuillotineMiniEvm<CTX> where CTX: Sync {}

#[cfg(test)]
mod tests {
    use super::*;
    use revm::MainContext;

    mod initial_code_tests {
        use super::*;
        use revm::database::InMemoryDB;

        const TO: Address = Address::repeat_byte(0x33);
        const SOURCE: Address = Address::repeat_byte(0x44);

        fn resolve(db: &mut InMemoryDB, address: Address) -> (Bytecode, Option<Address>) {
            let destination = db.basic(address).unwrap();
            initial_code(db, destination.as_ref()).unwrap()
        }
        fn marker() -> Bytecode {
            Bytecode::new_eip7702(SOURCE)
        }
        fn program() -> Bytecode {
            Bytecode::new_legacy(Bytes::from_static(&[0x60, 0, 0x50]))
        }
        fn insert(db: &mut InMemoryDB, addr: Address, code: Bytecode, by_hash: bool) {
            let mut info = AccountInfo::default().with_code(code);
            if by_hash {
                db.cache
                    .contracts
                    .insert(info.code_hash, info.code.take().unwrap());
            }
            db.insert_account_info(addr, info);
        }

        #[test]
        fn absent_destination() {
            let mut db = InMemoryDB::default();
            assert_eq!(resolve(&mut db, TO), (Bytecode::default(), None));
        }

        #[test]
        fn empty_hash_without_inline_code() {
            let mut db = InMemoryDB::default();
            db.insert_account_info(
                TO,
                AccountInfo {
                    code: None,
                    ..Default::default()
                },
            );
            assert_eq!(resolve(&mut db, TO), (Bytecode::default(), None));
        }

        #[test]
        fn ordinary_detached_program() {
            let mut db = InMemoryDB::default();
            insert(&mut db, TO, program(), true);
            assert_eq!(resolve(&mut db, TO), (program(), None));
        }

        #[test]
        fn ordinary_marker_shaped_bytes() {
            let mut db = InMemoryDB::default();
            let code = Bytecode::new_legacy(marker().original_bytes());
            insert(&mut db, TO, code.clone(), true);
            assert_eq!(resolve(&mut db, TO), (code, None));
        }

        #[test]
        fn detached_marker_and_program() {
            let mut db = InMemoryDB::default();
            insert(&mut db, TO, marker(), true);
            insert(&mut db, SOURCE, program(), true);
            assert_eq!(resolve(&mut db, TO), (program(), Some(SOURCE)));
        }

        #[test]
        fn missing_source_still_warms() {
            let mut db = InMemoryDB::default();
            insert(&mut db, TO, marker(), false);
            assert_eq!(resolve(&mut db, TO), (Bytecode::default(), Some(SOURCE)));
        }

        #[test]
        fn self_reference_stops_after_one_hop() {
            let mut db = InMemoryDB::default();
            insert(&mut db, SOURCE, marker(), false);
            assert_eq!(resolve(&mut db, SOURCE), (marker(), Some(SOURCE)));
        }

        #[test]
        fn two_account_cycle_returns_second_designation() {
            let mut db = InMemoryDB::default();
            insert(&mut db, TO, marker(), false);
            insert(&mut db, SOURCE, Bytecode::new_eip7702(TO), true);
            assert_eq!(
                resolve(&mut db, TO),
                (Bytecode::new_eip7702(TO), Some(SOURCE))
            );
        }

        #[test]
        fn resolution_preserves_stored_marker() {
            let mut db = InMemoryDB::default();
            insert(&mut db, TO, marker(), false);
            insert(&mut db, SOURCE, program(), false);
            assert_eq!(resolve(&mut db, TO).0, program());
            assert_eq!(db.basic(TO).unwrap().unwrap().code.unwrap(), marker());
        }

        #[test]
        fn replacing_source_changes_execution() {
            let mut db = InMemoryDB::default();
            insert(&mut db, TO, marker(), true);
            insert(&mut db, SOURCE, program(), false);
            assert_eq!(resolve(&mut db, TO).0, program());
            insert(&mut db, SOURCE, Bytecode::default(), false);
            assert!(resolve(&mut db, TO).0.is_empty());
        }
    }

    #[test]
    fn test_evm_creation() {
        let ctx = Context::mainnet().modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN);
        let evm = GuillotineMiniEvm::new(ctx);
        // Should not panic, handle created and will be destroyed
        drop(evm);
    }
}
