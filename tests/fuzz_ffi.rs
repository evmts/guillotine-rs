//! Deterministic adversarial FFI fuzz suite for `guillotine-rs`.
//!
//! Exercises 2,048+ randomized EVM bytecodes, calldata buffers, EIP-2930 access
//! lists, EIP-4844 blob versioned hashes, gas limits, hardforks, and raw C ABI
//! boundary inputs to verify zero panics, zero UB, zero memory corruption, and
//! strict `evm_reset` state isolation across consecutive calls.
//!
//! Reproducibility:
//!   FUZZ_SEED=0x6775696c6c6f7469 FUZZ_CASES=2048 cargo test --locked --test fuzz_ffi

use guillotine_rs::{guillotine_mini::ffi, EvmAdapterError, GuillotineMiniEvm};
use revm::{
    context::TxEnv,
    context_interface::transaction::{AccessList, AccessListItem},
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, Address, Bytes, TxKind, B256, U256},
    state::{AccountInfo, Bytecode},
    Context, MainContext,
};
use std::{env, ptr};

/// Deterministic SplitMix64 PRNG so any failing seed is 100% reproducible.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_usize(&mut self, upper_exclusive: usize) -> usize {
        if upper_exclusive <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % upper_exclusive
    }

    fn next_u8(&mut self) -> u8 {
        (self.next_u64() & 0xff) as u8
    }

    fn fill_bytes(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(8) {
            let word = self.next_u64().to_le_bytes();
            chunk.copy_from_slice(&word[..chunk.len()]);
        }
    }

    fn next_address(&mut self) -> Address {
        let mut raw = [0u8; 20];
        self.fill_bytes(&mut raw);
        Address::from(raw)
    }

    fn next_b256(&mut self) -> B256 {
        let mut raw = [0u8; 32];
        self.fill_bytes(&mut raw);
        B256::from(raw)
    }

    /// Generate adversarial bytecode mixing structured EVM opcode patterns
    /// (arithmetic, memory, storage, transient storage, logs, blobhash, calls,
    /// reverts, pushes) with completely arbitrary random byte sequences.
    fn next_bytecode(&mut self) -> Bytes {
        const INTERESTING_OPCODES: &[u8] = &[
            0x00, // STOP
            0x01, 0x02, 0x03, 0x04, 0x06, 0x0a, // ADD, MUL, SUB, DIV, MOD, EXP
            0x10, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1b, 0x1c, // cmp/bit/shift
            0x20, // KECCAK256
            0x30, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38, 0x3b, 0x3d, 0x3f, // env
            0x41, 0x42, 0x43, 0x45, 0x46, 0x47, 0x48, 0x49,
            0x4a, // block + BLOBHASH + BLOBBASEFEE
            0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x58, 0x59, 0x5a, 0x5b, 0x5c, 0x5d, 0x5e, 0x5f,
            0x60, 0x61, 0x63, 0x73, 0x7f, // PUSH1/2/4/20/32
            0x80, 0x81, 0x90, 0x91, // DUP/SWAP
            0xa0, 0xa1, 0xa2, 0xa3, 0xa4, // LOG0..LOG4
            0xf1, 0xf3, 0xf4, 0xfa, 0xfd,
            0xfe, // CALL, RETURN, DELEGATECALL, STATICCALL, REVERT, INVALID
        ];

        let len = self.next_usize(193);
        let mut out = Vec::with_capacity(len);
        let mode = self.next_usize(3);
        match mode {
            0 => {
                // Pure random bytes
                out.resize(len, 0);
                self.fill_bytes(&mut out);
            }
            1 => {
                // Weighted opcode stream biased toward state/FFI-exercising ops
                for _ in 0..len {
                    if self.next_usize(4) == 0 {
                        out.push(self.next_u8());
                    } else {
                        let idx = self.next_usize(INTERESTING_OPCODES.len());
                        out.push(INTERESTING_OPCODES[idx]);
                    }
                }
            }
            _ => {
                // Short stack-seeded program followed by state/log/return/revert ops
                let pushes = self.next_usize(6) + 1;
                for _ in 0..pushes {
                    out.push(0x60);
                    out.push(self.next_u8() & 0x3f);
                }
                while out.len() < len {
                    let idx = self.next_usize(INTERESTING_OPCODES.len());
                    out.push(INTERESTING_OPCODES[idx]);
                }
                out.truncate(len);
            }
        }
        Bytes::from(out)
    }

    fn next_access_list(&mut self, contract: Address, callee: Address) -> AccessList {
        let count = self.next_usize(6);
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            let addr = match self.next_usize(4) {
                0 => contract,
                1 => callee,
                _ => self.next_address(),
            };
            let key_count = self.next_usize(6);
            let mut storage_keys = Vec::with_capacity(key_count);
            for _ in 0..key_count {
                if self.next_usize(3) == 0 {
                    let mut small = [0u8; 32];
                    small[31] = self.next_u8() & 0x0f;
                    storage_keys.push(B256::from(small));
                } else {
                    storage_keys.push(self.next_b256());
                }
            }
            items.push(AccessListItem {
                address: addr,
                storage_keys,
            });
        }
        AccessList(items)
    }

    fn next_blob_hashes(&mut self) -> Vec<B256> {
        let count = self.next_usize(9);
        let mut hashes = Vec::with_capacity(count);
        for _ in 0..count {
            let mut h = self.next_b256();
            h.0[0] = 0x01; // EIP-4844 versioned hash version byte
            hashes.push(h);
        }
        hashes
    }
}

