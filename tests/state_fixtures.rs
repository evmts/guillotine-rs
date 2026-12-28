//! Run Ethereum's published state tests through the adapter and REVM.
//!
//! Set `STATE_FIXTURES` to an extracted `state_tests` directory of an
//! execution-spec-tests release. Without it the test only prints a reminder.
//! `STATE_SHARD=2/8` runs the second of eight equal parts and
//! `STATE_FILTER` keeps the test names that contain a string.
//!
//! The fixture decides whether a transaction is valid and which state it
//! leaves. The adapter must agree with both, and must return REVM's result.
//! The one exception is a creation over an account that has only storage.
//! REVM 30 cannot see that storage through its `Database` trait, so it deploys
//! where EIP-7610 reports a collision. The adapter follows REVM there.

use guillotine_rs::GuillotineMiniEvm;
use revm::{
    context::{either::Either, transaction::AccessList, BlockEnv, TxEnv},
    context_interface::{
        block::BlobExcessGasAndPrice,
        transaction::{AccessListItem, Authorization, SignedAuthorization},
    },
    database::InMemoryDB,
    primitives::{hardfork::SpecId, Address, Bytes, TxKind, B256, U256},
    state::{AccountInfo, Bytecode},
    Context, DatabaseCommit, ExecuteEvm, MainBuilder, MainContext,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Mutex,
    },
    time::Instant,
};

type Alloc = BTreeMap<Address, (U256, u64, Bytes, BTreeMap<U256, U256>)>;

fn word(value: &Value) -> U256 {
    let text = value.as_str().expect("a hexadecimal string");
    match text.strip_prefix("0x") {
        Some("") => U256::ZERO,
        Some(digits) => U256::from_str_radix(digits, 16).expect("a 256-bit word"),
        None => U256::from_str_radix(text, 10).expect("a decimal word"),
    }
}
fn short(value: &Value) -> u64 {
    word(value).to()
}
fn bytes(value: &Value) -> Bytes {
    value.as_str().unwrap().parse().expect("hexadecimal bytes")
}
fn address(value: &Value) -> Address {
    value.as_str().unwrap().parse().expect("an address")
}
fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn fork(name: &str) -> Option<SpecId> {
    Some(match name {
        "Frontier" => SpecId::FRONTIER,
        "Homestead" => SpecId::HOMESTEAD,
        "EIP150" | "TangerineWhistle" => SpecId::TANGERINE,
        "EIP158" | "SpuriousDragon" => SpecId::SPURIOUS_DRAGON,
        "Byzantium" => SpecId::BYZANTIUM,
        "ConstantinopleFix" | "Petersburg" => SpecId::PETERSBURG,
        "Istanbul" => SpecId::ISTANBUL,
        "Berlin" => SpecId::BERLIN,
        "London" => SpecId::LONDON,
        "Paris" | "Merge" => SpecId::MERGE,
        "Shanghai" => SpecId::SHANGHAI,
        "Cancun" => SpecId::CANCUN,
        "Prague" => SpecId::PRAGUE,
        "Osaka" => SpecId::OSAKA,
        _ => return None,
    })
}

fn alloc(value: &Value) -> Alloc {
    let accounts = value.as_object().expect("an account map");
    accounts
        .iter()
        .map(|(key, account)| {
            let storage = account["storage"].as_object();
            let slots = storage
                .into_iter()
                .flatten()
                .map(|(slot, value)| (word(&Value::from(slot.as_str())), word(value)))
                .filter(|(_, value)| !value.is_zero())
                .collect();
            (
                key.parse().expect("an address"),
                (
                    word(&account["balance"]),
                    short(&account["nonce"]),
                    bytes(&account["code"]),
                    slots,
                ),
            )
        })
        .collect()
}

fn database(accounts: &Alloc) -> InMemoryDB {
    let mut db = InMemoryDB::default();
    for (address, (balance, nonce, code, slots)) in accounts {
        // A designation is a typed record in REVM databases.
        let code = Bytecode::new_raw_checked(code.clone())
            .unwrap_or_else(|_| Bytecode::new_legacy(code.clone()));
        let mut info = AccountInfo::default().with_code(code);
        info.balance = *balance;
        info.nonce = *nonce;
        db.insert_account_info(*address, info);
        for (slot, value) in slots {
            db.insert_account_storage(*address, *slot, *value).unwrap();
        }
    }
    db
}

