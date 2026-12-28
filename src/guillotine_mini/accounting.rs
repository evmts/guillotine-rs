//! Opt-in fee settlement for transactions from externally owned accounts.
use super::{
    authorization::{self, Accounts, Applied},
    EvmAdapterError, GuillotineMiniEvm,
};
use revm::{
    context::{Context, TxEnv},
    context_interface::{
        result::{EVMError, ExecutionResult, InvalidTransaction, ResultAndState},
        transaction::TransactionType,
        Block, Cfg, JournalTr, Transaction,
    },
    database_interface::Database,
    handler::{post_execution, pre_execution, validation},
    interpreter::{Gas, InitialAndFloorGas},
    primitives::{hardfork::SpecId, U256},
    state::{Account, AccountInfo, Bytecode},
};

impl<BLOCK, CFG, DB, JOURNAL, CHAIN>
    GuillotineMiniEvm<Context<BLOCK, TxEnv, CFG, DB, JOURNAL, CHAIN>>
where
    BLOCK: Block,
    CFG: Cfg<Spec = SpecId>,
    DB: Database,
    JOURNAL: JournalTr<Database = DB>,
{
    /// Validate, execute and settle a legacy, EIP-2930, EIP-1559, EIP-4844 or
    /// EIP-7702 transaction.
    ///
    /// Blob transactions require a call destination. REVM checks both fee caps
    /// and charges the block blob price before execution. Configure the block's
    /// blob price and the desired blob count limit on the context.
    ///
    /// EIP-7702 transactions also require a call destination. The adapter applies
    /// the authorization list before execution, so a revert or halt keeps the new
    /// designations, nonces and refund. An invalid tuple is skipped but still
    /// pays its intrinsic gas.
    ///
    /// The gas limit includes intrinsic costs. Commit the returned state to apply
    /// fees, the sender nonce and any successful execution effects. Classified
    /// call and constructor halts spend the full gas limit and roll back the transfer.
    /// Use [Self::transact] for execution alone.
    ///
    /// # Errors
    ///
    /// Returns REVM header, transaction or database errors. An ordinary
    /// contract sender fails EIP-3607 with [InvalidTransaction::RejectCallerWithCode].
    /// Existing EIP-7702 designations may originate transactions. Malformed
    /// designations and unsupported envelopes use [EVMError::Custom].
    pub fn transact_with_accounting(
        &mut self,
        mut tx: TxEnv,
    ) -> Result<ResultAndState, EVMError<DB::Error>> {
        self.reset();
        let spec = self.ctx.cfg.spec();
        if spec != self.spec || self.ctx.cfg.is_fee_charge_disabled() {
            return Err(EVMError::Custom(
                "incompatible transaction configuration".into(),
            ));
        }
        check_envelope(&tx).map_err(|msg| EVMError::Custom(msg.into()))?;
        // REVM validates the transaction in the context. Restore the caller's
        // context before propagating validation errors or invoking callbacks.
        std::mem::swap(&mut tx, &mut self.ctx.tx);
        let validation = validation::validate_env::<_, EVMError<DB::Error>>(&mut self.ctx);
        std::mem::swap(&mut tx, &mut self.ctx.tx);
        validation?;
        let initial =
            validation::validate_initial_tx_gas(&tx, spec, self.ctx.cfg.is_eip7623_disabled())?;
        let caller = tx.caller;
        let mut sender = validate_sender(
            self.ctx.journaled_state.db_mut(),
            &tx,
            self.ctx.cfg.is_eip3607_disabled(),
            self.ctx.cfg.is_nonce_check_disabled(),
        )?;
        let next = sender
            .nonce
            .checked_add(1)
            .ok_or(InvalidTransaction::NonceOverflowInTransaction)?;
        // Also guard the payment sum when the balance check is disabled.
        tx.max_balance_spending()?;
        // This prepayment includes the full blob fee for a type-3 call.
        // Only execution gas participates in refunds and the beneficiary tip.
        sender.balance = pre_execution::calculate_caller_fee(
            sender.balance,
            &tx,
            &self.ctx.block,
            &self.ctx.cfg,
        )?;
        if tx.kind.is_call() {
            sender.nonce = next;
        }
        let mut changed = Accounts::default();
        let mut applied = Applied::default();
        if !tx.authorization_list.is_empty() {
            // Expose the prepaid sender, which can also be an authority.
            changed.insert(caller, sender);
            applied = authorization::apply(
                self.ctx.journaled_state.db_mut(),
                &mut changed,
                &tx.authorization_list,
                self.ctx.cfg.chain_id(),
            )?;
            sender = changed[&caller].clone();
        }
        let limit = tx.gas_limit;
        let base = u128::from(self.ctx.block.basefee());
        let price = tx.effective_gas_price(base);
        tx.gas_limit -= initial.initial_gas;
        let mut out = self
            .execute(tx, Some(&sender), &changed, &applied.warm)
            .map_err(|err| match err {
                EvmAdapterError::Db(e) => EVMError::Database(e),
                EvmAdapterError::Ffi(msg) => EVMError::Custom(msg.into()),
            })?;
        let used = settle_gas(&mut out.result, spec, limit, initial, applied.refund)
            .ok_or_else(|| EVMError::Custom("invalid native gas result".into()))?;
        // Authorizations persist on failure. Keep any execution changes on top.
        for (address, info) in changed {
            out.state
                .entry(address)
                .or_insert_with(|| Account::from(info))
                .mark_touch();
        }
        let owner = out
            .state
            .entry(caller)
            .or_insert_with(|| Account::from(sender));
        // A successful CREATE in delegated sender code can spend additional
        // nonces. On rollback only the transaction increment survives.
        owner.info.nonce = owner.info.nonce.max(next);
        owner.mark_touch();
        credit(owner, price, limit - used)?;
        let tip = if spec >= SpecId::LONDON {
            price.saturating_sub(base)
        } else {
            price
        };
        let beneficiary = self.ctx.block.beneficiary();
        // Reuse the post-execution account when the miner was also a party
        // to the transfer. Never overwrite a storage write or resurrect code.
        let miner = match out.state.entry(beneficiary) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let info = self
                    .ctx
                    .journaled_state
                    .db_mut()
                    .basic(beneficiary)?
                    .unwrap_or_default();
                entry.insert(Account::from(info))
            }
        };
        credit(miner, tip, used)?;
        miner.mark_touch();
        Ok(out)
    }
}

