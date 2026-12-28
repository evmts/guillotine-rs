//! Compare precompiles, external code hashes and legacy call gas with REVM.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::{
        result::{ExecutionResult, HaltReason, OutOfGasError, ResultAndState},
        TxEnv,
    },
    database::InMemoryDB,
    primitives::{address, hardfork::SpecId, hex, Address, Bytes, TxKind, KECCAK_EMPTY, U256},
    state::{AccountInfo, Bytecode},
    Context, DatabaseCommit, DatabaseRef, ExecuteEvm, MainBuilder, MainContext,
};

const OWNER: Address = address!("7811223344556677889900112233445566778899");
const TARGET: Address = address!("1000000000000000000000000000000000000000");
const OTHER: Address = address!("3000000000000000000000000000000000000000");
const ABSENT: Address = address!("4000000000000000000000000000000000000000");
const FORKS: [SpecId; 14] = [
    SpecId::FRONTIER,
    SpecId::HOMESTEAD,
    SpecId::TANGERINE,
    SpecId::SPURIOUS_DRAGON,
    SpecId::BYZANTIUM,
    SpecId::PETERSBURG,
    SpecId::ISTANBUL,
    SpecId::BERLIN,
    SpecId::LONDON,
    SpecId::MERGE,
    SpecId::SHANGHAI,
    SpecId::CANCUN,
    SpecId::PRAGUE,
    SpecId::OSAKA,
];

fn precompile(number: u16) -> Address {
    let mut bytes = [0; 20];
    bytes[18..].copy_from_slice(&number.to_be_bytes());
    bytes.into()
}

fn account(code: &[u8], balance: u64, nonce: u64) -> AccountInfo {
    AccountInfo {
        balance: U256::from(balance),
        nonce,
        ..Default::default()
    }
    .with_code(Bytecode::new_legacy(Bytes::copy_from_slice(code)))
}

fn database(code: &[u8]) -> InMemoryDB {
    let mut db = InMemoryDB::default();
    db.insert_account_info(OWNER, account(&[], 1_000_000_000, 3));
    db.insert_account_info(TARGET, account(code, 21, 1));
    db
}

fn call(to: Address, input: &[u8]) -> TxEnv {
    TxEnv::builder()
        .caller(OWNER)
        .kind(TxKind::Call(to))
        .gas_limit(2_000_000)
        .gas_price(11)
        .nonce(3)
        .data(Bytes::copy_from_slice(input))
        .build()
        .unwrap()
}

/// Run both engines and require the same result, including gas and errors.
fn same(db: &InMemoryDB, tx: TxEnv, spec: SpecId) -> (ResultAndState, ResultAndState) {
    let make = || {
        Context::mainnet()
            .modify_cfg_chained(|cfg| cfg.spec = spec)
            .modify_block_chained(|block| {
                block.gas_limit = 30_000_000;
                block.basefee = 0;
            })
            .with_db(db.clone())
    };
    let expected = make().build_mainnet().transact(tx.clone()).unwrap();
    let actual = GuillotineMiniEvm::try_new(make())
        .unwrap()
        .transact_with_accounting(tx)
        .unwrap();
    assert_eq!(actual.result, expected.result, "{spec:?}");
    (actual, expected)
}

fn output(result: &ResultAndState) -> &[u8] {
    result.result.output().expect("success or revert")
}

/// Forward calldata to `to` and return the call flag, the return size and data.
fn forward(to: Address, gas: u32, spec: SpecId) -> Vec<u8> {
    let mut code = vec![0x36, 0x60, 0, 0x60, 0, 0x37, 0x60, 0, 0x60, 0, 0x36];
    code.extend([0x60, 0, 0x60, 0, 0x73]);
    code.extend_from_slice(to.as_slice());
    code.push(0x63);
    code.extend_from_slice(&gas.to_be_bytes());
    code.extend([0xf1, 0x60, 0, 0x52]);
    if spec >= SpecId::BYZANTIUM {
        code.extend([0x3d, 0x60, 32, 0x52, 0x3d, 0x60, 0, 0x60, 64, 0x3e]);
        code.extend([0x3d, 0x60, 64, 1, 0x60, 0, 0xf3]);
    } else {
        code.extend([0x60, 32, 0x60, 0, 0xf3]);
    }
    code
}

