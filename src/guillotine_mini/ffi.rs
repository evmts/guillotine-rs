//! FFI bindings to guillotine-mini C API
//!
//! Bindings to the vendored guillotine-mini C ABI. Callers must provide valid
//! handles and buffers of the sizes documented for each function.

/// Opaque handle to EVM instance (maps to ExecutionContext in Zig)
#[repr(C)]
pub struct EvmHandle {
    _private: [u8; 0],
}

/// Loads a 32-byte big-endian storage value for a 20-byte address and 32-byte
/// big-endian slot. Returns false to abort execution with a storage error.
pub type StorageLoader = unsafe extern "C" fn(
    context: *mut std::ffi::c_void,
    address: *const [u8; 20],
    slot: *const [u8; 32],
    value_out: *mut [u8; 32],
) -> bool;

/// Loads the 32-byte big-endian balance, nonce and code of a 20-byte address.
/// Null with length zero means absent. An existing empty account returns a
/// non-null pointer with length zero. Code stays valid until the next call.
/// Returns false to abort
/// execution with a storage error.
pub type AccountLoader = unsafe extern "C" fn(
    context: *mut std::ffi::c_void,
    address: *const [u8; 20],
    balance_out: *mut [u8; 32],
    nonce_out: *mut u64,
    code_out: *mut *const u8,
    code_len_out: *mut usize,
) -> bool;

/// Write the 32 bytes of a stored block hash, or return false on a database error.
pub type BlockHashLoader = unsafe extern "C" fn(
    context: *mut std::ffi::c_void,
    number: u64,
    hash_out: *mut [u8; 32],
) -> bool;