fn validate_sender<DB: Database>(
    db: &mut DB,
    tx: &TxEnv,
    disable_eip3607: bool,
    disable_nonce_check: bool,
) -> Result<AccountInfo, EVMError<DB::Error>> {
    let mut sender = db.basic(tx.caller)?.unwrap_or_default();
    // Mirror REVM's load_account_code without warming the caller or
    // modifying the journal when validation fails.
    if sender.code.is_none() && !sender.is_empty_code_hash() {
        sender.code = Some(db.code_by_hash(sender.code_hash)?);
    }
    pre_execution::validate_account_nonce_and_code(
        &mut sender,
        tx.nonce,
        disable_eip3607,
        disable_nonce_check,
    )?;
    if !supported_sender(&sender) {
        return Err(EVMError::Custom(
            "unsupported or inconsistent sender code".into(),
        ));
    }
    Ok(sender)
}

// A designation describes the sender's stored code. Resolve its target only
// when executing a call to that account. The marker fields are public, so
// check both the canonical encoding and the account hash before prepayment.
fn supported_sender(sender: &AccountInfo) -> bool {
    match sender.code.as_ref() {
        Some(code @ Bytecode::Eip7702(marker)) => {
            code == &Bytecode::new_eip7702(marker.delegated_address)
                && code.hash_slow() == sender.code_hash
        }
        code => sender.is_empty_code_hash() && code.is_none_or(Bytecode::is_empty),
    }
}

