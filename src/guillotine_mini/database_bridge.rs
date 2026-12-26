//! Bridge between REVM's Database trait and guillotine-mini's FFI
//!
//! This module handles synchronizing state between REVM's CacheDB and
//! guillotine-mini's internal storage via FFI calls.

use super::error::EvmAdapterError;
use super::ffi::EvmHandle;
use super::types::{address_to_bytes, u256_to_be_bytes};
use revm::database_interface::Database;
use revm::primitives::{Address, KECCAK_EMPTY, U256};

/// Synchronize account state from REVM Database to guillotine-mini
///
/// Sets up pre-state in guillotine-mini before execution
///
/// # Safety
/// The handle must refer to a live EVM created by `evm_create`. The caller must
/// have exclusive access to the EVM for the duration of this call.
pub unsafe fn sync_account_to_ffi<DB: Database>(
    handle: *mut EvmHandle,
    db: &mut DB,
    address: Address,
) -> Result<(), EvmAdapterError<DB::Error>> {
    if handle.is_null() {
        return Err(EvmAdapterError::Ffi("null handle"));
    }

    let addr_bytes = address_to_bytes(&address);

    // Get account info from REVM database
    let acc = db.basic(address).map_err(EvmAdapterError::Db)?;

    if let Some(acc_info) = acc {
        // Set balance
        let balance_bytes = u256_to_be_bytes(&acc_info.balance);
        let ok = unsafe {
            super::ffi::evm_set_balance(handle, addr_bytes.as_ptr(), balance_bytes.as_ptr())
        };
        if !ok {
            return Err(EvmAdapterError::Ffi("evm_set_balance"));
        }

        // Set nonce
        let nonce_set =
            unsafe { super::ffi::evm_set_nonce(handle, addr_bytes.as_ptr(), acc_info.nonce) };
        if !nonce_set {
            return Err(EvmAdapterError::Ffi("evm_set_nonce"));
        }

        let code = match acc_info.code {
            None if acc_info.code_hash != KECCAK_EMPTY => Some(
                db.code_by_hash(acc_info.code_hash)
                    .map_err(EvmAdapterError::Db)?,
            ),
            code => code,
        };
        if let Some(code) = code {
            let code_bytes = code.original_byte_slice();
            let ok = unsafe {
                super::ffi::evm_set_code(
                    handle,
                    addr_bytes.as_ptr(),
                    code_bytes.as_ptr(),
                    code_bytes.len(),
                )
            };
            if !ok {
                return Err(EvmAdapterError::Ffi("evm_set_code"));
            }
        }
    }

    Ok(())
}

/// Synchronize storage slot from REVM Database to guillotine-mini
///
/// # Safety
/// The handle must refer to a live EVM created by `evm_create`. The caller must
/// have exclusive access to the EVM for the duration of this call.
pub unsafe fn sync_storage_to_ffi<DB: Database>(
    handle: *mut EvmHandle,
    db: &mut DB,
    address: Address,
    slot: U256,
) -> Result<(), EvmAdapterError<DB::Error>> {
    if handle.is_null() {
        return Err(EvmAdapterError::Ffi("null handle"));
    }

    let addr_bytes = address_to_bytes(&address);
    let key_bytes = u256_to_be_bytes(&slot);

    // Get storage value from REVM database
    let value = db.storage(address, slot).map_err(EvmAdapterError::Db)?;
    let value_bytes = u256_to_be_bytes(&value);

    let ok = unsafe {
        super::ffi::evm_set_storage(
            handle,
            addr_bytes.as_ptr(),
            key_bytes.as_ptr(),
            value_bytes.as_ptr(),
        )
    };
    if !ok {
        return Err(EvmAdapterError::Ffi("evm_set_storage"));
    }

    Ok(())
}