/// Call directly and through a contract, then return the direct output.
fn both_paths(number: u16, input: &[u8], spec: SpecId) -> ResultAndState {
    let to = precompile(number);
    let db = database(&forward(to, 500_000, spec));
    same(&db, call(TARGET, input), spec);
    same(&db, call(to, input), spec).0
}

fn modexp(base: &[u8], exponent: &[u8], modulus: &[u8]) -> Vec<u8> {
    let mut input = Vec::new();
    for part in [base, exponent, modulus] {
        input.extend_from_slice(&U256::from(part.len()).to_be_bytes::<32>());
    }
    for part in [base, exponent, modulus] {
        input.extend_from_slice(part);
    }
    input
}

mod precompiles {
    use super::*;

    #[test]
    fn modexp_accepts_full_width_u64_operands() {
        // Products exceed 64 bits. (2^64 - 2)^3 mod (2^64 - 1) = -1.
        let base = (u64::MAX - 1).to_be_bytes();
        let input = modexp(&base, &[3], &u64::MAX.to_be_bytes());
        for spec in FORKS.into_iter().filter(|s| *s >= SpecId::BYZANTIUM) {
            assert_eq!(output(&both_paths(5, &input, spec)), base);
        }
    }

    #[test]
    fn modexp_pads_missing_input_with_zeros() {
        let full = modexp(&[2], &[5], &[7]);
        for len in 0..=full.len() {
            for spec in [SpecId::BYZANTIUM, SpecId::BERLIN, SpecId::OSAKA] {
                both_paths(5, &full[..len], spec);
            }
        }
        assert_eq!(output(&both_paths(5, &full, SpecId::OSAKA)), [4]);
        assert!(output(&both_paths(5, &[], SpecId::BERLIN)).is_empty());
    }

    #[test]
    fn modexp_zero_exponent_and_modulus_follow_eip_198() {
        for spec in [SpecId::BYZANTIUM, SpecId::BERLIN, SpecId::OSAKA] {
            for (base, exponent, modulus, expected) in [(3, 0, 1, 0), (0, 0, 7, 1), (3, 2, 0, 0)] {
                let input = modexp(&[base], &[exponent], &[modulus]);
                assert_eq!(output(&both_paths(5, &input, spec)), [expected]);
            }
        }
    }

    #[test]
    fn bn254_accepts_valid_and_truncated_points() {
        // Doubling the generator is the same through ECADD and ECMUL.
        let word = |n: u64| U256::from(n).to_be_bytes::<32>();
        let g = [word(1), word(2)].concat();
        let sum = [g.clone(), g.clone()].concat();
        let product = [g, word(2).to_vec()].concat();
        for spec in [SpecId::BYZANTIUM, SpecId::ISTANBUL, SpecId::OSAKA] {
            let added = both_paths(6, &sum, spec);
            assert_eq!(output(&added), output(&both_paths(7, &product, spec)));
            assert!(output(&added).iter().any(|byte| *byte != 0));
            assert_eq!(output(&both_paths(6, &[], spec)), [0; 64]);
            assert_eq!(output(&both_paths(8, &[], spec))[31], 1);
        }
    }

    #[test]
    fn ecrecover_returns_nothing_for_an_invalid_signature() {
        for spec in FORKS {
            assert!(output(&both_paths(1, &[], spec)).is_empty());
            assert!(output(&both_paths(1, &[0x11; 128], spec)).is_empty());
        }
    }

    #[test]
    fn bls_addresses_follow_the_final_eip_2537_layout() {
        // Points at infinity are valid. Only the listed length is accepted.
        for (number, len) in [
            (0x0b, 256),
            (0x0c, 160),
            (0x0d, 512),
            (0x0e, 288),
            (0x0f, 384),
            (0x10, 64),
            (0x11, 128),
        ] {
            for spec in [SpecId::PRAGUE, SpecId::OSAKA] {
                assert!(both_paths(number, &vec![0; len], spec).result.is_success());
                assert!(both_paths(number, &vec![0; len - 1], spec).result.is_halt());
            }
        }
        for number in [0x12, 0x13] {
            for spec in [SpecId::PRAGUE, SpecId::OSAKA] {
                let result = both_paths(number, &[1; 128], spec);
                assert!(result.result.is_success() && output(&result).is_empty());
            }
        }
    }