fn check_envelope(tx: &TxEnv) -> Result<(), &'static str> {
    let kind = TransactionType::from(tx.tx_type);
    if kind != TransactionType::Eip7702 && !tx.authorization_list.is_empty() {
        return Err("unexpected authorization fields");
    }
    if kind != TransactionType::Eip4844
        && (!tx.blob_hashes.is_empty() || tx.max_fee_per_blob_gas != 0)
    {
        return Err("unexpected blob fields");
    }
    match kind {
        // TxEnv fields are public. Enforce the builder's call and priority
        // fee requirements here, leaving the blob and authorization list
        // checks to validate_env.
        TransactionType::Eip4844 | TransactionType::Eip7702
            if tx.kind.is_call() && tx.gas_priority_fee.is_some() =>
        {
            Ok(())
        }
        TransactionType::Legacy if tx.access_list.0.is_empty() && tx.gas_priority_fee.is_none() => {
            Ok(())
        }
        TransactionType::Eip2930 if tx.gas_priority_fee.is_none() => Ok(()),
        TransactionType::Eip1559 if tx.gas_priority_fee.is_some() => Ok(()),
        _ => Err("unsupported or inconsistent transaction type"),
    }
}

fn credit(account: &mut Account, price: u128, units: u64) -> Result<(), InvalidTransaction> {
    // A u128 price times u64 gas fits in 192 bits.
    let value = U256::from(price) * U256::from(units);
    account.info.balance = account
        .info
        .balance
        .checked_add(value)
        .ok_or(InvalidTransaction::OverflowPaymentInTransaction)?;
    Ok(())
}

fn settle_gas(
    result: &mut ExecutionResult,
    spec: SpecId,
    limit: u64,
    initial: InitialAndFloorGas,
    auth_refund: u64,
) -> Option<u64> {
    let mut gas = Gas::new(limit);
    if !gas.record_cost(initial.initial_gas) || !gas.record_cost(result.gas_used()) {
        return None;
    }
    // A failed execution drops its own refund but keeps the authorization refund.
    let refund = match result {
        ExecutionResult::Success { gas_refunded, .. } => gas_refunded.checked_add(auth_refund)?,
        _ => auth_refund,
    };
    post_execution::refund(spec, &mut gas, i64::try_from(refund).ok()?);
    // Check before the calldata floor can mask a partial native spend.
    if matches!(result, ExecutionResult::Halt { .. }) && gas.remaining() != 0 {
        return None;
    }
    post_execution::eip7623_check_gas_floor(&mut gas, initial);
    match result {
        ExecutionResult::Success {
            gas_used,
            gas_refunded,
            ..
        } => {
            *gas_used = gas.used();
            *gas_refunded = gas.refunded() as u64;
        }
        ExecutionResult::Revert { gas_used, .. } | ExecutionResult::Halt { gas_used, .. } => {
            *gas_used = gas.used()
        }
    }
    Some(gas.used())
}

#[cfg(test)]
mod tests {
    use super::*;
    use revm::{
        context::result::{Output, SuccessReason},
        primitives::{Bytes, B256},
    };

    mod sender_checks {
        use super::*;
        use revm::{database::InMemoryDB, primitives::Address};

        fn check(
            info: AccountInfo,
            nonce: u64,
            skip_code: bool,
            skip_nonce: bool,
        ) -> Result<AccountInfo, EVMError<std::convert::Infallible>> {
            let mut db = InMemoryDB::default();
            let tx = TxEnv {
                nonce,
                ..Default::default()
            };
            db.insert_account_info(tx.caller, info);
            validate_sender(&mut db, &tx, skip_code, skip_nonce)
        }

        fn contract() -> AccountInfo {
            AccountInfo::default().with_code(Bytecode::new_legacy(Bytes::from_static(&[0])))
        }

        #[test]
        fn absent_sender_has_zero_nonce() {
            let mut db = InMemoryDB::default();
            let result = validate_sender(&mut db, &TxEnv::default(), false, false).unwrap();
            assert_eq!(result, AccountInfo::default());
        }

        #[test]
        fn empty_hash_needs_no_code_materialization() {
            let info = AccountInfo {
                code: None,
                ..Default::default()
            };
            assert!(check(info, 0, false, false).unwrap().code.is_none());
        }

        #[test]
        fn disabled_nonce_check_preserves_state_nonce_and_balance() {
            let info = AccountInfo {
                nonce: 4,
                balance: U256::from(44),
                ..Default::default()
            };
            assert_eq!(check(info.clone(), 1, false, true).unwrap(), info);
        }

        #[test]
        fn disabled_nonce_check_does_not_skip_code_rule() {
            assert_eq!(
                check(contract(), 7, false, true).unwrap_err(),
                EVMError::Transaction(InvalidTransaction::RejectCallerWithCode)
            );
        }

