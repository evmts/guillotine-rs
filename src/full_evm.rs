//! REVM 30 database/transaction adapter for full Guillotine's Osaka host backend.
//!
//! The ABI does not expose refund counters or precise halt reasons. Consequently
//! this adapter returns the native outcome plus REVM state, rather than inventing
//! fields in REVM's ExecutionResult. Native JIT and Block-STM use full_ffi::Evm.
use crate::full_ffi::{self as ffi, raw, BlockInfo, Evm, Outcome, Transaction};
use revm::{
    context::TxEnv,
    database_interface::{Database, DatabaseCommit},
    primitives::{Address, Bytes, TxKind, U256},
    state::{Account, AccountInfo, Bytecode, EvmState, EvmStorageSlot},
};
use std::{
    ffi::c_void,
    panic::{catch_unwind, AssertUnwindSafe},
};

#[derive(Debug)]
pub enum Error<E> {
    Database(E),
    Native(ffi::Error),
    CallbackPanic,
    Unsupported(&'static str),
}
impl<E: std::fmt::Debug> std::fmt::Display for Error<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl<E: std::fmt::Debug> std::error::Error for Error<E> {}
impl<E> From<ffi::Error> for Error<E> {
    fn from(e: ffi::Error) -> Self {
        Self::Native(e)
    }
}

/// Native outcome and a commit-ready REVM state diff.
pub struct ResultAndState {
    pub result: Outcome,
    pub state: EvmState,
}
/// Transaction boundary hooks. Opcode-level REVM inspectors require an upstream
/// native inspector ABI and are intentionally not represented by this trait.
pub trait Inspector {
    fn before_transaction(&mut self, tx: &TxEnv);
    fn after_transaction(&mut self, result: &ResultAndState);
}

/// Owns a database. Each transaction uses a fresh native host handle, so an
/// uncommitted transaction can never affect the next transaction.
pub struct GuillotineEvm<DB> {
    pub db: DB,
    pub block: BlockInfo,
    pub blob_base_fee: U256,
}
impl<DB: Database + Send> GuillotineEvm<DB>
where
    DB::Error: Send,
{
    pub fn new(db: DB, block: BlockInfo) -> Self {
        Self {
            db,
            block,
            blob_base_fee: U256::ZERO,
        }
    }
    pub fn transact(&mut self, tx: TxEnv) -> Result<ResultAndState, Error<DB::Error>> {
        if tx.chain_id.is_some_and(|id| id != self.block.chain_id) {
            return Err(Error::Unsupported(
                "transaction chain ID differs from block",
            ));
        }
        let mut authorizations = Vec::new();
        for auth in &tx.authorization_list {
            let Some(auth) = auth.as_ref().left() else {
                return Err(Error::Unsupported(
                    "recovered authorizations omit signatures required by the C ABI",
                ));
            };
            let inner = auth.inner();
            let chain_id = u64::try_from(inner.chain_id)
                .map_err(|_| Error::Unsupported("authorization chain ID exceeds C ABI u64"))?;
            authorizations.push(ffi::Authorization {
                chain_id,
                address: inner.address.0 .0,
                nonce: inner.nonce,
                y_parity: auth.y_parity(),
                r: auth.r().to_be_bytes(),
                s: auth.s().to_be_bytes(),
            });
        }
        let mut hashes = Vec::new();
        for n in (self.block.number.saturating_sub(256)..self.block.number).rev() {
            hashes.push(self.db.block_hash(n).map_err(Error::Database)?.0);
        }
        let mut host = Host {
            db: &mut self.db,
            error: None,
        };
        let table = raw::GuillotineHostVTable {
            get_account: account::<DB>,
            get_storage: storage::<DB>,
            get_code: code::<DB>,
        };
        // SAFETY: handle is dropped before host; callbacks catch panics and DB is
        // exclusively borrowed. Native calls serialize callbacks even on workers.
        let mut evm = unsafe { Evm::with_host(&self.block, &table, (&raw mut host).cast()) }?;
        evm.set_authorization_list(&authorizations)?;
        evm.set_block_hashes(&hashes)?;
        evm.set_blob_base_fee(self.blob_base_fee.to_be_bytes())?;
        evm.set_access_list(
            &tx.access_list
                .0
                .iter()
                .map(|e| (e.address.0 .0, e.storage_keys.iter().map(|k| k.0).collect()))
                .collect::<Vec<_>>(),
        )?;
        evm.set_blob_hashes(&tx.blob_hashes.iter().map(|h| h.0).collect::<Vec<_>>())?;
        evm.set_max_fee_per_blob_gas(
            (tx.tx_type == 3).then(|| U256::from(tx.max_fee_per_blob_gas).to_be_bytes()),
        )?;
        let result = evm.execute_tx(&Transaction {
            tx_type: tx.tx_type,
            from: tx.caller.0 .0,
            to: match tx.kind {
                TxKind::Call(a) => Some(a.0 .0),
                TxKind::Create => None,
            },
            nonce: Some(tx.nonce),
            gas_limit: tx.gas_limit,
            value: tx.value.to_be_bytes(),
            gas_price: U256::from(tx.gas_price).to_be_bytes(),
            max_fee: (tx.tx_type >= 2).then(|| U256::from(tx.gas_price).to_be_bytes()),
            priority_fee: U256::from(tx.gas_priority_fee.unwrap_or_default()).to_be_bytes(),
            input: &tx.data,
            disable_balance_check: false,
        });
        if let Some(e) = host.error.take() {
            return Err(e);
        }
        let result = result?;
        let state = (|| -> Result<EvmState, Error<DB::Error>> {
            let mut state = EvmState::default();
            let mut addresses = result.accessed_addresses().to_vec();
            addresses.extend([tx.caller.0 .0, self.block.coinbase]);
            for record in result.selfdestructs() {
                addresses.extend([record.contract, record.beneficiary]);
            }
            if let Some(a) = result.created_address() {
                addresses.push(a);
            }
            if let TxKind::Call(a) = tx.kind {
                addresses.push(a.0 .0);
            }
            addresses.sort_unstable();
            addresses.dedup();
            for bytes in addresses {
                let address = Address::from(bytes);
                let before = host.db.basic(address).map_err(Error::Database)?;
                let balance = U256::from_be_bytes(evm.balance(bytes)?);
                let nonce = evm.nonce(bytes)?;
                let code = Bytecode::new_raw(Bytes::from(evm.code(bytes)?));
                let info = AccountInfo {
                    balance,
                    nonce,
                    code_hash: code.hash_slow(),
                    code: Some(code),
                };
                let old = before.clone().unwrap_or_default();
                let changed = old.balance != info.balance
                    || old.nonce != info.nonce
                    || old.code_hash != info.code_hash;
                let mut account = Account::from(info);
                for slot in result
                    .accessed_storage()
                    .iter()
                    .filter(|s| s.address == bytes)
                {
                    let key = U256::from_be_bytes(slot.slot);
                    let original = host.db.storage(address, key).map_err(Error::Database)?;
                    let value = U256::from_be_bytes(evm.storage(bytes, slot.slot)?);
                    if original != value {
                        account
                            .storage
                            .insert(key, EvmStorageSlot::new_changed(original, value, 0));
                    }
                }
                if changed || !account.storage.is_empty() {
                    account.mark_touch();
                    if result.selfdestructs().iter().any(|r| r.contract == bytes)
                        && account.info.is_empty()
                    {
                        account.mark_selfdestruct();
                    }
                    if result.created_address() == Some(bytes)
                        || before.as_ref().is_none_or(|a| a.is_empty())
                            && account.info.nonce > 0
                            && !account.info.is_empty_code_hash()
                    {
                        account.mark_created();
                    }
                    state.insert(address, account);
                }
            }
            Ok(state)
        })();
        if let Some(e) = host.error.take() {
            return Err(e);
        }
        Ok(ResultAndState {
            result,
            state: state?,
        })
    }
    pub fn transact_inspected<I: Inspector>(
        &mut self,
        tx: TxEnv,
        inspector: &mut I,
    ) -> Result<ResultAndState, Error<DB::Error>> {
        inspector.before_transaction(&tx);
        let out = self.transact(tx)?;
        inspector.after_transaction(&out);
        Ok(out)
    }
}
impl<DB: Database + DatabaseCommit + Send> GuillotineEvm<DB>
where
    DB::Error: Send,
{
    pub fn transact_commit(&mut self, tx: TxEnv) -> Result<Outcome, Error<DB::Error>> {
        let result = self.transact(tx)?;
        self.db.commit(result.state);
        Ok(result.result)
    }
}
/// A local factory for REVM databases; this is not alloy_evm::EvmFactory.
#[derive(Default)]
pub struct EvmFactory {
    pub block: BlockInfo,
}
impl EvmFactory {
    pub fn create<DB: Database + Send>(&self, db: DB) -> GuillotineEvm<DB>
    where
        DB::Error: Send,
    {
        GuillotineEvm::new(db, self.block)
    }
}

struct Host<'a, DB: Database> {
    db: &'a mut DB,
    error: Option<Error<DB::Error>>,
}
impl<DB: Database> Host<'_, DB> {
    fn run<T>(&mut self, f: impl FnOnce(&mut DB) -> Result<T, DB::Error>) -> Option<T> {
        if self.error.is_some() {
            return None;
        }
        match catch_unwind(AssertUnwindSafe(|| f(self.db))) {
            Ok(Ok(v)) => Some(v),
            Ok(Err(e)) => {
                self.error = Some(Error::Database(e));
                None
            }
            Err(_) => {
                self.error = Some(Error::CallbackPanic);
                None
            }
        }
    }
}
unsafe extern "C" fn account<DB: Database>(
    ctx: *mut c_void,
    address: *const u8,
    out: *mut raw::GuillotineHostAccount,
) -> bool {
    let host = unsafe { &mut *ctx.cast::<Host<'_, DB>>() };
    let address = Address::from_slice(unsafe { std::slice::from_raw_parts(address, 20) });
    match host.run(|db| db.basic(address)) {
        Some(info) => {
            let exists = info.is_some();
            let info = info.unwrap_or_default();
            unsafe {
                *out = raw::GuillotineHostAccount {
                    balance: info.balance.to_be_bytes(),
                    nonce: info.nonce,
                    exists,
                }
            };
            true
        }
        None => false,
    }
}
unsafe extern "C" fn storage<DB: Database>(
    ctx: *mut c_void,
    address: *const u8,
    key: *const u8,
    out: *mut u8,
) -> bool {
    let host = unsafe { &mut *ctx.cast::<Host<'_, DB>>() };
    let address = Address::from_slice(unsafe { std::slice::from_raw_parts(address, 20) });
    let key = U256::from_be_slice(unsafe { std::slice::from_raw_parts(key, 32) });
    match host.run(|db| db.storage(address, key)) {
        Some(value) => {
            unsafe { std::ptr::copy_nonoverlapping(value.to_be_bytes::<32>().as_ptr(), out, 32) };
            true
        }
        None => false,
    }
}
unsafe extern "C" fn code<DB: Database>(
    ctx: *mut c_void,
    address: *const u8,
    out: *mut u8,
    len: usize,
) -> usize {
    let host = unsafe { &mut *ctx.cast::<Host<'_, DB>>() };
    let address = Address::from_slice(unsafe { std::slice::from_raw_parts(address, 20) });
    let code = host.run(|db| {
        let info = db.basic(address)?.unwrap_or_default();
        match info.code {
            Some(code) => Ok(code),
            None => db.code_by_hash(info.code_hash),
        }
    });
    match code {
        Some(code) => {
            let bytes = code.original_byte_slice();
            if !out.is_null() && len > 0 {
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len().min(len)) }
            }
            if out.is_null() || len == 0 {
                bytes.len()
            } else {
                bytes.len().min(len)
            }
        }
        None => 0,
    }
}
