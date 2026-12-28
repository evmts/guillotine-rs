//! EIP-7702 authorization processing and the account view it produces.
use revm::{
    context_interface::transaction::AuthorizationTr,
    database_interface::Database,
    primitives::{
        eip7702::{PER_AUTH_BASE_COST, PER_EMPTY_ACCOUNT_COST},
        Address, HashMap, StorageKey, StorageValue, B256, KECCAK_EMPTY, U256,
    },
    state::{AccountInfo, Bytecode},
};

/// Accounts changed before execution. They survive a revert or a halt.
pub(super) type Accounts = HashMap<Address, AccountInfo>;

/// A database view that returns the changed accounts in place of the stored ones.
///
/// Every entry carries its code, so `code_by_hash` never needs an override.
pub(super) struct Overlay<'a, DB> {
    pub db: &'a mut DB,
    pub accounts: &'a Accounts,
}

impl<DB: Database> Database for Overlay<'_, DB> {
    type Error = DB::Error;

    fn basic(&mut self, address: Address) -> Result<Option<AccountInfo>, Self::Error> {
        match self.accounts.get(&address) {
            Some(info) => Ok(Some(info.clone())),
            None => self.db.basic(address),
        }
    }

    fn code_by_hash(&mut self, code_hash: B256) -> Result<Bytecode, Self::Error> {
        self.db.code_by_hash(code_hash)
    }

    fn storage(
        &mut self,
        address: Address,
        index: StorageKey,
    ) -> Result<StorageValue, Self::Error> {
        self.db.storage(address, index)
    }

    fn block_hash(&mut self, number: u64) -> Result<B256, Self::Error> {
        self.db.block_hash(number)
    }
}

/// Effects of an authorization list other than the account changes.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Applied {
    /// Recovered authorities, including those whose code or nonce did not match.
    pub warm: Vec<Address>,
    /// Refund for authorities that already existed.
    pub refund: u64,
}