    #[test]
    fn p256_verifies_from_osaka() {
        // The first valid vector in the REVM secp256r1 tests.
        let mut input = hex!("4cee90eb86eaa050036147a12d49004b6b9c72bd725d39d4785011fe190f0b4da73bd4903f0ce3b639bbbf6e8e80d16931ff4bcf5993d58468e8fb19086e8cac36dbcd03009df8c59286b162af3bd7fcc0450c9aa81be5d10d312af6c66b1d604aebd3099c618202fcfe16ae7770b0c49ab5eadf74b754204a3bb6060e44eff37618b065f9832de4ca6ca971a7a1adc826d0f7c00181a5fb2ddf79ae00b4e10e");
        let yes = both_paths(0x100, &input, SpecId::OSAKA);
        assert_eq!(output(&yes), U256::from(1).to_be_bytes::<32>());
        assert!(output(&both_paths(0x100, &input, SpecId::PRAGUE)).is_empty());
        input[0] ^= 1;
        assert!(output(&both_paths(0x100, &input, SpecId::OSAKA)).is_empty());
    }

    #[test]
    fn exactly_the_active_precompiles_start_warm() {
        for spec in FORKS {
            for number in (0..=0x15).chain([0xff, 0x100, 0x101]) {
                let mut code = vec![0x73];
                code.extend_from_slice(precompile(number).as_slice());
                code.extend([0x31, 0]);
                same(&database(&code), call(TARGET, &[]), spec);
            }
        }
    }

    #[test]
    fn a_failed_top_level_call_reports_the_revm_error() {
        let failed = both_paths(9, &[0; 212], SpecId::OSAKA);
        let ExecutionResult::Halt { reason, gas_used } = failed.result else {
            panic!("{:?}", failed.result);
        };
        assert_eq!(
            reason,
            HaltReason::PrecompileErrorWithContext("wrong input length for blake2".into())
        );
        assert_eq!(gas_used, 2_000_000);
    }

    #[test]
    fn stored_code_never_replaces_a_nested_precompile() {
        let identity = precompile(4);
        let mut db = database(&forward(identity, 500_000, SpecId::OSAKA));
        db.insert_account_info(identity, account(&[0x5f, 0x5f, 0xfd], 0, 1));
        let copied = same(&db, call(TARGET, b"payload"), SpecId::OSAKA).0;
        assert_eq!(&output(&copied)[64..], b"payload");
    }

    #[test]
    fn structured_inputs_match_revm_on_every_fork() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move |bound: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % bound as u64) as usize
        };
        const SIZES: [usize; 13] = [0, 1, 32, 64, 96, 128, 160, 192, 213, 256, 288, 384, 512];
        const WIDTHS: [usize; 8] = [0, 1, 7, 8, 9, 32, 33, 64];
        const GAS: [u32; 8] = [0, 199, 200, 3_000, 6_900, 60_000, 500_000, 500_000];
        for spec in FORKS {
            for number in (1..=0x12).chain([0x100]) {
                for _ in 0..12 {
                    let input = if number == 5 {
                        let mut part = || -> Vec<u8> {
                            (0..WIDTHS[next(8)]).map(|_| next(256) as u8).collect()
                        };
                        let mut input = modexp(&part(), &part(), &part());
                        input.truncate(input.len() - next(input.len().min(40)));
                        input
                    } else {
                        let style = next(3);
                        (0..SIZES[next(13)])
                            .map(|i| match style {
                                0 => 0,
                                1 => u8::from(i % 32 == 31),
                                _ => next(256) as u8,
                            })
                            .collect()
                    };
                    let to = precompile(number);
                    let db = database(&forward(to, GAS[next(8)], spec));
                    same(&db, call(TARGET, &input), spec);
                    same(&db, call(to, &input), spec);
                }
            }
        }
    }
}

mod code_hash {
    use super::*;

    fn hash(code: &[u8]) -> U256 {
        U256::from_be_bytes(revm::primitives::keccak256(code).0)
    }

    /// Return EXTCODEHASH for each address in order.
    fn program(targets: &[Address]) -> Vec<u8> {
        let mut code = Vec::new();
        for (i, target) in targets.iter().enumerate() {
            code.push(0x73);
            code.extend_from_slice(target.as_slice());
            code.extend([0x3f, 0x60, i as u8 * 32, 0x52]);
        }
        code.extend([0x60, targets.len() as u8 * 32, 0x60, 0, 0xf3]);
        code
    }