/// Synchronize multiple storage slots from REVM Database to guillotine-mini
///
/// This function pre-loads storage values into native state. `GuillotineMiniEvm`
/// loads slots on demand through [`StorageLoader`] instead.
///
/// # Arguments
/// * `handle` - FFI handle to EVM instance
/// * `db` - Database to read storage from
/// * `address` - Contract address
/// * `slots` - Storage slots to pre-sync
///
/// # Safety
/// The handle must refer to a live EVM created by `evm_create`. The caller must
/// have exclusive access to the EVM for the duration of this call.
pub unsafe fn sync_storage_slots_to_ffi<DB: Database>(
    handle: *mut EvmHandle,
    db: &mut DB,
    address: Address,
    slots: &[U256],
) -> Result<(), EvmAdapterError<DB::Error>> {
    if handle.is_null() {
        return Err(EvmAdapterError::Ffi("null handle"));
    }

    for slot in slots {
        let value = db.storage(address, *slot).map_err(EvmAdapterError::Db)?;

        let addr_bytes = address_to_bytes(&address);
        let slot_bytes = u256_to_be_bytes(slot);
        let value_bytes = u256_to_be_bytes(&value);

        let ok = unsafe {
            super::ffi::evm_set_storage(
                handle,
                addr_bytes.as_ptr(),
                slot_bytes.as_ptr(),
                value_bytes.as_ptr(),
            )
        };

        if !ok {
            return Err(EvmAdapterError::Ffi("evm_set_storage"));
        }
    }

    Ok(())
}

/// Stack context shared by the synchronous storage, account and block hash
/// callbacks. The first database error stops further loads and is kept for
/// the caller. All callbacks must be unregistered before this value moves.
pub struct StorageLoader<'a, DB: Database> {
    db: &'a mut DB,
    error: Option<DB::Error>,
    /// Keeps the last loaded code alive until native code copies it.
    code: revm::primitives::Bytes,
}

impl<'a, DB: Database> StorageLoader<'a, DB> {
    /// Create a loader over `db`.
    pub fn new(db: &'a mut DB) -> Self {
        Self {
            db,
            error: None,
            code: revm::primitives::Bytes::new(),
        }
    }

    /// C ABI callback for `evm_set_account_loader`. A missing account loads
    /// as zero balance, zero nonce and a null pointer with zero length.
    ///
    /// # Safety
    /// `context` must point to a live, exclusively borrowed `StorageLoader<DB>`,
    /// and the output pointers must be valid for writes.
    pub unsafe extern "C" fn load_account(
        context: *mut std::ffi::c_void,
        address: *const [u8; 20],
        balance_out: *mut [u8; 32],
        nonce_out: *mut u64,
        code_out: *mut *const u8,
        code_len_out: *mut usize,
    ) -> bool {
        // SAFETY: the caller guarantees the pointer contract above.
        let (loader, address) = unsafe { (&mut *context.cast::<Self>(), &*address) };
        if loader.error.is_some() {
            return false;
        }
        let address = super::types::address_from_bytes(address);
        let info = match loader.db.basic(address) {
            Ok(info) => info,
            Err(error) => {
                loader.error = Some(error);
                return false;
            }
        };
        let missing = info.is_none();
        let info = info.unwrap_or_default();
        let code = match info.code {
            Some(code) => code,
            None if info.code_hash != KECCAK_EMPTY => {
                match loader.db.code_by_hash(info.code_hash) {
                    Ok(code) => code,
                    Err(error) => {
                        loader.error = Some(error);
                        return false;
                    }
                }
            }
            None => Default::default(),
        };
        loader.code = code.original_bytes();
        // SAFETY: the caller guarantees the output pointers are writable.
        unsafe {
            *balance_out = u256_to_be_bytes(&info.balance);
            *nonce_out = info.nonce;
            *code_out = if missing {
                std::ptr::null()
            } else {
                loader.code.as_ptr()
            };
            *code_len_out = loader.code.len();
        }
        true
    }

    /// Read the requested block hash without reversing its byte order.
    ///
    /// # Safety
    /// `context` must point to a live, exclusively borrowed `StorageLoader<DB>`
    /// and `hash_out` to a disjoint writable 32-byte buffer. The database must
    /// not unwind across the C ABI.
    pub unsafe extern "C" fn load_block_hash(
        context: *mut std::ffi::c_void,
        number: u64,
        hash_out: *mut [u8; 32],
    ) -> bool {
        // SAFETY: the synchronous caller guarantees the pointer contract above.
        let loader = unsafe { &mut *context.cast::<Self>() };
        if loader.error.is_some() {
            return false;
        }
        match loader.db.block_hash(number) {
            Ok(hash) => {
                // SAFETY: the native frame supplied exactly 32 writable bytes.
                unsafe { *hash_out = hash.0 };
                true
            }
            Err(error) => {
                loader.error = Some(error);
                false
            }
        }
    }

    /// Return the first database error raised by a load.
    pub fn into_error(self) -> Option<DB::Error> {
        self.error
    }