fn read_fuzz_seed() -> u64 {
    env::var("FUZZ_SEED")
        .ok()
        .and_then(|s| {
            let trimmed = s.trim();
            if let Some(hex) = trimmed.strip_prefix("0x") {
                u64::from_str_radix(hex, 16).ok()
            } else {
                trimmed.parse().ok()
            }
        })
        .unwrap_or(0x6775_696c_6c6f_7469)
}

fn read_fuzz_cases() -> usize {
    env::var("FUZZ_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n| n > 0)
        .unwrap_or(2_048)
}

type FuzzContext<DB> =
    Context<revm::context::BlockEnv, TxEnv, revm::context::CfgEnv, DB, revm::Journal<DB>, ()>;

/// Execute an isolation canary on an already-used Cancun+ adapter to prove
/// `evm_reset` cleared prior transient storage, blob hashes, and access lists.
fn assert_cancun_reset_isolation<DB>(
    evm: &mut GuillotineMiniEvm<FuzzContext<DB>>,
    canary: Address,
    expected_cold_gas: u64,
) where
    DB: revm::database_interface::Database,
    DB::Error: std::fmt::Debug,
{
    let tx = TxEnv::builder()
        .kind(TxKind::Call(canary))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .unwrap();
    let outcome = evm.transact(tx).expect("isolation canary must execute");
    assert!(
        outcome.result.is_success(),
        "canary failed: {:?}",
        outcome.result
    );
    let out = outcome.result.output().expect("canary output missing");
    assert_eq!(out.len(), 96);
    assert_eq!(&out[0..32], &[0u8; 32], "TLOAD(0) leaked across evm_reset");
    assert_eq!(
        &out[32..64],
        &[0u8; 32],
        "BLOBHASH(0) leaked across evm_reset"
    );
    assert_eq!(
        &out[64..96],
        U256::from(0x55).to_be_bytes::<32>().as_slice(),
        "SLOAD(0) did not match clean DB state"
    );
    assert_eq!(
        outcome.result.gas_used(),
        expected_cold_gas,
        "warm access-list state leaked across evm_reset"
    );
}

#[test]
fn fuzz_revm_adapter_2048_randomized_transactions() {
    let seed = read_fuzz_seed();
    let total_cases = read_fuzz_cases();
    let mut rng = Rng::new(seed);

    let specs = [
        SpecId::FRONTIER,
        SpecId::BYZANTIUM,
        SpecId::BERLIN,
        SpecId::LONDON,
        SpecId::SHANGHAI,
        SpecId::CANCUN,
        SpecId::PRAGUE,
        SpecId::OSAKA,
    ];

    let contract = address!("1000000000000000000000000000000000000000");
    let callee = address!("2000000000000000000000000000000000000000");
    let canary = address!("3000000000000000000000000000000000000000");

    // Canary bytecode (Cancun+):
    // MSTORE(0, TLOAD(0)); MSTORE(32, BLOBHASH(0)); MSTORE(64, SLOAD(0)); RETURN(0, 96)
    let canary_code = Bytecode::new_raw(Bytes::from_static(&[
        0x5f, 0x5c, 0x5f, 0x52, // TLOAD(0) -> mem[0..32]
        0x5f, 0x49, 0x60, 0x20, 0x52, // BLOBHASH(0) -> mem[32..64]
        0x5f, 0x54, 0x60, 0x40, 0x52, // SLOAD(0) -> mem[64..96]
        0x60, 0x60, 0x5f, 0xf3, // RETURN(0, 96)
    ]));

    // Measure baseline cold canary gas on a clean Cancun instance.
    let expected_cold_canary_gas = {
        let mut base_db = InMemoryDB::default();
        base_db.insert_account_info(
            canary,
            AccountInfo::default().with_code(canary_code.clone()),
        );
        base_db
            .insert_account_storage(canary, U256::ZERO, U256::from(0x55))
            .unwrap();
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .modify_block_chained(|b| b.basefee = 0)
            .with_db(base_db);
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        let tx = TxEnv::builder()
            .kind(TxKind::Call(canary))
            .gas_limit(100_000)
            .gas_price(0)
            .build()
            .unwrap();
        let res = evm.transact(tx).unwrap().result;
        assert!(res.is_success());
        res.gas_used()
    };

    let cases_per_spec = total_cases.div_ceil(specs.len());
    let mut executed = 0usize;

    for &spec in &specs {
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            canary,
            AccountInfo::default().with_code(canary_code.clone()),
        );
        db.insert_account_storage(canary, U256::ZERO, U256::from(0x55))
            .unwrap();

        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .modify_block_chained(|b| {
                b.basefee = 0;
                b.number = U256::from(20_000_000);
                b.timestamp = U256::from(1_710_338_200);
            })
            .with_db(db);
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();

        for i in 0..cases_per_spec {
            if executed >= total_cases {
                break;
            }
            executed += 1;

            let code = rng.next_bytecode();
            let callee_code = rng.next_bytecode();
            let caller = rng.next_address();
            let caller_balance = U256::from(rng.next_u64());
            let target = match rng.next_usize(10) {
                0 => {
                    // Occasionally call a precompile address 0x01..=0x0b
                    let mut p = [0u8; 20];
                    p[19] = (rng.next_usize(11) + 1) as u8;
                    Address::from(p)
                }
                _ => contract,
            };

            {
                let db_mut = &mut evm.ctx.journaled_state.database;
                db_mut.insert_account_info(
                    contract,
                    AccountInfo {
                        balance: U256::from(rng.next_u64() & 0xffff),
                        nonce: rng.next_u64() & 0xff,
                        code_hash: revm::primitives::keccak256(&code),
                        code: Some(Bytecode::new_raw(code)),
                    },
                );
                db_mut.insert_account_info(
                    callee,
                    AccountInfo {
                        balance: U256::from(rng.next_u64() & 0xffff),
                        nonce: rng.next_u64() & 0xff,
                        code_hash: revm::primitives::keccak256(&callee_code),
                        code: Some(Bytecode::new_raw(callee_code)),
                    },
                );
                db_mut.insert_account_info(
                    caller,
                    AccountInfo {
                        balance: caller_balance,
                        nonce: rng.next_u64() & 0xff,
                        ..Default::default()
                    },
                );
            }

            let calldata_len = rng.next_usize(193);
            let mut calldata = vec![0u8; calldata_len];
            rng.fill_bytes(&mut calldata);

            let gas_limit: u64 = match rng.next_usize(5) {
                0 => 0,
                1 => (rng.next_u64() % 500) + 1,
                2 => (rng.next_u64() % 50_000) + 500,
                3 => (rng.next_u64() % 500_000) + 50_000,
                _ => 1_000_000,
            };

            let access_list = rng.next_access_list(contract, callee);
            let blob_hashes = rng.next_blob_hashes();
            let value = if rng.next_usize(4) == 0 {
                U256::from(rng.next_u64() % 1_000)
            } else {
                U256::ZERO
            };

            let mut builder = TxEnv::builder()
                .caller(caller)
                .kind(TxKind::Call(target))
                .data(Bytes::from(calldata))
                .value(value)
                .gas_limit(gas_limit)
                .gas_price(0)
                .access_list(access_list);
            if !blob_hashes.is_empty() {
                builder = builder
                    .max_fee_per_blob_gas(1_000_000_000)
                    .blob_hashes(blob_hashes);
            }
            let tx = builder.build().unwrap();

            let outcome = evm.transact(tx).unwrap_or_else(|err| {
                panic!("seed={seed:#x} spec={spec:?} case={i}: unexpected adapter error: {err:?}")
            });

            assert!(
                outcome.result.gas_used() <= gas_limit,
                "seed={seed:#x} spec={spec:?} case={i}: gas_used {} > gas_limit {gas_limit}",
                outcome.result.gas_used()
            );

            if !outcome.result.is_success() {
                assert!(
                    outcome.state.is_empty(),
                    "seed={seed:#x} spec={spec:?} case={i}: reverted call reported state writes: {:?}",
                    outcome.state
                );
            }

            if matches!(spec, SpecId::CANCUN | SpecId::PRAGUE | SpecId::OSAKA) && i % 32 == 31 {
                assert_cancun_reset_isolation(&mut evm, canary, expected_cold_canary_gas);
            }
        }
    }

    assert_eq!(executed, total_cases);
}