/// Read back every live account. Accounts that never existed stay absent.
fn snapshot(db: &InMemoryDB) -> Alloc {
    let mut accounts = Alloc::new();
    for (address, account) in &db.cache.accounts {
        let Some(info) = account.info() else { continue };
        let code = match &info.code {
            Some(code) => code.original_bytes(),
            None => db.cache.contracts[&info.code_hash].original_bytes(),
        };
        let slots = account.storage.iter();
        let slots = slots.filter(|(_, value)| !value.is_zero());
        accounts.insert(
            *address,
            (
                info.balance,
                info.nonce,
                code,
                slots.map(|(slot, value)| (*slot, *value)).collect(),
            ),
        );
    }
    accounts
}

fn block(env: &Value, spec: SpecId, schedule: &Value) -> BlockEnv {
    let mut block = BlockEnv {
        beneficiary: address(&env["currentCoinbase"]),
        gas_limit: short(&env["currentGasLimit"]),
        number: word(&env["currentNumber"]),
        timestamp: word(&env["currentTimestamp"]),
        ..Default::default()
    };
    let optional = |name: &str| env.get(name).filter(|value| !value.is_null());
    block.basefee = optional("currentBaseFee").map_or(0, short);
    block.difficulty = optional("currentDifficulty").map_or(U256::ZERO, word);
    block.prevrandao = (spec >= SpecId::MERGE)
        .then(|| B256::from(optional("currentRandom").map_or(U256::ZERO, word)));
    let fraction = schedule.get("baseFeeUpdateFraction").map_or_else(
        || {
            if spec >= SpecId::PRAGUE {
                5_007_716
            } else {
                3_338_477
            }
        },
        short,
    );
    block.blob_excess_gas_and_price = (spec >= SpecId::CANCUN).then(|| {
        BlobExcessGasAndPrice::new(optional("currentExcessBlobGas").map_or(0, short), fraction)
    });
    block
}

/// Build the transaction that a post entry selects.
fn transaction(tx: &Value, indexes: &Value) -> TxEnv {
    let pick = |name: &str| indexes[name].as_u64().unwrap() as usize;
    let optional = |name: &str| tx.get(name).filter(|value| !value.is_null());
    let fee = |value: &Value| u128::try_from(word(value)).unwrap_or(u128::MAX);
    let mut out = TxEnv {
        caller: address(&tx["sender"]),
        gas_limit: short(&tx["gasLimit"][pick("gas")]),
        value: word(&tx["value"][pick("value")]),
        data: bytes(&tx["data"][pick("data")]),
        nonce: u64::try_from(word(&tx["nonce"])).unwrap_or(u64::MAX),
        chain_id: optional("chainId").map_or(Some(1), |id| Some(short(id))),
        ..Default::default()
    };
    out.kind = match tx["to"].as_str() {
        Some("") | None => TxKind::Create,
        Some(_) => TxKind::Call(address(&tx["to"])),
    };
    if let Some(price) = optional("gasPrice") {
        out.gas_price = fee(price);
    }
    if let Some(lists) = optional("accessLists") {
        let items = list(&lists[pick("data")]).iter();
        out.access_list = AccessList(
            items
                .map(|item| AccessListItem {
                    address: address(&item["address"]),
                    storage_keys: list(&item["storageKeys"])
                        .iter()
                        .map(|key| B256::from(word(key)))
                        .collect(),
                })
                .collect(),
        );
        out.tx_type = 1;
    }
    if let Some(price) = optional("maxFeePerGas") {
        out.gas_price = fee(price);
        out.gas_priority_fee = Some(fee(&tx["maxPriorityFeePerGas"]));
        out.tx_type = 2;
    }
    if let Some(price) = optional("maxFeePerBlobGas") {
        out.max_fee_per_blob_gas = fee(price);
        let hashes = list(&tx["blobVersionedHashes"]).iter();
        out.blob_hashes = hashes.map(|hash| B256::from(word(hash))).collect();
        out.tx_type = 3;
    }
    if let Some(tuples) = optional("authorizationList") {
        let tuples = list(tuples).iter();
        out.authorization_list = tuples
            .map(|tuple| {
                Either::Left(SignedAuthorization::new_unchecked(
                    Authorization {
                        chain_id: word(&tuple["chainId"]),
                        address: address(&tuple["address"]),
                        nonce: short(&tuple["nonce"]),
                    },
                    word(tuple.get("yParity").unwrap_or(&tuple["v"])).to(),
                    word(&tuple["r"]),
                    word(&tuple["s"]),
                ))
            })
            .collect();
        out.tx_type = 4;
    }
    out
}