    /// C ABI callback for `evm_set_storage_loader`.
    ///
    /// # Safety
    /// `context` must point to a live, exclusively borrowed `StorageLoader<DB>`,
    /// and the byte pointers must be valid for their array lengths.
    pub unsafe extern "C" fn load(
        context: *mut std::ffi::c_void,
        address: *const [u8; 20],
        slot: *const [u8; 32],
        value_out: *mut [u8; 32],
    ) -> bool {
        // SAFETY: the caller guarantees the pointer contract above.
        let (loader, address, slot, value_out) = unsafe {
            (
                &mut *context.cast::<Self>(),
                &*address,
                &*slot,
                &mut *value_out,
            )
        };
        if loader.error.is_some() {
            return false;
        }
        let address = super::types::address_from_bytes(address);
        let slot = super::types::u256_from_be_bytes(slot);
        match loader.db.storage(address, slot) {
            Ok(value) => {
                *value_out = u256_to_be_bytes(&value);
                true
            }
            Err(error) => {
                loader.error = Some(error);
                false
            }
        }
    }
}

/// Read storage value back from guillotine-mini FFI
///
/// # Safety
/// The handle must refer to a live EVM created by `evm_create`. The caller must
/// have exclusive access to the EVM for the duration of this call.
///
/// # Errors
/// Returns an error if:
/// - The handle is null
/// - The FFI call to `evm_get_storage` fails
pub unsafe fn read_storage_from_ffi(
    handle: *mut EvmHandle,
    address: Address,
    slot: U256,
) -> Result<U256, &'static str> {
    if handle.is_null() {
        return Err("null handle in read_storage_from_ffi");
    }

    let addr_bytes = address_to_bytes(&address);
    let key_bytes = u256_to_be_bytes(&slot);
    let mut value_bytes = [0u8; 32];

    let ok = unsafe {
        super::ffi::evm_get_storage(
            handle,
            addr_bytes.as_ptr(),
            key_bytes.as_ptr(),
            value_bytes.as_mut_ptr(),
        )
    };

    if !ok {
        return Err("evm_get_storage failed");
    }

    Ok(super::types::u256_from_be_bytes(&value_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use revm::{database::InMemoryDB, primitives::address};
    use std::ptr;

    #[test]
    fn null_handle_is_rejected_without_dereference() {
        let mut db = InMemoryDB::default();
        let addr = address!("1000000000000000000000000000000000000000");
        let slots = [U256::ZERO, U256::from(1)];

        unsafe {
            assert_eq!(
                sync_account_to_ffi(ptr::null_mut(), &mut db, addr),
                Err(EvmAdapterError::Ffi("null handle"))
            );
            assert_eq!(
                sync_storage_to_ffi(ptr::null_mut(), &mut db, addr, U256::ZERO),
                Err(EvmAdapterError::Ffi("null handle"))
            );
            assert_eq!(
                sync_storage_slots_to_ffi(ptr::null_mut(), &mut db, addr, &slots),
                Err(EvmAdapterError::Ffi("null handle"))
            );
            assert_eq!(
                read_storage_from_ffi(ptr::null_mut(), addr, U256::ZERO),
                Err("null handle in read_storage_from_ffi")
            );
        }
    }

    #[test]
    fn sync_and_read_storage_slots_round_trip() {
        let addr = address!("1000000000000000000000000000000000000000");
        let slot_a = U256::from(7);
        let slot_b = U256::MAX;
        let val_a = U256::from(0xdead_beef_u64);
        let val_b = U256::from(0xcafe_babe_u64);

        let mut db = InMemoryDB::default();
        db.insert_account_storage(addr, slot_a, val_a).unwrap();
        db.insert_account_storage(addr, slot_b, val_b).unwrap();

        let handle = unsafe { super::super::ffi::evm_create(b"Cancun".as_ptr(), 6, 0) };
        assert!(!handle.is_null());

        unsafe {
            sync_storage_slots_to_ffi(handle, &mut db, addr, &[slot_a, slot_b]).unwrap();
            assert_eq!(read_storage_from_ffi(handle, addr, slot_a), Ok(val_a));
            assert_eq!(read_storage_from_ffi(handle, addr, slot_b), Ok(val_b));
            assert_eq!(
                read_storage_from_ffi(handle, addr, U256::from(99)),
                Ok(U256::ZERO)
            );
            super::super::ffi::evm_destroy(handle);
        }
    }
}