    fn hashes(db: &InMemoryDB, spec: SpecId) -> Vec<U256> {
        output(&same(db, call(TARGET, &[]), spec).0)
            .chunks(32)
            .map(U256::from_be_slice)
            .collect()
    }

    #[test]
    fn hashes_deployed_code_instead_of_a_constant() {
        let code = program(&[TARGET, OTHER, OTHER]);
        let mut db = database(&code);
        db.insert_account_info(OTHER, account(&[0x5b; 700], 0, 1));
        let expect = |bytes: &[u8]| hash(bytes);
        for spec in FORKS.into_iter().filter(|s| *s >= SpecId::PETERSBURG) {
            let other = expect(&[0x5b; 700]);
            assert_eq!(hashes(&db, spec), [expect(&code), other, other]);
        }
    }

    #[test]
    fn missing_and_empty_accounts_hash_to_zero() {
        let mut db = database(&program(&[ABSENT, OTHER, OWNER, precompile(4)]));
        db.insert_account_info(OTHER, account(&[], 0, 0));
        for spec in FORKS.into_iter().filter(|s| *s >= SpecId::PETERSBURG) {
            let empty = U256::from_be_bytes(KECCAK_EMPTY.0);
            assert_eq!(
                hashes(&db, spec),
                [U256::ZERO, U256::ZERO, empty, U256::ZERO]
            );
        }
    }

    #[test]
    fn balance_or_nonce_alone_makes_an_account_nonempty() {
        let mut db = database(&program(&[ABSENT, OTHER]));
        db.insert_account_info(ABSENT, account(&[], 1, 0));
        db.insert_account_info(OTHER, account(&[], 0, 1));
        let empty = U256::from_be_bytes(KECCAK_EMPTY.0);
        assert_eq!(hashes(&db, SpecId::OSAKA), [empty, empty]);
    }

    #[test]
    fn delegated_accounts_hash_the_designation() {
        let mut db = database(&program(&[ABSENT, OTHER]));
        db.insert_account_info(OTHER, account(&[1, 2, 3], 0, 1));
        let designation = Bytecode::new_eip7702(OTHER);
        let raw = designation.original_bytes();
        db.insert_account_info(ABSENT, AccountInfo::default().with_code(designation));
        let got = hashes(&db, SpecId::PRAGUE);
        assert_eq!(got[0], hash(&raw));
        assert_ne!(got[0], got[1]);
    }

    #[test]
    fn sees_a_child_deployed_in_the_same_transaction() {
        // Deploy one byte of code, then hash the new address before and after
        // reading an unrelated account.
        let mut code = vec![0x60, 0x5b, 0x5f, 0x53, 0x68];
        code.extend([0x60, 0x5b, 0x5f, 0x53, 0x60, 1, 0x5f, 0xf3, 0]);
        code.extend([0x5f, 0x52, 0x60, 9, 0x60, 23, 0x5f, 0xf0]);
        code.extend([0x3f, 0x5f, 0x52, 0x60, 32, 0x5f, 0xf3]);
        let got = hashes(&database(&code), SpecId::CANCUN);
        assert_eq!(got, [hash(&[0x5b])]);
    }
}

mod legacy_call_gas {
    use super::*;

    fn program(op: u8, gas: U256, value: u8) -> Vec<u8> {
        let mut code = vec![0x60, 0, 0x60, 0, 0x60, 0, 0x60, 0];
        if op != 0xf4 {
            code.extend([0x60, value]);
        }
        code.push(0x73);
        code.extend_from_slice(OTHER.as_slice());
        code.push(0x7f);
        code.extend_from_slice(&gas.to_be_bytes::<32>());
        code.extend([op, 0x60, 0, 0x52, 0x60, 32, 0x60, 0, 0xf3]);
        code
    }

    fn run(op: u8, gas: U256, value: u8, spec: SpecId) -> ExecutionResult {
        let mut db = database(&program(op, gas, value));
        db.insert_account_info(OTHER, account(&[0x5a, 0x50, 0], 0, 1));
        let mut tx = call(TARGET, &[]);
        tx.gas_limit = 100_000;
        same(&db, tx, spec).0.result
    }