/// Apply `list` in order, matching REVM 30 `apply_eip7702_auth_list`.
///
/// `accounts` must already hold the sender with its incremented nonce, so that
/// a sender can authorize its own account. An invalid tuple is skipped. It
/// does not fail the transaction.
pub(super) fn apply<DB: Database>(
    db: &mut DB,
    accounts: &mut Accounts,
    list: &[impl AuthorizationTr],
    chain_id: u64,
) -> Result<Applied, DB::Error> {
    let mut applied = Applied::default();
    for item in list {
        let chain = item.chain_id();
        if (!chain.is_zero() && chain != U256::from(chain_id)) || item.nonce() == u64::MAX {
            continue;
        }
        let Some(authority) = item.authority() else {
            continue;
        };
        if !applied.warm.contains(&authority) {
            applied.warm.push(authority);
        }
        let stored = Overlay { db, accounts }.basic(authority)?;
        let exists = stored.is_some();
        let mut info = stored.unwrap_or_default();
        let code = match info.code.take() {
            Some(code) => code,
            None if info.is_empty_code_hash() => Bytecode::default(),
            None => db.code_by_hash(info.code_hash)?,
        };
        if !(code.is_empty() || code.is_eip7702()) || item.nonce() != info.nonce {
            continue;
        }
        if exists {
            applied.refund += PER_EMPTY_ACCOUNT_COST - PER_AUTH_BASE_COST;
        }
        // The zero address removes a designation instead of writing one.
        let target = item.address();
        let (code, hash) = if target.is_zero() {
            (Bytecode::default(), KECCAK_EMPTY)
        } else {
            let code = Bytecode::new_eip7702(target);
            let hash = code.hash_slow();
            (code, hash)
        };
        info.code = Some(code);
        info.code_hash = hash;
        info.nonce += 1; // Below u64::MAX by the check above.
        accounts.insert(authority, info);
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use revm::{
        context::transaction::{Authorization, RecoveredAuthority, RecoveredAuthorization},
        database::{CacheDB, EmptyDB, InMemoryDB},
        primitives::Bytes,
    };

    const AUTHORITY: Address = Address::repeat_byte(1);
    const TARGET: Address = Address::repeat_byte(2);
    const REFUND: u64 = 12_500;

    fn signed(chain: u64, nonce: u64, address: Address) -> RecoveredAuthorization {
        RecoveredAuthorization::new_unchecked(
            Authorization {
                chain_id: U256::from(chain),
                address,
                nonce,
            },
            RecoveredAuthority::Valid(AUTHORITY),
        )
    }

    fn run(db: &mut InMemoryDB, list: &[RecoveredAuthorization]) -> (Applied, Accounts) {
        let mut accounts = Accounts::default();
        let applied = apply(db, &mut accounts, list, 1).unwrap();
        (applied, accounts)
    }

    fn with(info: AccountInfo) -> InMemoryDB {
        let mut db = CacheDB::new(EmptyDB::default());
        db.insert_account_info(AUTHORITY, info);
        db
    }

    #[test]
    fn absent_authority_is_created_without_a_refund() {
        let (applied, accounts) = run(&mut InMemoryDB::default(), &[signed(1, 0, TARGET)]);
        assert_eq!((applied.warm, applied.refund), (vec![AUTHORITY], 0));
        let info = &accounts[&AUTHORITY];
        assert_eq!((info.nonce, info.balance), (1, U256::ZERO));
        assert_eq!(info.code, Some(Bytecode::new_eip7702(TARGET)));
        assert_eq!(info.code_hash, Bytecode::new_eip7702(TARGET).hash_slow());
    }

    #[test]
    fn repeated_authority_is_warm_once_and_refunded_when_it_exists() {
        let list = [signed(1, 0, TARGET), signed(0, 1, Address::ZERO)];
        let (applied, accounts) = run(&mut InMemoryDB::default(), &list);
        assert_eq!((applied.warm, applied.refund), (vec![AUTHORITY], REFUND));
        assert_eq!(accounts[&AUTHORITY].nonce, 2);
        assert!(accounts[&AUTHORITY].is_empty_code_hash());
    }

    #[test]
    fn stored_empty_account_earns_the_refund() {
        let (applied, _) = run(&mut with(AccountInfo::default()), &[signed(1, 0, TARGET)]);
        assert_eq!(applied.refund, REFUND);
    }

    #[test]
    fn contract_loaded_by_hash_stays_unchanged_but_warm() {
        // The bytes look like a designation, but the database typed them as code.
        let raw = Bytecode::new_eip7702(TARGET).original_bytes();
        for code in [Bytes::from_static(&[0]), raw] {
            let mut db = with(AccountInfo::default().with_code(Bytecode::new_legacy(code)));
            db.cache.accounts.get_mut(&AUTHORITY).unwrap().info.code = None;
            let (applied, accounts) = run(&mut db, &[signed(1, 0, TARGET)]);
            assert_eq!((applied.warm, applied.refund), (vec![AUTHORITY], 0));
            assert!(accounts.is_empty());
        }
    }

    #[test]
    fn designation_loaded_by_hash_can_be_replaced() {
        let mut db = with(AccountInfo::default().with_code(Bytecode::new_eip7702(AUTHORITY)));
        db.cache.accounts.get_mut(&AUTHORITY).unwrap().info.code = None;
        let (_, accounts) = run(&mut db, &[signed(1, 0, TARGET)]);
        assert_eq!(
            accounts[&AUTHORITY].code,
            Some(Bytecode::new_eip7702(TARGET))
        );
    }

    #[test]
    fn wrong_chain_and_final_nonce_skip_the_account_load() {
        let mut db = with(AccountInfo {
            nonce: u64::MAX,
            ..Default::default()
        });
        let list = [signed(2, u64::MAX, TARGET), signed(1, u64::MAX, TARGET)];
        assert_eq!(
            run(&mut db, &list),
            (Applied::default(), Accounts::default())
        );
    }

    #[test]
    fn largest_usable_nonce_does_not_overflow() {
        let mut db = with(AccountInfo {
            nonce: u64::MAX - 1,
            ..Default::default()
        });
        let (_, accounts) = run(&mut db, &[signed(1, u64::MAX - 1, TARGET)]);
        assert_eq!(accounts[&AUTHORITY].nonce, u64::MAX);
    }

    #[test]
    fn overlay_replaces_accounts_but_not_storage() {
        let mut db = with(AccountInfo::from_balance(U256::from(5)));
        db.insert_account_storage(AUTHORITY, U256::ONE, U256::from(8))
            .unwrap();
        let accounts = Accounts::from_iter([(AUTHORITY, AccountInfo::from_balance(U256::from(3)))]);
        let mut view = Overlay {
            db: &mut db,
            accounts: &accounts,
        };
        assert_eq!(
            view.basic(AUTHORITY).unwrap().unwrap().balance,
            U256::from(3)
        );
        assert_eq!(view.basic(TARGET).unwrap(), None);
        assert_eq!(view.storage(AUTHORITY, U256::ONE).unwrap(), U256::from(8));
    }
}