#[test]
fn fuzz_raw_ffi_boundary_safety() {
    let seed = read_fuzz_seed() ^ 0x55aa_55aa_55aa_55aa;
    let mut rng = Rng::new(seed);

    // 1. Null-handle rejection across every C ABI entry point.
    unsafe {
        ffi::evm_reset(ptr::null_mut());
        ffi::evm_destroy(ptr::null_mut());
        assert!(!ffi::evm_set_bytecode(ptr::null_mut(), ptr::null(), 0));
        assert!(!ffi::evm_set_execution_context(
            ptr::null_mut(),
            1000,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            0
        ));
        assert!(!ffi::evm_set_access_list_addresses(
            ptr::null_mut(),
            ptr::null(),
            0
        ));
        assert!(!ffi::evm_set_access_list_storage_keys(
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            0
        ));
        assert!(!ffi::evm_set_gas_price(ptr::null_mut(), &[0; 32]));
        assert!(!ffi::evm_set_blob_hashes(ptr::null_mut(), ptr::null(), 0));
        assert!(!ffi::evm_execute(ptr::null_mut()));
        assert!(!ffi::evm_has_result(ptr::null_mut()));
        assert_eq!(ffi::evm_get_gas_remaining(ptr::null_mut()), 0);
        assert_eq!(ffi::evm_get_gas_used(ptr::null_mut()), 0);
        assert!(!ffi::evm_is_success(ptr::null_mut()));
        assert_eq!(ffi::evm_get_output_len(ptr::null_mut()), 0);
        assert_eq!(ffi::evm_get_output(ptr::null_mut(), ptr::null_mut(), 0), 0);
        assert!(!ffi::evm_set_storage(
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null()
        ));
        assert!(!ffi::evm_get_storage(
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null_mut()
        ));
        assert!(!ffi::evm_set_balance(
            ptr::null_mut(),
            ptr::null(),
            ptr::null()
        ));
        assert!(!ffi::evm_set_code(
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            0
        ));
        assert!(!ffi::evm_set_nonce(ptr::null_mut(), ptr::null(), 0));
        assert!(!ffi::evm_set_storage_loader(
            ptr::null_mut(),
            None,
            ptr::null_mut()
        ));
        assert!(!ffi::evm_set_block_hash_loader(
            ptr::null_mut(),
            None,
            ptr::null_mut()
        ));
        assert!(!ffi::evm_set_account_loader(
            ptr::null_mut(),
            None,
            ptr::null_mut()
        ));
        assert_eq!(ffi::evm_get_log_count(ptr::null_mut()), 0);
        assert_eq!(ffi::evm_get_gas_refund(ptr::null_mut()), 0);
        assert_eq!(ffi::evm_get_storage_change_count(ptr::null_mut()), 0);
    }

    // 2. Invalid hardfork strings and out-of-range log levels must return null.
    for _ in 0..128 {
        let len = rng.next_usize(48) + 1;
        let mut garbage = vec![0u8; len];
        rng.fill_bytes(&mut garbage);
        // Ensure first byte is non-ASCII letter so it never collides with a valid fork name.
        garbage[0] = b'!';
        unsafe {
            let h = ffi::evm_create(garbage.as_ptr(), garbage.len(), 0);
            assert!(h.is_null(), "garbage hardfork name unexpectedly succeeded");
        }
    }
    for bad_level in 5u8..=255u8 {
        unsafe {
            let h = ffi::evm_create(b"Cancun".as_ptr(), 6, bad_level);
            assert!(
                h.is_null(),
                "invalid log_level={bad_level} unexpectedly succeeded"
            );
        }
    }

    // 3. Stress live handle setters, negative gas rejection, buffer truncation,
    //    OOB log/storage indices, and repeated resets without leaks or UB.
    unsafe {
        let handle = ffi::evm_create(b"Cancun".as_ptr(), 6, 0);
        assert!(!handle.is_null());

        let zero20 = [0u8; 20];
        let zero32 = [0u8; 32];
        assert!(!ffi::evm_set_gas_price(handle, ptr::null()));

        for _ in 0..256 {
            let neg_gas = -((rng.next_u64() % (i64::MAX as u64)) as i64) - 1;
            assert!(!ffi::evm_set_execution_context(
                handle,
                neg_gas,
                zero20.as_ptr(),
                zero20.as_ptr(),
                zero32.as_ptr(),
                ptr::null(),
                0
            ));

            let addr_count = rng.next_usize(16);
            let mut addrs = vec![0u8; addr_count * 20];
            rng.fill_bytes(&mut addrs);
            assert!(ffi::evm_set_access_list_addresses(
                handle,
                addrs.as_ptr(),
                addr_count
            ));

            let key_count = rng.next_usize(16);
            let mut key_addrs = vec![0u8; key_count * 20];
            let mut key_slots = vec![0u8; key_count * 32];
            rng.fill_bytes(&mut key_addrs);
            rng.fill_bytes(&mut key_slots);
            assert!(ffi::evm_set_access_list_storage_keys(
                handle,
                key_addrs.as_ptr(),
                key_slots.as_ptr(),
                key_count
            ));

            let hash_count = rng.next_usize(12);
            let mut hashes = vec![0u8; hash_count * 32];
            rng.fill_bytes(&mut hashes);
            assert!(ffi::evm_set_blob_hashes(
                handle,
                hashes.as_ptr(),
                hash_count
            ));

            // Execute a 32-byte RETURN program and test truncated output copies.
            let code = [0x60, 0xab, 0x5f, 0x52, 0x60, 0x20, 0x5f, 0xf3];
            assert!(ffi::evm_set_bytecode(handle, code.as_ptr(), code.len()));
            assert!(ffi::evm_set_execution_context(
                handle,
                100_000,
                zero20.as_ptr(),
                zero20.as_ptr(),
                zero32.as_ptr(),
                ptr::null(),
                0
            ));
            assert!(ffi::evm_execute(handle));
            assert!(ffi::evm_has_result(handle));
            assert_eq!(ffi::evm_get_output_len(handle), 32);

            let trunc_len = rng.next_usize(40);
            let mut out = vec![0u8; trunc_len];
            let copied = ffi::evm_get_output(handle, out.as_mut_ptr(), out.len());
            assert_eq!(copied, trunc_len.min(32));

            // Out-of-bounds log and storage-change getters must return false.
            let mut log_addr = [0u8; 20];
            let mut topics_count = 0usize;
            let mut topics_buf = [0u8; 128];
            let mut data_len = 0usize;
            let mut data_buf = [0u8; 32];
            let oob_log = ffi::evm_get_log_count(handle) + rng.next_usize(10);
            assert!(!ffi::evm_get_log(
                handle,
                oob_log,
                log_addr.as_mut_ptr(),
                &mut topics_count,
                topics_buf.as_mut_ptr(),
                &mut data_len,
                data_buf.as_mut_ptr(),
                data_buf.len()
            ));

            let mut s_addr = [0u8; 20];
            let mut s_slot = [0u8; 32];
            let mut s_val = [0u8; 32];
            let oob_slot = ffi::evm_get_storage_change_count(handle) + rng.next_usize(10);
            assert!(!ffi::evm_get_storage_change(
                handle,
                oob_slot,
                s_addr.as_mut_ptr(),
                s_slot.as_mut_ptr(),
                s_val.as_mut_ptr()
            ));

            ffi::evm_reset(handle);
            assert!(!ffi::evm_has_result(handle));
            assert_eq!(ffi::evm_get_log_count(handle), 0);
            assert_eq!(ffi::evm_get_storage_change_count(handle), 0);
        }

        ffi::evm_destroy(handle);
    }
}

