//! C ABI v4 declarations from Guillotine 53dcb8f5.
#![allow(non_snake_case)]
#[repr(C)]
pub struct EvmHandle {
    _private: [u8; 0],
}
#[repr(C)]
pub struct BytecodeHandle {
    _private: [u8; 0],
}
pub type EvmConfiguration = u8;
pub type CFusionType = u8;
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct LogEntry {
    pub address: [u8; 20],
    pub topics: *const [u8; 32],
    pub topics_len: usize,
    pub data: *const u8,
    pub data_len: usize,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SelfDestructRecord {
    pub contract: [u8; 20],
    pub beneficiary: [u8; 20],
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct StorageAccessRecord {
    pub address: [u8; 20],
    pub slot: [u8; 32],
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct EvmResult {
    pub success: bool,
    pub gas_left: u64,
    pub output: *const u8,
    pub output_len: usize,
    pub error_message: *const std::ffi::c_char,
    pub logs: *const LogEntry,
    pub logs_len: usize,
    pub selfdestructs: *const SelfDestructRecord,
    pub selfdestructs_len: usize,
    pub accessed_addresses: *const [u8; 20],
    pub accessed_addresses_len: usize,
    pub accessed_storage: *const StorageAccessRecord,
    pub accessed_storage_len: usize,
    pub created_address: [u8; 20],
    pub has_created_address: bool,
    pub trace_json: *const u8,
    pub trace_json_len: usize,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CallParams {
    pub caller: [u8; 20],
    pub to: [u8; 20],
    pub value: [u8; 32],
    pub input: *const u8,
    pub input_len: usize,
    pub gas: u64,
    pub call_type: u8,
    pub salt: [u8; 32],
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BlockInfoFFI {
    pub number: u64,
    pub timestamp: u64,
    pub gas_limit: u64,
    pub coinbase: [u8; 20],
    pub base_fee: u64,
    pub chain_id: u64,
    pub difficulty: u64,
    pub prev_randao: [u8; 32],
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AccountStateFFI {
    pub address: [u8; 20],
    pub balance: [u8; 32],
    pub nonce: u64,
    pub code: *const u8,
    pub code_len: usize,
    pub storage_keys: *const [u8; 32],
    pub storage_values: *const [u8; 32],
    pub storage_count: usize,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct StateDumpFFI {
    pub accounts: *const AccountStateFFI,
    pub accounts_count: usize,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GuillotineHostAccount {
    pub balance: [u8; 32],
    pub nonce: u64,
    pub exists: bool,
}
#[repr(C)]
pub struct GuillotineHostVTable {
    pub get_account:
        unsafe extern "C" fn(*mut std::ffi::c_void, *const u8, *mut GuillotineHostAccount) -> bool,
    pub get_storage:
        unsafe extern "C" fn(*mut std::ffi::c_void, *const u8, *const u8, *mut u8) -> bool,
    pub get_code: unsafe extern "C" fn(*mut std::ffi::c_void, *const u8, *mut u8, usize) -> usize,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TxParamsFFI {
    pub tx_type: u8,
    pub from: [u8; 20],
    pub to: [u8; 20],
    pub has_to: bool,
    pub nonce: u64,
    pub has_nonce: bool,
    pub gas_limit: u64,
    pub value: [u8; 32],
    pub gas_price: [u8; 32],
    pub max_fee_per_gas: [u8; 32],
    pub has_max_fee: bool,
    pub max_priority_fee_per_gas: [u8; 32],
    pub input: *const u8,
    pub input_len: usize,
    pub disable_balance_check: bool,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AccessListEntryFFI {
    pub address: [u8; 20],
    pub storage_keys: *const [u8; 32],
    pub storage_keys_len: usize,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AuthorizationFFI {
    pub chain_id: u64,
    pub address: [u8; 20],
    pub nonce: u64,
    pub y_parity: u8,
    pub r: [u8; 32],
    pub s: [u8; 32],
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CBasicBlock {
    pub start: u32,
    pub end: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CFusionInfo {
    pub fusion_type: CFusionType,
    pub original_length: u32,
    pub folded_value_low: u64,
    pub folded_value_high: u64,
    pub folded_value_extra_high: u64,
    pub folded_value_top: u64,
    pub count: u8,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CJumpFusion {
    pub source_pc: u32,
    pub target_pc: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CAdvancedFusion {
    pub pc: u32,
    pub info: CFusionInfo,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CBytecodeAnalysis {
    pub push_pcs: *mut u32,
    pub push_pcs_count: u32,
    pub jumpdests: *mut u32,
    pub jumpdests_count: u32,
    pub basic_blocks: *mut CBasicBlock,
    pub basic_blocks_count: u32,
    pub jump_fusions: *mut CJumpFusion,
    pub jump_fusions_count: u32,
    pub advanced_fusions: *mut CAdvancedFusion,
    pub advanced_fusions_count: u32,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct COpcodeInfo {
    pub gas_cost: u16,
    pub stack_inputs: u8,
    pub stack_outputs: u8,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GuillotineExecutionOptions {
    pub struct_size: u32,
    pub enable_cold_tier0: bool,
    pub enable_jit: bool,
    pub enable_fusion: bool,
    pub jit_hot_threshold: u32,
    pub cold_tier0_osr_gas: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GuillotineJitStats {
    pub native_frames: u64,
    pub interpreted_frames: u64,
    pub unhashed_frames: u64,
    pub compile_failures: u64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GuillotineBlockTx {
    pub params: TxParamsFFI,
    pub access_list: *const AccessListEntryFFI,
    pub access_list_len: usize,
    pub blob_hashes: *const [u8; 32],
    pub blob_hashes_len: usize,
    pub max_fee_per_blob_gas: *const u8,
    pub authorizations: *const AuthorizationFFI,
    pub authorizations_len: usize,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GuillotineBlockTxResult {
    pub success: bool,
    pub gas_used: u64,
    pub gas_left: u64,
    pub output: *const u8,
    pub output_len: usize,
    pub logs: *const LogEntry,
    pub logs_len: usize,
    pub created_address: [u8; 20],
    pub has_created_address: bool,
}
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GuillotineBlockResult {
    pub results: *const GuillotineBlockTxResult,
    pub results_len: usize,
    pub gas_used: u64,
    pub threads: u32,
    pub executions: u64,
    pub reexecutions: u64,
    pub validations: u64,
}
unsafe extern "C" {
    pub fn guillotine_init();
    pub fn guillotine_cleanup();
    pub fn guillotine_evm_create_with_config(
        block_info_ptr: *const BlockInfoFFI,
        config: EvmConfiguration,
    ) -> *mut EvmHandle;
    pub fn guillotine_evm_create(block_info_ptr: *const BlockInfoFFI) -> *mut EvmHandle;
    pub fn guillotine_evm_create_mainnet(block_info_ptr: *const BlockInfoFFI) -> *mut EvmHandle;
    pub fn guillotine_evm_create_tracing(block_info_ptr: *const BlockInfoFFI) -> *mut EvmHandle;
    pub fn guillotine_evm_create_test(block_info_ptr: *const BlockInfoFFI) -> *mut EvmHandle;
    pub fn guillotine_evm_destroy(handle: *mut EvmHandle);
    pub fn guillotine_evm_destroy_tracing(handle: *mut EvmHandle);
    pub fn guillotine_set_balance(
        handle: *mut EvmHandle,
        address: *const u8,
        balance: *const u8,
    ) -> bool;
    pub fn guillotine_set_balance_tracing(
        handle: *mut EvmHandle,
        address: *const u8,
        balance: *const u8,
    ) -> bool;
    pub fn guillotine_set_nonce(handle: *mut EvmHandle, address: *const u8, nonce: u64) -> bool;
    pub fn guillotine_set_nonce_tracing(
        handle: *mut EvmHandle,
        address: *const u8,
        nonce: u64,
    ) -> bool;
    pub fn guillotine_set_code(
        handle: *mut EvmHandle,
        address: *const u8,
        code: *const u8,
        code_len: usize,
    ) -> bool;
    pub fn guillotine_set_code_tracing(
        handle: *mut EvmHandle,
        address: *const u8,
        code: *const u8,
        code_len: usize,
    ) -> bool;
    pub fn guillotine_call(handle: *mut EvmHandle, params: *const CallParams) -> *mut EvmResult;
    pub fn guillotine_call_tracing(
        handle: *mut EvmHandle,
        params: *const CallParams,
    ) -> *mut EvmResult;
    pub fn guillotine_get_balance(
        handle: *mut EvmHandle,
        address: *const u8,
        balance_out: *mut u8,
    ) -> bool;
    pub fn guillotine_get_code(
        handle: *mut EvmHandle,
        address: *const u8,
        code_out: *mut *mut u8,
        len_out: *mut usize,
    ) -> bool;
    pub fn guillotine_free_code(code: *mut u8, len: usize);
    pub fn guillotine_set_storage(
        handle: *mut EvmHandle,
        address: *const u8,
        key: *const u8,
        value: *const u8,
    ) -> bool;
    pub fn guillotine_get_storage(
        handle: *mut EvmHandle,
        address: *const u8,
        key: *const u8,
        value_out: *mut u8,
    ) -> bool;
    pub fn guillotine_free_output(output: *mut u8, len: usize);
    pub fn guillotine_free_result(result: *mut EvmResult);
    pub fn guillotine_get_last_error() -> *const std::ffi::c_char;
    pub fn guillotine_simulate(handle: *mut EvmHandle, params: *const CallParams)
        -> *mut EvmResult;
    pub fn guillotine_dump_state(handle: *mut EvmHandle) -> *mut StateDumpFFI;
    pub fn guillotine_free_state_dump(dump: *mut StateDumpFFI);
    pub fn guillotine_dump_state_test(handle: *mut EvmHandle) -> *mut StateDumpFFI;
    pub fn guillotine_evm_create_call_tracer(block_info_ptr: *const BlockInfoFFI)
        -> *mut EvmHandle;
    pub fn guillotine_evm_create_with_fork(
        block_info_ptr: *const BlockInfoFFI,
        hardfork_id: u8,
    ) -> *mut EvmHandle;
    pub fn guillotine_evm_create_with_host(
        block_info_ptr: *const BlockInfoFFI,
        vtable: *const GuillotineHostVTable,
        user_ctx: *mut std::ffi::c_void,
    ) -> *mut EvmHandle;
    pub fn guillotine_set_block_info(
        handle: *mut EvmHandle,
        block_info_ptr: *const BlockInfoFFI,
    ) -> bool;
    pub fn guillotine_get_nonce(
        handle: *mut EvmHandle,
        address: *const u8,
        nonce_out: *mut u64,
    ) -> bool;
    pub fn guillotine_execute_tx(
        handle: *mut EvmHandle,
        params: *const TxParamsFFI,
    ) -> *mut EvmResult;
    pub fn guillotine_simulate_tx(
        handle: *mut EvmHandle,
        params: *const TxParamsFFI,
    ) -> *mut EvmResult;
    pub fn guillotine_set_gas_price(handle: *mut EvmHandle, gas_price: *const u8) -> bool;
    pub fn guillotine_set_blob_base_fee(handle: *mut EvmHandle, blob_base_fee: *const u8) -> bool;
    pub fn guillotine_set_block_hashes(
        handle: *mut EvmHandle,
        hashes: *const [u8; 32],
        count: usize,
    ) -> bool;
    pub fn guillotine_set_block_hash(
        handle: *mut EvmHandle,
        block_number: u64,
        hash: *const u8,
    ) -> bool;
    pub fn guillotine_set_blob_hashes(
        handle: *mut EvmHandle,
        hashes: *const [u8; 32],
        count: usize,
    ) -> bool;
    pub fn guillotine_set_max_fee_per_blob_gas(
        handle: *mut EvmHandle,
        max_fee_per_blob_gas: *const u8,
    ) -> bool;
    pub fn guillotine_set_access_list(
        handle: *mut EvmHandle,
        entries: *const AccessListEntryFFI,
        count: usize,
    ) -> bool;
    pub fn guillotine_set_authorization_list(
        handle: *mut EvmHandle,
        authorizations: *const AuthorizationFFI,
        count: usize,
    ) -> bool;
    pub fn guillotine_reset_touched(handle: *mut EvmHandle) -> bool;
    pub fn guillotine_set_trace_limits(
        handle: *mut EvmHandle,
        max_steps: u64,
        max_bytes: u64,
    ) -> bool;
    pub fn guillotine_execution_options_default(options: *mut GuillotineExecutionOptions);
    pub fn guillotine_jit_supported() -> bool;
    pub fn guillotine_evm_create_with_options(
        block_info_ptr: *const BlockInfoFFI,
        options: *const GuillotineExecutionOptions,
    ) -> *mut EvmHandle;
    pub fn guillotine_get_execution_options(
        handle: *mut EvmHandle,
        options: *mut GuillotineExecutionOptions,
    ) -> bool;
    pub fn guillotine_get_jit_stats(handle: *mut EvmHandle, stats: *mut GuillotineJitStats)
        -> bool;
    pub fn guillotine_execute_block_parallel(
        handle: *mut EvmHandle,
        txs: *const GuillotineBlockTx,
        tx_count: usize,
        threads: u32,
    ) -> *mut GuillotineBlockResult;
    pub fn guillotine_free_block_result(result: *mut GuillotineBlockResult);
}