extern "C" {
    /// Create a new EVM instance
    ///
    /// # Parameters
    /// - `hardfork_name`: Hardfork name as C string (e.g., "Cancun")
    /// - `hardfork_len`: Length of hardfork name
    /// - `log_level`: 0=none, 1=err, 2=warn, 3=info, 4=debug
    ///
    /// # Returns
    /// Opaque handle to EVM instance, or null on failure
    pub fn evm_create(
        hardfork_name: *const u8,
        hardfork_len: usize,
        log_level: u8,
    ) -> *mut EvmHandle;

    /// Destroy an EVM instance
    pub fn evm_destroy(handle: *mut EvmHandle);

    /// Discard native state and the previous result while retaining the selected hardfork.
    pub fn evm_reset(handle: *mut EvmHandle);

    /// Set bytecode for execution
    ///
    /// # Returns
    /// true on success, false on allocation failure
    pub fn evm_set_bytecode(
        handle: *mut EvmHandle,
        bytecode: *const u8,
        bytecode_len: usize,
    ) -> bool;

    /// Set execution context (caller, address, value, calldata)
    ///
    /// # Parameters
    /// - `gas`: Gas limit (i64 to allow overflow checking)
    /// - `caller_bytes`: 20-byte caller address
    /// - `address_bytes`: 20-byte contract address
    /// - `value_bytes`: 32-byte value (big-endian u256)
    /// - `calldata`: Input data
    /// - `calldata_len`: Length of input data
    pub fn evm_set_execution_context(
        handle: *mut EvmHandle,
        gas: i64,
        caller_bytes: *const u8,
        address_bytes: *const u8,
        value_bytes: *const u8,
        calldata: *const u8,
        calldata_len: usize,
    ) -> bool;

    /// Set the effective GASPRICE as a 32-byte big-endian word.
    /// Returns false for a null handle or price.
    pub fn evm_set_gas_price(handle: *mut EvmHandle, price: *const [u8; 32]) -> bool;

    /// Set blockchain context (block number, timestamp, coinbase, etc.)
    ///
    /// All u256 parameters are 32-byte big-endian arrays
    pub fn evm_set_blockchain_context(
        handle: *mut EvmHandle,
        chain_id_bytes: *const u8,
        block_number: u64,
        block_timestamp: u64,
        block_difficulty_bytes: *const u8,
        block_prevrandao_bytes: *const u8,
        block_coinbase_bytes: *const u8,
        block_gas_limit: u64,
        block_base_fee_bytes: *const u8,
        blob_base_fee_bytes: *const u8,
    );

    /// Set access list addresses (EIP-2930)
    pub fn evm_set_access_list_addresses(
        handle: *mut EvmHandle,
        addresses: *const u8, // Array of 20-byte addresses
        count: usize,
    ) -> bool;

    /// Set access list storage keys (EIP-2930)
    ///
    /// - `addresses`: Packed 20-byte addresses (`count * 20` bytes)
    /// - `slots`: Packed 32-byte big-endian storage slots (`count * 32` bytes)
    /// - `count`: Number of `(address, slot)` pairs
    pub fn evm_set_access_list_storage_keys(
        handle: *mut EvmHandle,
        addresses: *const u8,
        slots: *const u8,
        count: usize,
    ) -> bool;

    /// Set blob versioned hashes (EIP-4844)
    pub fn evm_set_blob_hashes(
        handle: *mut EvmHandle,
        hashes: *const u8, // Array of 32-byte hashes
        count: usize,
    ) -> bool;

    /// Execute the transaction
    ///
    /// Nested calls recurse on the caller's stack. Reserve at least 16 MiB
    /// for code that can nest to the protocol limit of 1,025 frames.
    ///
    /// # Returns
    /// true on EVM success. Use `evm_has_result` to distinguish a revert from an FFI failure.
    pub fn evm_execute(handle: *mut EvmHandle) -> bool;

    /// Execute the supplied init code at the expected deployment address.
    /// Uses the same exclusive handle and synchronous loader lifetime as evm_execute.
    pub fn evm_execute_create(handle: *mut EvmHandle) -> bool;

    /// Returns whether the last call reached the engine and produced a result.
    pub fn evm_has_result(handle: *mut EvmHandle) -> bool;

    /// Get remaining gas after execution
    pub fn evm_get_gas_remaining(handle: *mut EvmHandle) -> i64;

    /// Get gas used during execution
    pub fn evm_get_gas_used(handle: *mut EvmHandle) -> i64;

    /// Check if execution was successful (not reverted)
    pub fn evm_is_success(handle: *mut EvmHandle) -> bool;

    /// STOP, RETURN or SELFDESTRUCT for a successful synchronous call.
    /// Returns 256 when there is no completion, including after reset.
    pub fn evm_completion_opcode(handle: *mut EvmHandle) -> u16;

    /// Outer call or deployment failure tag from CallResult.Halt, zero when unclassified.
    pub fn evm_halt_reason(handle: *mut EvmHandle) -> u8;

    /// Get length of output data
    pub fn evm_get_output_len(handle: *mut EvmHandle) -> usize;

    /// Copy output data to buffer
    ///
    /// # Returns
    /// Number of bytes copied (min of buffer_len and actual output length)
    pub fn evm_get_output(handle: *mut EvmHandle, buffer: *mut u8, buffer_len: usize) -> usize;

    /// Set storage value (for pre-state setup)
    ///
    /// # Parameters
    /// - `address_bytes`: 20-byte contract address
    /// - `key_bytes`: 32-byte storage key (big-endian u256)
    /// - `value_bytes`: 32-byte storage value (big-endian u256)
    pub fn evm_set_storage(
        handle: *mut EvmHandle,
        address_bytes: *const u8,
        key_bytes: *const u8,
        value_bytes: *const u8,
    ) -> bool;

    /// Load storage slots absent from native state through `callback`.
    ///
    /// The native EVM calls `callback` with `context` during `evm_execute`.
    /// Pass `None` to disable. `evm_reset` clears the loader.
    pub fn evm_set_storage_loader(
        handle: *mut EvmHandle,
        callback: Option<StorageLoader>,
        context: *mut std::ffi::c_void,
    ) -> bool;

    /// Load accounts that a call targets without native code state through
    /// `callback`.
    ///
    /// The native EVM calls `callback` with `context` during `evm_execute`.
    /// Pass `None` to disable. `evm_reset` clears the loader.
    pub fn evm_set_account_loader(
        handle: *mut EvmHandle,
        callback: Option<AccountLoader>,
        context: *mut std::ffi::c_void,
    ) -> bool;

    /// Supply recent block hashes synchronously during execution. Without a
    /// callback, BLOCKHASH returns zero. Pass None to disable, or use evm_reset.
    pub fn evm_set_block_hash_loader(
        handle: *mut EvmHandle,
        callback: Option<BlockHashLoader>,
        context: *mut std::ffi::c_void,
    ) -> bool;

    /// Get storage value
    ///
    /// # Parameters
    /// - `address_bytes`: 20-byte contract address
    /// - `key_bytes`: 32-byte storage key (big-endian u256)
    /// - `value_bytes`: Output buffer for 32-byte storage value (big-endian u256)
    pub fn evm_get_storage(
        handle: *mut EvmHandle,
        address_bytes: *const u8,
        key_bytes: *const u8,
        value_bytes: *mut u8,
    ) -> bool;

    /// Set account balance (for pre-state setup)
    ///
    /// # Parameters
    /// - `address_bytes`: 20-byte account address
    /// - `balance_bytes`: 32-byte balance (big-endian u256)
    pub fn evm_set_balance(
        handle: *mut EvmHandle,
        address_bytes: *const u8,
        balance_bytes: *const u8,
    ) -> bool;

    /// Set account code (for pre-state setup)
    ///
    /// # Parameters
    /// - `address_bytes`: 20-byte account address
    /// - `code`: Bytecode
    /// - `code_len`: Length of bytecode
    pub fn evm_set_code(
        handle: *mut EvmHandle,
        address_bytes: *const u8,
        code: *const u8,
        code_len: usize,
    ) -> bool;

    /// Set account nonce (for pre-state setup)
    ///
    /// # Parameters
    /// - `address_bytes`: 20-byte account address
    /// - `nonce`: Nonce value
    ///
    /// # Returns
    /// true on success, false on failure
    pub fn evm_set_nonce(handle: *mut EvmHandle, address_bytes: *const u8, nonce: u64) -> bool;

    // ===== Added: Result introspection (logs, refunds, storage changes) =====

    /// Get number of log entries in the last execution
    pub fn evm_get_log_count(handle: *mut EvmHandle) -> usize;

    /// Get a log entry by index. Returns true on success.
    /// - `address_out`: 20-byte buffer
    /// - `topics_count_out`: number of topics returned
    /// - `topics_out`: buffer for up to 4 topics (4 * 32 bytes)
    /// - `data_len_out`: actual data length
    /// - `data_out`: data buffer
    /// - `data_max_len`: capacity of `data_out`
    pub fn evm_get_log(
        handle: *mut EvmHandle,
        index: usize,
        address_out: *mut u8,
        topics_count_out: *mut usize,
        topics_out: *mut u8,
        data_len_out: *mut usize,
        data_out: *mut u8,
        data_max_len: usize,
    ) -> bool;

    /// Get gas refund counter after execution
    pub fn evm_get_gas_refund(handle: *mut EvmHandle) -> u64;

    /// Iterate final balances after successful execution. Start the cursor at zero.
    /// Addresses can repeat. False indicates that no changes remain.
    /// - `address_out`: 20-byte buffer
    /// - `value_out`: 32-byte buffer (big-endian u256)
    pub fn evm_next_balance_change(
        handle: *mut EvmHandle,
        cursor: *mut usize,
        address_out: *mut u8,
        value_out: *mut u8,
    ) -> bool;

    /// Query final deletion for the balance entry just returned. A zero
    /// balance in a surviving account is distinct from a deleted account.
    pub fn evm_balance_account_deleted(handle: *mut EvmHandle, cursor: usize) -> bool;

    /// Check whether the account reported by the previous balance change
    /// survives on a pre-Spurious Dragon fork. Pass the post-read cursor.
    pub fn evm_legacy_touch_survives(handle: *mut EvmHandle, cursor: usize) -> bool;

    /// Iterate nonce changes and runtime deposits from cursor zero. Supply a
    /// 20-byte address and distinct writable outputs. An address can repeat.
    /// Only deposits set deployed_out, including those with an empty runtime.
    pub fn evm_next_contract_change(
        handle: *mut EvmHandle,
        cursor: *mut usize,
        address_out: *mut u8,
        nonce_out: *mut u64,
        deployed_out: *mut bool,
        code_len_out: *mut usize,
    ) -> bool;

    /// Pass the post-deposit cursor and an exact-size writable buffer before
    /// resetting or changing the handle. Returns false on a mismatched entry.
    pub fn evm_copy_deployed_code(
        handle: *mut EvmHandle,
        cursor: usize,
        buffer: *mut u8,
        buffer_len: usize,
    ) -> bool;

    /// Get number of storage changes (entries present in storage map)
    pub fn evm_get_storage_change_count(handle: *mut EvmHandle) -> usize;

    /// Get storage change by index. Returns true on success.
    /// - `address_out`: 20-byte buffer
    /// - `slot_out`: 32-byte buffer (big-endian u256)
    /// - `value_out`: 32-byte buffer (big-endian u256)
    pub fn evm_get_storage_change(
        handle: *mut EvmHandle,
        index: usize,
        address_out: *mut u8,
        slot_out: *mut u8,
        value_out: *mut u8,
    ) -> bool;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_and_explicit_detach_clear_block_hash_loader() {
        unsafe extern "C" fn load(_: *mut std::ffi::c_void, n: u64, out: *mut [u8; 32]) -> bool {
            // SAFETY: the native callback provides an exclusive 32-byte output.
            unsafe { *out = [0xa5; 32] };
            n == 0
        }

        let zeros = [0u8; 32];
        let code = [0x5f, 0x40, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3];
        let null = std::ptr::null_mut();
        // SAFETY: the handle is exclusively owned, all input buffers outlive
        // execution, and the callback ignores its null context.
        unsafe {
            let handle = evm_create(b"Cancun".as_ptr(), 6, 0);
            assert!(!handle.is_null());
            let execute = || {
                let z = zeros.as_ptr();
                assert!(evm_set_bytecode(handle, code.as_ptr(), code.len()));
                assert!(evm_set_execution_context(handle, 100_000, z, z, z, z, 0));
                evm_set_blockchain_context(handle, z, 1, 0, z, z, z, 30_000_000, z, z);
                assert!(evm_execute(handle) && evm_is_success(handle));
                let mut out = [0xff; 32];
                assert_eq!(evm_get_output(handle, out.as_mut_ptr(), out.len()), 32);
                out
            };
            assert!(evm_set_block_hash_loader(handle, Some(load), null));
            assert_eq!(execute(), [0xa5; 32]);
            evm_reset(handle);
            assert_eq!(execute(), [0; 32]);
            evm_reset(handle);
            assert!(evm_set_block_hash_loader(handle, Some(load), null));
            assert!(evm_set_block_hash_loader(handle, None, null));
            assert_eq!(execute(), [0; 32]);
            evm_destroy(handle);
        }
    }

    fn assert_deployment_tag(code: &[u8], gas: i64, occupied: bool, expected: u8) {
        // SAFETY: the handle is exclusively owned until destruction. All
        // buffers outlive synchronous execution and the following reset.
        unsafe {
            let h = evm_create(b"Cancun".as_ptr(), 6, 0);
            assert!(!h.is_null());
            let zeros = [0u8; 32];
            let z = zeros.as_ptr();
            let target = revm::primitives::Address::ZERO.create(0);
            assert!(evm_set_bytecode(h, code.as_ptr(), code.len()));
            assert!(evm_set_execution_context(
                h,
                gas,
                z,
                target.as_ptr(),
                z,
                z,
                0
            ));
            evm_set_blockchain_context(h, z, 1, 0, z, z, z, 30_000_000, z, z);
            if occupied {
                assert!(evm_set_nonce(h, target.as_ptr(), 1));
            }
            assert!(!evm_execute_create(h));
            assert!(evm_has_result(h));
            assert_eq!(evm_halt_reason(h), expected);
            assert_eq!(evm_completion_opcode(h), 256);
            assert_eq!(evm_get_gas_remaining(h), 0);
            evm_reset(h);
            assert!(!evm_has_result(h));
            assert_eq!(evm_halt_reason(h), 0);
            evm_destroy(h);
        }
    }

    #[test]
    fn deployment_tag_collision() {
        assert_deployment_tag(&[0xfe], 1000, true, 12);
    }

    #[test]
    fn deployment_tag_prefix() {
        assert_deployment_tag(
            &[0x60, 0xef, 0x5f, 0x53, 0x60, 1, 0x5f, 0xf3],
            1000,
            false,
            13,
        );
    }

    #[test]
    fn deployment_tag_size() {
        assert_deployment_tag(&[0x61, 0x60, 1, 0x5f, 0xf3], 10000, false, 14);
    }

    #[test]
    fn deployment_tag_deposit() {
        assert_deployment_tag(&[0x60, 1, 0x5f, 0xf3], 207, false, 7);
    }

    #[test]
    fn deployment_tag_invalid() {
        assert_deployment_tag(&[0xfe], 1000, false, 1);
    }

    #[test]
    fn deployment_tag_stack() {
        assert_deployment_tag(&[0x50], 1000, false, 3);
    }

    #[test]
    fn deployment_tag_memory() {
        assert_deployment_tag(&[0x63, 1, 0, 0, 0, 0x51], 1000, false, 8);
    }

    #[test]
    fn deployment_tag_copy() {
        assert_deployment_tag(&[0x60, 1, 0x5f, 0x5f, 0x3e], 1000, false, 10);
    }

    #[test]
    fn deployment_tag_jump() {
        assert_deployment_tag(&[0x5f, 0x56], 1000, false, 2);
    }

    #[test]
    fn deployment_tag_explicit_revert() {
        assert_deployment_tag(&[0x5f, 0x5f, 0xfd], 4, false, 0);
    }

    #[test]
    fn deployment_tag_unknown() {
        assert_deployment_tag(&[0x0c], 1000, false, 5);
    }

    #[test]
    fn identity_halt_resets_before_exact_budget_retry() {
        // SAFETY: a single owned handle, with all buffers live through reset.
        unsafe {
            let h = evm_create(b"Cancun".as_ptr(), 6, 0);
            assert!(!h.is_null());
            let zeros = [0u8; 32];
            let z = zeros.as_ptr();
            let target = revm::primitives::Address::with_last_byte(4);
            for (budget, ok) in [(14, false), (15, true), (16, true), (0, false)] {
                assert!(evm_set_bytecode(h, [0xfe].as_ptr(), 1));
                assert!(evm_set_execution_context(
                    h,
                    budget,
                    z,
                    target.as_ptr(),
                    z,
                    z,
                    0
                ));
                evm_set_blockchain_context(h, z, 1, 0, z, z, z, 30_000_000, z, z);
                assert_eq!(evm_execute(h), ok);
                assert!(evm_has_result(h));
                assert_eq!(evm_halt_reason(h), if ok { 0 } else { 15 });
                assert_eq!(evm_completion_opcode(h), if ok { 0xf3 } else { 256 });
                assert_eq!(evm_get_gas_remaining(h), if budget == 16 { 1 } else { 0 });
                evm_reset(h);
                assert!(!evm_has_result(h));
                assert_eq!(evm_halt_reason(h), 0);
            }
            evm_destroy(h);
        }
    }

    fn assert_halt_tag(code: &[u8], expected: u8) {
        assert_halt_budget(code, 100_000, expected);
    }

    fn assert_halt_budget(code: &[u8], budget: i64, expected: u8) {
        // SAFETY: each test owns one handle. All input buffers remain
        // readable until after the synchronous call and reset.
        unsafe {
            let h = evm_create(b"Cancun".as_ptr(), 6, 0);
            assert!(!h.is_null());
            let zeros = [0u8; 32];
            let z = zeros.as_ptr();
            assert_eq!(evm_halt_reason(h), 0);
            assert!(evm_set_bytecode(h, code.as_ptr(), code.len()));
            assert!(evm_set_execution_context(h, budget, z, z, z, z, 0));
            evm_set_blockchain_context(h, z, 1, 0, z, z, z, 30_000_000, z, z);
            assert!(!evm_execute(h));
            assert!(evm_has_result(h));
            assert_eq!(evm_halt_reason(h), expected);
            assert_eq!(evm_completion_opcode(h), 256);
            if expected != 0 {
                assert_eq!(evm_get_gas_remaining(h), 0);
            }
            evm_reset(h);
            assert_eq!(evm_halt_reason(h), 0);
            evm_destroy(h);
        }
    }

    #[test]
    fn copy_halt_empty_buffer() {
        assert_halt_tag(&[0x60, 1, 0x5f, 0x5f, 0x3e], 10);
    }

    #[test]
    fn copy_halt_empty_past_end() {
        assert_halt_tag(&[0x5f, 0x60, 1, 0x5f, 0x3e], 10);
    }

    #[test]
    fn copy_halt_wide_source() {
        assert_halt_tag(&[0x5f, 0x5f, 0x19, 0x5f, 0x3e], 10);
    }

    #[test]
    fn copy_halt_wide_length() {
        assert_halt_tag(&[0x5f, 0x19, 0x5f, 0x5f, 0x3e], 11);
    }

    #[test]
    fn copy_halt_length_first() {
        assert_halt_tag(&[0x5f, 0x19, 0x5f, 0x19, 0x5f, 0x3e], 11);
    }

    #[test]
    fn copy_halt_source_before_destination() {
        assert_halt_tag(&[0x60, 1, 0x5f, 0x5f, 0x19, 0x3e], 10);
    }

    #[test]
    fn copy_halt_after_store() {
        assert_halt_tag(&[0x60, 1, 0x5f, 0x55, 0x60, 1, 0x5f, 0x5f, 0x3e], 10);
    }

    #[test]
    fn copy_halt_after_log() {
        assert_halt_tag(&[0x5f, 0x5f, 0xa0, 0x60, 1, 0x5f, 0x5f, 0x3e], 10);
    }

    #[test]
    fn copy_halt_short_stack() {
        assert_halt_tag(&[0x5f, 0x5f, 0x3e], 3);
    }

    #[test]
    fn copy_halt_bounds_before_gas() {
        assert_halt_budget(&[0x60, 1, 0x5f, 0x5f, 0x3e], 7, 10);
    }

    #[test]
    fn copy_halt_empty_below_base_cost() {
        assert_halt_budget(&[0x5f, 0x5f, 0x5f, 0x3e], 8, 7);
    }

    #[test]
    fn halt_clz_charge_precedes_activation_check() {
        assert_halt_budget(&[0x1e], 4, 7);
        assert_halt_budget(&[0x1e], 5, 6);
        // A preceding PUSH0 uses two gas.
        assert_halt_budget(&[0x5f, 0x1e], 6, 7);
        assert_halt_budget(&[0x5f, 0x1e], 7, 6);
    }

    #[test]
    fn halt_budget_push1() {
        assert_halt_budget(&[0x60, 0x01], 2, 7);
    }
    #[test]
    fn halt_budget_sload_cold() {
        assert_halt_budget(&[0x5f, 0x54], 2101, 7);
    }
    #[test]
    fn halt_budget_sstore_sentry() {
        assert_halt_budget(&[0x5f, 0x5f, 0x55], 2304, 9);
    }
    #[test]
    fn halt_budget_sstore_cold() {
        assert_halt_budget(&[0x60, 0x01, 0x5f, 0x55], 22104, 7);
    }
    #[test]
    fn halt_budget_mload_base() {
        assert_halt_budget(&[0x5f, 0x51], 4, 7);
    }
    #[test]
    fn halt_budget_mload_expand() {
        assert_halt_budget(&[0x5f, 0x51], 7, 8);
    }
    #[test]
    fn halt_budget_return_expand() {
        assert_halt_budget(&[0x60, 0x01, 0x5f, 0xf3], 7, 8);
    }
    #[test]
    fn halt_budget_revert_expand() {
        assert_halt_budget(&[0x60, 0x01, 0x5f, 0xfd], 7, 8);
    }
    #[test]
    fn halt_budget_copy_word() {
        assert_halt_budget(&[0x60, 0x01, 0x5f, 0x5f, 0x37], 12, 7);
    }
    #[test]
    fn halt_budget_mcopy_expand() {
        assert_halt_budget(&[0x60, 0x01, 0x5f, 0x5f, 0x5e], 15, 8);
    }
    #[test]
    fn halt_budget_log_expand() {
        assert_halt_budget(&[0x60, 0x01, 0x5f, 0xa0], 388, 8);
    }
    #[test]
    fn halt_budget_call_expand() {
        assert_halt_budget(
            &[0x60, 0x01, 0x5f, 0x5f, 0x5f, 0x5f, 0x5f, 0x5f, 0xf1],
            17,
            8,
        );
    }
    #[test]
    fn halt_budget_after_store() {
        assert_halt_budget(&[0x60, 0x01, 0x5f, 0x55, 0x60, 0x02], 22107, 7);
    }

    #[test]
    fn halt_invalid() {
        assert_halt_tag(&[0xfe], 1);
    }
    #[test]
    fn halt_jump_to_push_data() {
        assert_halt_tag(&[0x60, 1, 0x56], 2);
    }
    #[test]
    fn halt_empty_pop() {
        assert_halt_tag(&[0x50], 3);
    }
    #[test]
    fn halt_full_dup() {
        let mut code = vec![0x5f; 1024];
        code.push(0x80);
        assert_halt_tag(&code, 4);
    }
    #[test]
    fn halt_revert_has_no_tag() {
        assert_halt_tag(&[0x5f, 0x5f, 0xfd], 0);
    }
    #[test]
    fn halt_low_gap() {
        assert_halt_tag(&[0xc], 5);
    }
    #[test]
    fn halt_reserved_system() {
        assert_halt_tag(&[0xfb], 5);
    }
    #[test]
    fn halt_reserved_eof() {
        assert_halt_tag(&[0xef], 5);
    }
    #[test]
    fn halt_jump_over_invalid() {
        assert_halt_tag(&[0x60, 0x4, 0x56, 0xfe, 0x5b, 0xc], 5);
    }
    #[test]
    fn halt_push_operand_not_executed() {
        assert_halt_tag(&[0x60, 0xfe, 0xc], 5);
    }
    #[test]
    fn halt_after_sstore() {
        assert_halt_tag(&[0x60, 0x1, 0x5f, 0x55, 0xf], 5);
    }
    #[test]
    fn halt_after_log() {
        assert_halt_tag(&[0x5f, 0x5f, 0xa0, 0xaa], 5);
    }
    #[test]
    fn halt_after_transient_write() {
        assert_halt_tag(&[0x5f, 0x5f, 0x5d, 0xe1], 5);
    }
    #[test]
    fn halt_clz_before_osaka() {
        assert_halt_tag(&[0x1e], 6);
    }
    #[test]
    fn halt_clz_with_operand() {
        assert_halt_tag(&[0x5f, 0x1e], 6);
    }
    #[test]
    fn halt_clz_after_store() {
        assert_halt_tag(&[0x5f, 0x5f, 0x55, 0x1e], 6);
    }
    #[test]
    fn halt_non_jump_overflow_is_not_invalid_jump() {
        assert_halt_tag(&[0x60, 1, 0x5f, 0x19, 0xf3], 11);
    }

    #[test]
    fn completion_is_scoped_to_one_successful_call() {
        // SAFETY: all buffers outlive each synchronous call. The handle is
        // exclusively owned until destroyed after the final reset.
        unsafe {
            let h = evm_create(b"Cancun".as_ptr(), 6, 0);
            assert!(!h.is_null());
            let zeros = [0u8; 32];
            let z = zeros.as_ptr();
            for (code, expected) in [
                (&[0x00][..], 0),
                (&[0x5f, 0x5f, 0xf3][..], 0xf3),
                (&[0x5f, 0x5f, 0xfd][..], 256),
                (&[0x33, 0xff][..], 0xff),
                (&[0xfe][..], 256),
            ] {
                assert_eq!(evm_completion_opcode(h), 256);
                assert!(evm_set_bytecode(h, code.as_ptr(), code.len()));
                assert!(evm_set_execution_context(h, 100_000, z, z, z, z, 0));
                evm_set_blockchain_context(h, z, 1, 0, z, z, z, 30_000_000, z, z);
                assert_eq!(evm_execute(h), expected != 256);
                assert_eq!(evm_completion_opcode(h), expected);
                evm_reset(h);
            }
            assert_eq!(evm_completion_opcode(h), 256);
            evm_destroy(h);
        }
    }

    #[test]
    fn test_ffi_create_destroy() {
        unsafe {
            let handle = evm_create(b"Cancun".as_ptr(), 6, 0);
            assert!(!handle.is_null(), "Failed to create EVM handle");
            evm_destroy(handle);
        }
    }

    mod output_halts {
        use super::{assert_halt_budget, assert_halt_tag};

        const MEMORY: u8 = 8;
        const INVALID_OPERAND: u8 = 11;

        #[test]
        fn revert_offset_is_invalid_even_after_writing_storage() {
            assert_halt_tag(
                &[0x60, 1, 0x5f, 0x55, 0x60, 1, 0x5f, 0x19, 0xfd],
                INVALID_OPERAND,
            );
        }

        #[test]
        fn return_length_does_not_truncate_to_a_host_word() {
            assert_halt_tag(&[0x5f, 0x19, 0x5f, 0xf3], INVALID_OPERAND);
        }

        #[test]
        fn revert_length_does_not_truncate_to_a_host_word() {
            assert_halt_tag(&[0x5f, 0x19, 0x5f, 0xfd], INVALID_OPERAND);
        }

        #[test]
        fn return_end_one_past_the_native_limit() {
            assert_halt_tag(&[0x60, 1, 0x63, 0xff, 0xff, 0xff, 0xff, 0xf3], MEMORY);
        }

        #[test]
        fn revert_end_beyond_the_native_limit() {
            assert_halt_tag(&[0x60, 2, 0x63, 0xff, 0xff, 0xff, 0xff, 0xfd], MEMORY);
        }

        #[test]
        fn invalid_offset_precedes_unaffordable_return_expansion() {
            assert_halt_tag(&[0x64, 1, 0, 0, 0, 0, 0x5f, 0x19, 0xf3], INVALID_OPERAND);
        }

        #[test]
        fn return_expansion_pays_for_the_second_word() {
            assert_halt_budget(&[0x60, 33, 0x5f, 0xf3], 10, MEMORY);
        }

        #[test]
        fn revert_expansion_pays_for_the_second_word() {
            assert_halt_budget(&[0x60, 33, 0x5f, 0xfd], 10, MEMORY);
        }

        #[test]
        fn empty_revert_keeps_its_unclassified_tag() {
            assert_halt_budget(&[0x5f, 0x5f, 0x19, 0xfd], 7, 0);
        }

        #[test]
        fn revert_missing_length_precedes_invalid_offset() {
            assert_halt_tag(&[0x5f, 0x19, 0xfd], 3);
        }
    }

    mod log_halts {
        use super::{assert_halt_budget, assert_halt_tag};

        const UNDERFLOW: u8 = 3;
        const BASIC: u8 = 7;
        const MEMORY: u8 = 8;
        const INVALID_OPERAND: u8 = 11;

        #[test]
        fn missing_length_precedes_offset_conversion() {
            assert_halt_tag(&[0x5f, 0x19, 0xa0], UNDERFLOW);
        }

        #[test]
        fn length_conversion_precedes_missing_topics_and_charge() {
            assert_halt_budget(&[0x5f, 0x19, 0x5f, 0xa4], 7, INVALID_OPERAND);
        }

        #[test]
        fn overflowing_data_charge_cannot_wrap_to_zero() {
            // 2^61 bytes at 8 gas per byte.
            assert_halt_tag(&[0x67, 0x20, 0, 0, 0, 0, 0, 0, 0, 0x5f, 0xa0], BASIC);
        }

        #[test]
        fn empty_event_still_pays_topic_cost() {
            assert_halt_budget(&[0x5f, 0x5f, 0x5f, 0x19, 0xa1], 758, BASIC);
        }

        #[test]
        fn exact_charge_for_empty_event_reaches_topic_underflow() {
            assert_halt_budget(&[0x5f, 0x5f, 0x19, 0xa1], 757, UNDERFLOW);
        }

        #[test]
        fn insufficient_byte_charge_masks_invalid_offset() {
            assert_halt_budget(&[0x60, 1, 0x5f, 0x19, 0xa0], 390, BASIC);
        }

        #[test]
        fn exact_byte_charge_exposes_invalid_offset() {
            assert_halt_budget(&[0x60, 1, 0x5f, 0x19, 0xa0], 391, INVALID_OPERAND);
        }

        #[test]
        fn representable_offset_beyond_native_space_needs_expansion() {
            assert_halt_tag(&[0x60, 1, 0x64, 1, 0, 0, 0, 0, 0xa0], MEMORY);
        }

        #[test]
        fn saturated_end_never_wraps_into_the_first_word() {
            assert_halt_tag(
                &[0x60, 2, 0x67, 255, 255, 255, 255, 255, 255, 255, 255, 0xa0],
                MEMORY,
            );
        }

        #[test]
        fn expansion_precedes_missing_fourth_topic() {
            assert_halt_budget(&[0x5f, 0x5f, 0x5f, 0x60, 1, 0x5f, 0xa4], 1896, MEMORY);
        }
    }

    mod hash_halts {
        use super::{assert_halt_budget, assert_halt_tag};
        const UNDERFLOW: u8 = 3;
        const BASIC: u8 = 7;
        const MEMORY: u8 = 8;
        const INVALID_OPERAND: u8 = 11;

        #[test]
        fn missing_length_precedes_offset_validation() {
            assert_halt_tag(&[0x5f, 0x19, 0x20], UNDERFLOW);
        }

        #[test]
        fn invalid_length_before_base_charge() {
            assert_halt_budget(&[0x5f, 0x19, 0x5f, 0x20], 7, INVALID_OPERAND);
        }

        #[test]
        fn empty_input_still_pays_thirty() {
            assert_halt_budget(&[0x5f, 0x5f, 0x19, 0x20], 36, BASIC);
        }

        #[test]
        fn full_width_length_does_not_wrap_during_rounding() {
            assert_halt_tag(
                &[0x67, 255, 255, 255, 255, 255, 255, 255, 255, 0x5f, 0x20],
                BASIC,
            );
        }

        #[test]
        fn thirty_three_bytes_need_two_words() {
            assert_halt_budget(&[0x60, 33, 0x5f, 0x20], 46, BASIC);
        }

        #[test]
        fn word_charge_precedes_offset_validation() {
            assert_halt_budget(&[0x60, 32, 0x5f, 0x19, 0x20], 43, BASIC);
        }

        #[test]
        fn paid_word_charge_exposes_invalid_offset() {
            assert_halt_budget(&[0x60, 32, 0x5f, 0x19, 0x20], 44, INVALID_OPERAND);
        }

        #[test]
        fn host_offset_beyond_frame_exhausts_memory() {
            assert_halt_tag(&[0x60, 1, 0x64, 1, 0, 0, 0, 0, 0x20], MEMORY);
        }

        #[test]
        fn unaligned_word_requires_second_memory_word() {
            assert_halt_budget(&[0x60, 32, 0x60, 1, 0x20], 47, MEMORY);
        }

        #[test]
        fn saturated_end_is_not_an_empty_range() {
            assert_halt_tag(
                &[0x60, 1, 0x67, 255, 255, 255, 255, 255, 255, 255, 255, 0x20],
                MEMORY,
            );
        }
    }

    mod creation_halts {
        use super::{assert_deployment_tag, assert_halt_budget, assert_halt_tag};

        const STACK: u8 = 3;
        const BASIC: u8 = 7;
        const MEMORY: u8 = 8;
        const INVALID_OPERAND: u8 = 11;
        const INITCODE_LIMIT: u8 = 16;

        #[test]
        fn create_rejects_the_first_oversized_byte() {
            assert_halt_tag(&[0x61, 0xc0, 1, 0x5f, 0x5f, 0xf0], INITCODE_LIMIT);
        }

        #[test]
        fn constructor_exposes_the_same_limit_tag() {
            assert_deployment_tag(
                &[0x5f, 0x61, 0xc0, 1, 0x5f, 0x5f, 0xf5],
                100_000,
                false,
                INITCODE_LIMIT,
            );
        }

        #[test]
        fn limit_precedes_missing_salt_and_word_cost() {
            assert_halt_budget(&[0x61, 0xc0, 1, 0x5f, 0x5f, 0xf5], 7, INITCODE_LIMIT);
        }

        #[test]
        fn wide_length_precedes_limit_and_salt() {
            assert_halt_tag(&[0x5f, 0x19, 0x5f, 0x5f, 0xf5], INVALID_OPERAND);
        }

        #[test]
        fn empty_input_skips_offset_and_requires_salt() {
            assert_halt_tag(&[0x5f, 0x5f, 0x19, 0x5f, 0xf5], STACK);
        }

        #[test]
        fn initcode_word_fee_precedes_offset() {
            // PUSH1, PUSH0, NOT and PUSH0 cost ten. 33 bytes cost four.
            assert_halt_budget(&[0x60, 33, 0x5f, 0x19, 0x5f, 0xf0], 13, BASIC);
        }

        #[test]
        fn fully_paid_initcode_exposes_invalid_offset() {
            assert_halt_budget(&[0x60, 33, 0x5f, 0x19, 0x5f, 0xf0], 14, INVALID_OPERAND);
        }

        #[test]
        fn end_beyond_a_host_index_fails_memory() {
            assert_halt_tag(
                &[
                    0x60, 1, 0x67, 255, 255, 255, 255, 255, 255, 255, 255, 0x5f, 0xf0,
                ],
                MEMORY,
            );
        }

        #[test]
        fn exact_initcode_limit_charges_for_expansion() {
            // Seven gas for pushes and 1536 words at two gas per word.
            assert_halt_budget(&[0x61, 0xc0, 0, 0x5f, 0x5f, 0xf0], 3079, MEMORY);
        }

        #[test]
        fn create2_checks_expansion_before_missing_salt() {
            assert_halt_budget(&[0x60, 1, 0x5f, 0x5f, 0xf5], 9, MEMORY);
        }
    }

    mod call_range_halts {
        use super::{assert_deployment_tag, assert_halt_budget, assert_halt_tag};

        const STACK: u8 = 3;
        const BASIC: u8 = 7;
        const MEMORY: u8 = 8;
        const OPERAND: u8 = 11;

        // PUSH0, NOT encodes a full-width operand. Arguments are ordered
        // output length, output offset, input length, input offset, then
        // optional value, target and forwarded gas.
        #[test]
        fn call_input_offset() {
            assert_halt_tag(
                &[0x5f, 0x5f, 0x60, 1, 0x5f, 0x19, 0x5f, 0x5f, 0x5f, 0xf1],
                OPERAND,
            );
        }

        #[test]
        fn callcode_input_length() {
            assert_halt_tag(
                &[0x5f, 0x5f, 0x5f, 0x19, 0x5f, 0x5f, 0x5f, 0x5f, 0xf2],
                OPERAND,
            );
        }

        #[test]
        fn delegatecall_output_offset() {
            assert_halt_tag(
                &[0x60, 1, 0x5f, 0x19, 0x5f, 0x5f, 0x5f, 0x5f, 0xf4],
                OPERAND,
            );
        }

        #[test]
        fn staticcall_output_length_in_constructor() {
            assert_deployment_tag(
                &[0x5f, 0x19, 0x5f, 0x5f, 0x5f, 0x5f, 0x5f, 0xfa],
                100_000,
                false,
                OPERAND,
            );
        }

        #[test]
        fn missing_stack_word_precedes_operand_checks() {
            assert_halt_tag(&[0x5f, 0x19, 0x5f, 0x5f, 0x5f, 0x5f, 0xfa], STACK);
        }

        #[test]
        fn input_memory_exhaustion_masks_bad_output_length() {
            // 16 gas for pushes and NOT, two left for the first word.
            assert_halt_budget(
                &[0x5f, 0x19, 0x5f, 0x60, 1, 0x5f, 0x5f, 0x5f, 0xfa],
                18,
                MEMORY,
            );
        }

        #[test]
        fn paid_input_exposes_bad_output_length() {
            assert_halt_budget(
                &[0x5f, 0x19, 0x5f, 0x60, 1, 0x5f, 0x5f, 0x5f, 0xfa],
                19,
                OPERAND,
            );
        }

        #[test]
        fn empty_input_ignores_wide_offset_before_output_expansion() {
            assert_halt_budget(
                &[0x60, 1, 0x5f, 0x5f, 0x5f, 0x19, 0x5f, 0x5f, 0xf4],
                16,
                MEMORY,
            );
        }

        #[test]
        fn empty_output_ignores_wide_offset_before_account_charge() {
            assert_halt_budget(&[0x5f, 0x5f, 0x19, 0x5f, 0x5f, 0x5f, 0x5f, 0xfa], 15, BASIC);
        }

        #[test]
        fn adjacent_words_require_incremental_expansion() {
            // 15 gas for pushes. First word needs three and so does the second.
            assert_halt_budget(
                &[0x60, 1, 0x60, 32, 0x60, 1, 0x5f, 0x5f, 0x5f, 0xfa],
                20,
                MEMORY,
            );
        }
    }
}