        #[test]
        fn disabled_code_rule_does_not_enable_contract_senders() {
            assert!(matches!(
                check(contract(), 0, true, false),
                Err(EVMError::Custom(_))
            ));
        }

        #[test]
        fn nonce_still_checked_when_code_rule_disabled() {
            assert_eq!(
                check(contract(), 1, true, false).unwrap_err(),
                EVMError::Transaction(InvalidTransaction::NonceTooHigh { tx: 1, state: 0 })
            );
        }

        #[test]
        fn delegated_sender_still_checks_nonce() {
            let mut info = AccountInfo::default().with_code(Bytecode::new_eip7702(Address::ZERO));
            info.nonce = 5;
            assert_eq!(
                check(info, 4, false, false).unwrap_err(),
                EVMError::Transaction(InvalidTransaction::NonceTooLow { tx: 4, state: 5 })
            );
        }

        fn designated() -> AccountInfo {
            AccountInfo::default().with_code(Bytecode::new_eip7702(Address::repeat_byte(0x45)))
        }

        #[test]
        fn designation_is_valid_with_standard_checks() {
            let info = designated();
            assert_eq!(
                check(info.clone(), 0, false, false).unwrap().code,
                info.code
            );
        }

        #[test]
        fn designation_is_valid_with_disabled_checks() {
            assert!(check(designated(), 1, true, true).is_ok());
        }

        #[test]
        fn designation_is_valid_at_nonce_boundary() {
            let mut info = designated();
            info.nonce = u64::MAX - 1;
            assert_eq!(
                check(info, u64::MAX - 1, false, false).unwrap().nonce,
                u64::MAX - 1
            );
        }

        #[test]
        fn high_nonce_still_fails_for_designation() {
            assert_eq!(
                check(designated(), 1, false, false).unwrap_err(),
                EVMError::Transaction(InvalidTransaction::NonceTooHigh { tx: 1, state: 0 })
            );
        }

        #[test]
        fn designation_requires_nonempty_hash() {
            let mut info = designated();
            info.code_hash = AccountInfo::default().code_hash;
            assert!(!supported_sender(&info));
        }

        #[test]
        fn designation_requires_its_own_hash() {
            let mut info = designated();
            info.code_hash = Bytecode::new_eip7702(Address::ZERO).hash_slow();
            assert!(!supported_sender(&info));
        }

        #[test]
        fn designation_rejects_legacy_encoding() {
            let bytes = designated().code.unwrap().original_bytes();
            let info = AccountInfo::default().with_code(Bytecode::new_legacy(bytes));
            assert!(!supported_sender(&info));
        }

        #[test]
        fn designation_rejects_inconsistent_target() {
            let mut info = designated();
            let Some(Bytecode::Eip7702(marker)) = &mut info.code else {
                unreachable!()
            };
            marker.delegated_address = Address::ZERO;
            assert!(!supported_sender(&info));
        }

        #[test]
        fn designation_rejects_unknown_version() {
            let mut info = designated();
            let Some(Bytecode::Eip7702(marker)) = &mut info.code else {
                unreachable!()
            };
            marker.version = 1;
            assert!(!supported_sender(&info));
        }

        #[test]
        fn designation_rejects_truncated_encoding_even_with_matching_hash() {
            let mut info = designated();
            let Some(Bytecode::Eip7702(marker)) = &mut info.code else {
                unreachable!()
            };
            marker.raw = Bytes::from_static(&[0xef, 1, 0]);
            info.code_hash = info.code.as_ref().unwrap().hash_slow();
            assert!(!supported_sender(&info));
        }

        #[test]
        fn missing_nonempty_hash_cannot_authorize_a_sender() {
            let info = AccountInfo::default().with_code_hash(B256::repeat_byte(1));
            assert!(matches!(
                check(info, 0, false, false),
                Err(EVMError::Custom(_))
            ));
        }

        #[test]
        fn empty_inline_code_does_not_clear_nonempty_hash() {
            let info = AccountInfo {
                code_hash: B256::repeat_byte(1),
                code: Some(Bytecode::default()),
                ..Default::default()
            };
            assert!(matches!(
                check(info, 0, false, false),
                Err(EVMError::Custom(_))
            ));
        }
    }