fn difference(want: &Alloc, got: &Alloc) -> Option<String> {
    let keys = want.keys().chain(got.keys());
    let keys: std::collections::BTreeSet<_> = keys.collect();
    let changed = keys
        .into_iter()
        .find(|key| want.get(*key) != got.get(*key))?;
    Some(format!(
        "{changed}\n  want {:?}\n  got  {:?}",
        want.get(changed),
        got.get(changed)
    ))
}

/// Fixtures that expect a creation to collide with existing storage.
const STORAGE_COLLISIONS: [&str; 4] = [
    "tests/paris/eip7610_create_collision/",
    "/create2collisionStorageParisFiller.json",
    "/dynamicAccountOverwriteEmpty_ParisFiller.yml",
    "/RevertInCreateInInitCreate2ParisFiller.json",
];

enum Outcome {
    Executed,
    Rejected,
    /// REVM and the adapter agree on a state that the fixture rejects.
    Collision,
}

/// Run one post entry. The error starts with a category for the summary.
fn case(
    id: &str,
    test: &Value,
    (spec, name): (SpecId, &str),
    post: &Value,
    spent: &[AtomicU64; 2],
) -> Result<Outcome, String> {
    let pre = alloc(&test["pre"]);
    let db = database(&pre);
    let schedule = &test["config"]["blobSchedule"][name];
    let block = block(&test["env"], spec, schedule);
    let tx = transaction(&test["transaction"], &post["indexes"]);
    let chain = test["config"].get("chainid").map_or(1, short);
    let blobs = schedule.get("max").map(short);
    let make = || {
        Context::mainnet()
            .with_block(block.clone())
            .modify_cfg_chained(|cfg| {
                cfg.spec = spec;
                cfg.chain_id = chain;
                cfg.max_blobs_per_tx = match blobs {
                    // EIP-7594 caps one transaction below the block maximum.
                    Some(max) if spec >= SpecId::OSAKA => Some(max.min(6)),
                    other => other,
                };
            })
            .with_db(db.clone())
    };
    let clock = |engine: usize, start: Instant| {
        let micros = start.elapsed().as_micros() as u64;
        spent[engine].fetch_add(micros, Ordering::Relaxed);
    };
    let start = Instant::now();
    let want = make().build_mainnet().transact(tx.clone());
    clock(0, start);
    let start = Instant::now();
    let got = GuillotineMiniEvm::try_new(make())
        .map_err(|error| format!("CREATE {error:?}"))?
        .transact_with_accounting(tx);
    clock(1, start);
    let rejected = post.get("expectException").is_some_and(|e| !e.is_null());
    let (want, got) = match (want, got) {
        // REVM leaves some envelope rules to its transaction builder.
        (_, Err(_)) if rejected => return Ok(Outcome::Rejected),
        (Ok(want), Ok(got)) if !rejected => (want, got),
        (want, got) => {
            let show = |r: Result<String, String>| r.unwrap_or_else(|e| format!("error {e}"));
            return Err(format!(
                "VALIDITY\n  fixture {}\n  revm    {}\n  adapter {}",
                post.get("expectException").unwrap_or(&Value::Null),
                show(
                    want.map(|out| format!("{:?}", out.result))
                        .map_err(|e| format!("{e:?}"))
                ),
                show(
                    got.map(|out| format!("{:?}", out.result))
                        .map_err(|e| format!("{e:?}"))
                ),
            ));
        }
    };
    if want.result != got.result {
        return Err(format!(
            "RESULT\n  want {:?}\n  got  {:?}",
            want.result, got.result
        ));
    }
    let commit = |state| {
        let mut db = db.clone();
        db.commit(state);
        // EIP-161 clears touched empty accounts when the block is sealed.
        let mut accounts = snapshot(&db);
        accounts.retain(|address, account| {
            spec < SpecId::SPURIOUS_DRAGON
                || pre.contains_key(address) && pre[address] == *account
                || !(account.0.is_zero() && account.1 == 0 && account.2.is_empty())
        });
        accounts
    };
    let (want, got) = (commit(want.state), commit(got.state));
    if let Some(changed) = difference(&want, &got) {
        return Err(format!("REVM STATE {changed}"));
    }
    if let Some(state) = post.get("state").filter(|state| state.is_object()) {
        if let Some(changed) = difference(&alloc(state), &got) {
            if STORAGE_COLLISIONS.iter().any(|name| id.contains(name)) {
                return Ok(Outcome::Collision);
            }
            return Err(format!("FIXTURE STATE {changed}"));
        }
    }
    Ok(Outcome::Executed)
}