    fn opcodes(spec: SpecId) -> &'static [u8] {
        if spec == SpecId::FRONTIER {
            &[0xf1, 0xf2]
        } else {
            &[0xf1, 0xf2, 0xf4]
        }
    }

    #[test]
    fn requesting_more_than_remains_runs_out_of_gas() {
        let out = HaltReason::OutOfGas(OutOfGasError::Basic);
        for spec in [SpecId::FRONTIER, SpecId::HOMESTEAD] {
            for op in opcodes(spec) {
                for gas in [U256::from(100_000), U256::from(u64::MAX), U256::MAX] {
                    for value in [0, 1] {
                        let got = run(*op, gas, value, spec);
                        let ExecutionResult::Halt { reason, gas_used } = got else {
                            panic!("{spec:?} {op:x} {got:?}");
                        };
                        assert_eq!((reason, gas_used), (out.clone(), 100_000));
                    }
                }
            }
        }
    }

    #[test]
    fn the_largest_affordable_request_succeeds() {
        // Seven or six pushes cost three gas each and the call itself costs 40.
        for spec in [SpecId::FRONTIER, SpecId::HOMESTEAD] {
            for op in opcodes(spec) {
                let pushes = if *op == 0xf4 { 18 } else { 21 };
                let limit = U256::from(79_000 - pushes - 40);
                // The child returns enough gas to finish the caller.
                assert!(run(*op, limit, 0, spec).is_success());
                assert!(run(*op, limit + U256::from(1), 0, spec).is_halt());
            }
        }
    }

    #[test]
    fn eip_150_still_caps_the_request() {
        for spec in FORKS.into_iter().filter(|s| *s >= SpecId::TANGERINE) {
            for op in opcodes(spec) {
                assert!(run(*op, U256::MAX, 0, spec).is_success());
            }
        }
    }
}

#[test]
fn a_destroyed_constructor_leaves_no_prefunded_balance() {
    // PUSH20 OTHER, SELFDESTRUCT inside a top-level deployment.
    let mut init = vec![0x73];
    init.extend_from_slice(OTHER.as_slice());
    init.push(0xff);
    let created = OWNER.create(3);
    let mut db = database(&[]);
    db.insert_account_info(created, account(&[], 77, 0));
    let mut tx = call(TARGET, &init);
    tx.kind = TxKind::Create;
    tx.value = U256::from(5);
    for spec in FORKS {
        let (actual, expected) = same(&db, tx.clone(), spec);
        let commit = |state: ResultAndState| {
            let mut db = db.clone();
            db.commit(state.state);
            [created, OTHER].map(|a| db.basic_ref(a).unwrap().unwrap_or_default().balance)
        };
        let after = commit(actual);
        assert_eq!(after, commit(expected), "{spec:?}");
        assert_eq!(after, [U256::ZERO, U256::from(82)]);
    }
}

/// Calls OTHER twice. OTHER pays TARGET and destroys itself each time.
#[test]
fn repeated_selfdestruct_earns_one_refund() {
    let mut destroy = vec![0x73];
    destroy.extend_from_slice(TARGET.as_slice());
    destroy.push(0xff);
    let mut code = Vec::new();
    for _ in 0..2 {
        code.extend([0x60, 0, 0x60, 0, 0x60, 0, 0x60, 0, 0x60, 1, 0x73]);
        code.extend_from_slice(OTHER.as_slice());
        code.extend([0x62, 1, 0, 0, 0xf1, 0x50]);
    }
    // Spend enough gas that the refund cap does not hide a second refund.
    code.extend([0x60, 1, 0x60, 0, 0x55, 0x60, 1, 0x60, 1, 0x55]);
    code.extend([0x60, 1, 0x60, 2, 0x55, 0x60, 1, 0x60, 3, 0x55]);
    let mut db = database(&code);
    db.insert_account_info(OTHER, account(&destroy, 9, 1));
    for spec in FORKS {
        let ExecutionResult::Success { gas_refunded, .. } =
            same(&db, call(TARGET, &[]), spec).0.result
        else {
            panic!("{spec:?} should succeed");
        };
        let refund = if spec >= SpecId::LONDON { 0 } else { 24_000 };
        assert_eq!(gas_refunded, refund, "{spec:?}");
    }
}