    fn result(used: u64, refund: u64) -> ExecutionResult {
        ExecutionResult::Success {
            reason: SuccessReason::Stop,
            gas_used: used,
            gas_refunded: refund,
            logs: vec![],
            output: Output::Call(Bytes::new()),
        }
    }
    fn halted(gas_used: u64) -> ExecutionResult {
        ExecutionResult::Halt {
            reason: revm::context::result::HaltReason::InvalidJump,
            gas_used,
        }
    }

    #[test]
    fn halt_includes_intrinsic_gas() {
        let mut r = halted(79_000);
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::CANCUN,
                100_000,
                InitialAndFloorGas::new(21_000, 0),
                0
            ),
            Some(100_000)
        );
        assert_eq!(r, halted(100_000));
    }

    #[test]
    fn halt_cannot_be_rounded_up_by_floor() {
        let mut r = halted(78_999);
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::PRAGUE,
                100_000,
                InitialAndFloorGas::new(21_000, 100_000),
                0
            ),
            None
        );
        assert_eq!(r, halted(78_999));
    }

    #[test]
    fn halt_with_no_execution_budget() {
        let mut r = halted(0);
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::CANCUN,
                21_000,
                InitialAndFloorGas::new(21_000, 0),
                0
            ),
            Some(21_000)
        );
        assert_eq!(r, halted(21_000));
    }

    #[test]
    fn legacy_half_cap_includes_intrinsic_cost() {
        let mut r = result(5_000, 15_000);
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::BERLIN,
                30_000,
                InitialAndFloorGas::new(21_000, 0),
                0
            ),
            Some(13_000)
        );
        assert_eq!(r, result(13_000, 13_000));
    }
    #[test]
    fn london_fifth_cap_rounds_down() {
        let mut r = result(9_004, 15_000);
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::LONDON,
                31_000,
                InitialAndFloorGas::new(21_000, 0),
                0
            ),
            Some(24_004)
        );
        assert_eq!(r, result(24_004, 6_000));
    }
    #[test]
    fn calldata_floor_cancels_refund() {
        let mut r = result(3_000, 2_000);
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::PRAGUE,
                30_000,
                InitialAndFloorGas::new(21_100, 23_000),
                0
            ),
            Some(23_000)
        );
        assert_eq!(r, result(23_000, 0));
    }
    #[test]
    fn floor_applies_even_on_revert() {
        let mut r = ExecutionResult::Revert {
            gas_used: 4,
            output: Bytes::new(),
        };
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::PRAGUE,
                22_000,
                InitialAndFloorGas::new(21_016, 21_040),
                0
            ),
            Some(21_040)
        );
    }
    #[test]
    fn excess_native_spend_cannot_wrap() {
        let mut r = result(u64::MAX, 0);
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::CANCUN,
                30_000,
                InitialAndFloorGas::new(21_000, 0),
                0
            ),
            None
        );
    }
    #[test]
    fn native_refund_must_fit_signed_counter() {
        let mut r = result(1, u64::MAX);
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::CANCUN,
                30_000,
                InitialAndFloorGas::new(21_000, 0),
                0
            ),
            None
        );
    }
    #[test]
    fn credit_overflow_does_not_mutate_balance() {
        let mut account = Account::default();
        account.info.balance = U256::MAX;
        assert_eq!(
            credit(&mut account, 1, 1),
            Err(InvalidTransaction::OverflowPaymentInTransaction)
        );
        assert_eq!(account.info.balance, U256::MAX);
    }
    #[test]
    fn credit_preserves_high_bits() {
        let mut account = Account::default();
        credit(&mut account, 1_u128 << 127, 4).unwrap();
        assert_eq!(account.info.balance, U256::from(1) << 129);
    }
    fn blob() -> TxEnv {
        TxEnv::builder()
            .gas_limit(50_000)
            .gas_price(11)
            .gas_priority_fee(Some(3))
            .max_fee_per_blob_gas(8)
            .blob_hashes(vec![B256::repeat_byte(1); 2])
            .build()
            .unwrap()
    }

    #[test]
    fn builder_derived_blob_type_is_accepted() {
        assert_eq!(check_envelope(&blob()), Ok(()));
    }

    #[test]
    fn raw_blob_creation_is_rejected() {
        let mut tx = blob();
        tx.kind = revm::primitives::TxKind::Create;
        assert!(check_envelope(&tx).is_err());
    }

    #[test]
    fn explicit_zero_tip_is_valid_but_omitted_tip_is_not() {
        let mut tx = blob();
        tx.gas_priority_fee = Some(0);
        assert!(check_envelope(&tx).is_ok());
        tx.gas_priority_fee = None;
        assert!(check_envelope(&tx).is_err());
    }

    #[test]
    fn other_envelopes_reject_an_unaccompanied_blob_fee() {
        for tx_type in 0..=2 {
            let tx = TxEnv {
                tx_type,
                gas_priority_fee: (tx_type == 2).then_some(1),
                max_fee_per_blob_gas: 1,
                ..Default::default()
            };
            assert!(check_envelope(&tx).is_err());
        }
    }

    #[test]
    fn dynamic_fee_cannot_hide_hashes_with_zero_blob_cap() {
        let mut tx = blob();
        tx.tx_type = 2;
        tx.max_fee_per_blob_gas = 0;
        assert!(check_envelope(&tx).is_err());
    }

    #[test]
    fn blob_fields_do_not_promote_custom_envelopes() {
        for tx_type in [4, 5, 255] {
            let mut tx = blob();
            tx.tx_type = tx_type;
            assert!(check_envelope(&tx).is_err());
        }
    }

    #[test]
    fn blob_call_may_carry_an_access_list() {
        let mut tx = blob();
        tx.access_list.0.push(Default::default());
        assert!(check_envelope(&tx).is_ok());
    }

    #[test]
    fn blob_call_cannot_mix_authorizations() {
        let mut tx = blob();
        tx.authorization_list = TxEnv::builder()
            .tx_type(Some(4))
            .build_fill()
            .authorization_list;
        assert!(!tx.authorization_list.is_empty());
        assert!(check_envelope(&tx).is_err());
    }

    #[test]
    fn failed_execution_keeps_only_the_authorization_refund() {
        for mut failed in [
            halted(54_000),
            ExecutionResult::Revert {
                gas_used: 54_000,
                output: Bytes::new(),
            },
        ] {
            let initial = InitialAndFloorGas::new(46_000, 0);
            let used = settle_gas(&mut failed, SpecId::PRAGUE, 100_000, initial, 12_500);
            assert_eq!((used, failed.gas_used()), (Some(87_500), 87_500));
        }
    }

    #[test]
    fn combined_refund_overflow_is_rejected() {
        let initial = InitialAndFloorGas::new(21_000, 0);
        let mut r = result(9_000, u64::MAX);
        assert_eq!(
            settle_gas(&mut r, SpecId::PRAGUE, 100_000, initial, 1),
            None
        );
    }

    #[test]
    fn blob_prepayment_does_not_change_refund_cap() {
        let mut r = result(9_000, 20_000);
        assert_eq!(
            settle_gas(
                &mut r,
                SpecId::CANCUN,
                blob().gas_limit,
                InitialAndFloorGas::new(21_000, 0),
                0
            ),
            Some(24_000)
        );
        assert_eq!(r, result(24_000, 6_000));
    }

    #[test]
    fn maximum_blob_cost_does_not_wrap_payment_sum() {
        let mut tx = blob();
        tx.value = U256::MAX - U256::from(tx.gas_limit) * U256::from(tx.gas_price);
        assert_eq!(
            tx.max_balance_spending(),
            Err(InvalidTransaction::OverflowPaymentInTransaction)
        );
    }

    #[test]
    fn unsupported_or_incomplete_envelopes_do_not_fall_back_to_legacy() {
        for tx_type in [3, 4, 5, 255] {
            assert!(check_envelope(&TxEnv {
                tx_type,
                ..Default::default()
            })
            .is_err());
        }
    }
    #[test]
    fn hidden_blob_or_priority_fields_are_rejected() {
        let mut tx = TxEnv {
            tx_type: 0,
            blob_hashes: vec![B256::ZERO],
            ..Default::default()
        };
        assert!(check_envelope(&tx).is_err());
        tx.blob_hashes.clear();
        tx.gas_priority_fee = Some(0);
        assert!(check_envelope(&tx).is_err());
    }
}