fn collect(path: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(path).expect("a readable fixture directory") {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, files);
        } else if path.extension().is_some_and(|kind| kind == "json") {
            files.push(path);
        }
    }
}

#[test]
fn published_state_tests_match_revm_and_their_post_state() {
    let Ok(root) = std::env::var("STATE_FIXTURES") else {
        eprintln!("set STATE_FIXTURES to run the published state tests");
        return;
    };
    let filter = std::env::var("STATE_FILTER").unwrap_or_default();
    let shard = std::env::var("STATE_SHARD").unwrap_or_else(|_| "1/1".into());
    let (part, parts) = shard.split_once('/').expect("STATE_SHARD=part/parts");
    let (part, parts): (usize, usize) = (part.parse().unwrap(), parts.parse().unwrap());
    assert!((1..=parts).contains(&part), "invalid STATE_SHARD");
    let mut files = Vec::new();
    collect(Path::new(&root), &mut files);
    files.sort();
    let files: Vec<_> = files.into_iter().skip(part - 1).step_by(parts).collect();
    let next = AtomicUsize::new(0);
    let counts = [const { AtomicUsize::new(0) }; 4];
    let spent = [const { AtomicU64::new(0) }; 2];
    let forks = Mutex::new(BTreeMap::<String, usize>::new());
    let skipped = Mutex::new(BTreeMap::<String, usize>::new());
    let failures = Mutex::new(Vec::<String>::new());
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from) {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let text = std::fs::read_to_string(path).unwrap();
                    let tests: Value = serde_json::from_str(&text).expect("a JSON fixture");
                    for (id, test) in tests.as_object().unwrap() {
                        if !id.contains(&filter) {
                            continue;
                        }
                        let Some(posts) = test.get("post").and_then(Value::as_object) else {
                            continue;
                        };
                        for (name, posts) in posts {
                            let Some(spec) = fork(name) else {
                                *skipped.lock().unwrap().entry(name.clone()).or_default() +=
                                    list(posts).len();
                                continue;
                            };
                            *forks.lock().unwrap().entry(name.clone()).or_default() +=
                                list(posts).len();
                            for (index, post) in list(posts).iter().enumerate() {
                                match case(id, test, (spec, name), post, &spent) {
                                    Ok(Outcome::Executed) => &counts[0],
                                    Ok(Outcome::Rejected) => &counts[1],
                                    Ok(Outcome::Collision) => &counts[2],
                                    Err(error) => {
                                        let text = format!("{id} [{name} {index}] {error}");
                                        failures.lock().unwrap().push(text);
                                        &counts[3]
                                    }
                                }
                                .fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            });
        }
    });
    let [executed, rejected, collisions, failed] = counts.map(AtomicUsize::into_inner);
    let [revm, adapter] = spent.map(|micros| micros.into_inner() / 1_000);
    eprintln!(
        "state tests: {executed} executed, {rejected} rejected, \
         {collisions} storage collisions, {failed} failed, forks {:?}, \
         skipped {:?}, REVM {revm} ms, adapter {adapter} ms",
        forks.into_inner().unwrap(),
        skipped.into_inner().unwrap()
    );
    let failures = failures.into_inner().unwrap();
    if let Ok(path) = std::env::var("STATE_REPORT") {
        std::fs::write(path, failures.join("\n\n")).unwrap();
    }
    assert!(executed > 0, "no supported state tests in {root}");
    let shown: Vec<_> = failures.iter().take(20).map(String::as_str).collect();
    assert!(
        failures.is_empty(),
        "{failed} failed\n{}",
        shown.join("\n\n")
    );
}