#[test]
fn fuzz_gas_limit_boundary_values() {
    let contract = address!("1000000000000000000000000000000000000000");
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        contract,
        AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from_static(&[0x00]))),
    );
    let ctx = Context::mainnet()
        .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
        .with_db(db);
    let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();

    // Native CallParams::validate rejects gas_limit == 0 cleanly as a Revert (0 gas used).
    let zero_gas_tx = TxEnv::builder()
        .kind(TxKind::Call(contract))
        .gas_limit(0)
        .build()
        .unwrap();
    let zero_outcome = evm.transact(zero_gas_tx).unwrap();
    assert!(!zero_outcome.result.is_success());
    assert_eq!(zero_outcome.result.gas_used(), 0);

    for accepted in [1u64, 21_000, 30_000_000, i64::MAX as u64] {
        let tx = TxEnv::builder()
            .kind(TxKind::Call(contract))
            .gas_limit(accepted)
            .build()
            .unwrap();
        let outcome = evm.transact(tx).unwrap();
        assert!(
            outcome.result.is_success(),
            "gas_limit={accepted} unexpectedly failed: {:?}",
            outcome.result
        );
    }

    for rejected in [(i64::MAX as u64) + 1, u64::MAX - 1, u64::MAX] {
        let tx = TxEnv::builder()
            .kind(TxKind::Call(contract))
            .gas_limit(rejected)
            .build()
            .unwrap();
        assert_eq!(
            evm.transact(tx).unwrap_err(),
            EvmAdapterError::Ffi("gas limit exceeds the native range")
        );
    }
}

#[test]
fn oversized_u256_memory_offsets_revert_without_panicking() {
    let contract = address!("1000000000000000000000000000000000000000");

    // PUSH32 u256::MAX repeated for DELEGATECALL / CALL / STATICCALL / MLOAD operands
    // must cleanly run out of gas (Revert) rather than aborting under ReleaseSafe.
    let mut delegatecall_huge_offset = vec![
        0x60, 0x20, // out_length = 32
        0x7f, // out_offset = u256::MAX
    ];
    delegatecall_huge_offset.extend_from_slice(&[0xff; 32]);
    delegatecall_huge_offset.extend_from_slice(&[
        0x60, 0x20, // in_length = 32
        0x7f, // in_offset = u256::MAX
    ]);
    delegatecall_huge_offset.extend_from_slice(&[0xff; 32]);
    delegatecall_huge_offset.extend_from_slice(&[
        0x60, 0x01, // address = 0x01
        0x5a, // gas
        0xf4, // DELEGATECALL
    ]);

    let mload_huge_offset = vec![
        0x63, 0x02, 0x00, 0x00,
        0x00, // offset = 32 MiB (> 16 MiB cap -> maxInt(u64) mem cost)
        0x51, // MLOAD
    ];

    for bytecode in [delegatecall_huge_offset, mload_huge_offset] {
        let mut db = InMemoryDB::default();
        db.insert_account_info(
            contract,
            AccountInfo::default().with_code(Bytecode::new_raw(Bytes::from(bytecode))),
        );
        let ctx = Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = SpecId::CANCUN)
            .with_db(db);
        let mut evm = GuillotineMiniEvm::try_new(ctx).unwrap();
        let tx = TxEnv::builder()
            .kind(TxKind::Call(contract))
            .gas_limit(100_000)
            .build()
            .unwrap();
        let outcome = evm.transact(tx).expect("must return Revert, not FFI error");
        assert!(!outcome.result.is_success());
    }
}
