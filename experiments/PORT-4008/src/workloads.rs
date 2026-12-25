//! Original contracts and deterministic case generators for tests and benchmarks.

use crate::{asm::assemble, Case};
use revm::{
    context::BlockEnv,
    database::InMemoryDB,
    primitives::{address, keccak256, Address, Bytes, U256},
    state::{AccountInfo, Bytecode},
};

pub const CONTRACT: Address = address!("1000000000000000000000000000000000000000");
pub const ORACLE: Address = address!("2000000000000000000000000000000000000000");

/// `transfer(to, amount)` on a balance mapping at slot 0, with an event.
const TOKEN: &str = "
  0 CALLDATALOAD 224 SHR 0xa9059cbb EQ @transfer JUMPI  0 0 REVERT
transfer:
  CALLDATASIZE 68 GT @bad JUMPI
  CALLER 0 MSTORE  0 32 MSTORE  64 0 KECCAK256      ; from_slot
  DUP1 SLOAD 36 CALLDATALOAD                        ; amount balance from_slot
  DUP1 DUP3 LT @poor JUMPI
  DUP1 DUP3 SUB DUP4 SSTORE                         ; balance -= amount
  4 CALLDATALOAD 0xffffffffffffffffffffffffffffffffffffffff AND
  DUP1 0 MSTORE  64 0 KECCAK256                     ; to_slot to amount ..
  DUP1 SLOAD DUP4 ADD DUP2 SSTORE POP               ; to amount ..
  DUP2 0 MSTORE
  CALLER 0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef
  32 0 LOG3
  1 0 MSTORE 32 0 RETURN
poor: 0x706f6f72 0 MSTORE 32 0 REVERT
bad: 0 0 REVERT";

/// Constant-product quote through 8 pools; slot i packs two 112-bit reserves.
const ROUTE: &str = "
  0 CALLDATALOAD 0                                  ; hop amount
hop:
  DUP1 SLOAD                                        ; packed hop amount
  DUP1 112 SHR 0xffffffffffffffffffffffffffff AND   ; out packed hop amount
  SWAP1 0xffffffffffffffffffffffffffff AND          ; in out hop amount
  1000 MUL                                          ; in*1000 out hop amount
  DUP4 997 MUL                                      ; fee in*1000 out hop amount
  SWAP1 DUP2 ADD                                    ; den fee out hop amount
  SWAP2 MUL DIV                                     ; quote hop amount
  SWAP2 POP 1 ADD                                   ; hop' quote
  DUP1 8 GT @hop JUMPI
  POP 0 MSTORE 32 0 RETURN";

/// Fixed-point compounding; the second argument is the number of rounds.
const COMPOUND: &str = "
  32 CALLDATALOAD 0 CALLDATALOAD                    ; x n
round:
  DUP2 ISZERO @done JUMPI
  DUP1 0x10000000000000033 MUL 64 SHR               ; x*rate>>64 x n
  DUP2 0xffffffff AND ADD                           ; mix x n
  DUP1 7 SHL XOR SWAP1 POP                          ; x' n
  SWAP1 1 SWAP1 SUB SWAP1 @round JUMP
done: 0 MSTORE 32 0 RETURN";

/// A data-dependent choice of one of eight code paths every round.
const MAZE: &str = "
  96 0 CALLDATALOAD                                 ; x n
step:
  DUP2 ISZERO @done JUMPI
  SWAP1 1 SWAP1 SUB SWAP1
  6364136223846793005 MUL 1442695040888963407 ADD 0xffffffffffffffff AND
  DUP1 61 SHR
  DUP1 1 EQ @p1 JUMPI DUP1 2 EQ @p2 JUMPI DUP1 3 EQ @p3 JUMPI
  DUP1 4 EQ @p4 JUMPI DUP1 5 EQ @p5 JUMPI DUP1 6 EQ @p6 JUMPI DUP1 7 EQ @p7 JUMPI
  ADD @step JUMP
p1: XOR @step JUMP
p2: SWAP1 SUB @step JUMP
p3: OR @step JUMP
p4: ADD 3 MUL @step JUMP
p5: POP NOT 0xffffffffffffffff AND @step JUMP
p6: ADD 1 SHR @step JUMP
p7: ADD 5 ADD @step JUMP
done: 0 MSTORE 32 0 RETURN";

/// Write and read back 200 fresh slots.
const SPRAWL: &str = "
  200
next:
  DUP1 0 CALLDATALOAD ADD DUP2 DUP2 SSTORE SLOAD POP
  1 SWAP1 SUB DUP1 @next JUMPI STOP";

/// Ask another contract for a price: outside the lockstep engine.
const CALLER_: &str = "
  0 CALLDATALOAD 0 MSTORE
  32 32 32 0 0x2000000000000000000000000000000000000000 GAS STATICCALL POP
  32 MLOAD 0 CALLDATALOAD MUL 0 MSTORE 32 0 RETURN";

/// Deterministic generator (splitmix64).
pub struct Rng(pub u64);
impl Rng {
    pub fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.draw() % n
    }
    pub fn word(&mut self) -> U256 {
        U256::from_limbs(std::array::from_fn(|_| self.draw()))
    }
}

pub struct Workload {
    pub name: &'static str,
    pub adverse: bool,
    pub db: InMemoryDB,
    pub cases: Vec<Case>,
}

pub fn block() -> BlockEnv {
    BlockEnv { basefee: 0, ..Default::default() }
}

pub fn db_with(code: Bytes) -> InMemoryDB {
    let mut db = InMemoryDB::default();
    db.insert_account_info(CONTRACT, AccountInfo::default().with_code(Bytecode::new_raw(code)));
    db
}

fn case(caller: u64, words: &[U256]) -> Case {
    let data: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes::<32>()).collect();
    Case { caller: account(caller), data: data.into(), gas_limit: 5_000_000, ..Default::default() }
}

fn account(n: u64) -> Address {
    Address::from_word(keccak256(n.to_be_bytes()))
}

fn transfer(from: u64, to: Address, amount: U256) -> Case {
    let mut data = vec![0xa9, 0x05, 0x9c, 0xbb];
    data.extend([0; 12]);
    data.extend(to.as_slice());
    data.extend(amount.to_be_bytes::<32>());
    Case { data: data.into(), ..case(from, &[]) }
}

fn balance_slot(who: Address) -> U256 {
    let mut key = [0u8; 64];
    key[12..32].copy_from_slice(who.as_slice());
    keccak256(key).into()
}

/// All workloads with `n` cases each (one case for `single`).
pub fn all(n: usize) -> Vec<Workload> {
    let n64 = n as u64;
    let mut r = Rng(4008);
    let mut out = vec![];
    let mut add = |name, adverse, db, cases| out.push(Workload { name, adverse, db, cases });

    let mut token = db_with(assemble(TOKEN));
    for who in 0..n64 {
        token.insert_account_storage(CONTRACT, balance_slot(account(who)), U256::from(1_000_000)).unwrap();
    }
    let to = |r: &mut Rng| account(r.below(2 * n64)); // half of the recipients are new
    // Every sender is distinct, so no storage key repeats within the sweep by design.
    let cases = (0..n64).map(|i| transfer(i, to(&mut r), U256::from(1 + r.below(999_999)))).collect();
    add("token-transfer", false, token.clone(), cases);

    let mut route = db_with(assemble(ROUTE));
    for i in 0..8 {
        let reserve = |r: &mut Rng| U256::from(10u128.pow(22) + r.draw() as u128 * 997);
        let packed = reserve(&mut r) | reserve(&mut r) << 112;
        route.insert_account_storage(CONTRACT, U256::from(i), packed).unwrap();
    }
    let quote = |i: u64| case(1, &[U256::from(10u128.pow(16) * (i as u128 + 1))]);
    add("route-quote", false, route.clone(), (0..n64).map(quote).collect());

    let compound = db_with(assemble(COMPOUND));
    let cases = (0..n).map(|_| case(1, &[r.word(), U256::from(256)])).collect();
    add("compound-256", false, compound.clone(), cases);

    let cases = (0..n).map(|_| case(1, &[r.word(), U256::from(r.below(512))])).collect();
    add("uneven-loops", true, compound.clone(), cases);

    let cases = (0..n).map(|_| case(1, &[r.word()])).collect();
    add("maze", true, db_with(assemble(MAZE)), cases);

    let sprawl = |r: &mut Rng| Case { gas_limit: 10_000_000, ..case(1, &[r.word() >> 8usize]) };
    let cases = (0..n.min(256)).map(|_| sprawl(&mut r)).collect();
    add("storage-sprawl", true, db_with(assemble(SPRAWL)), cases);

    let mut failing: Vec<Case> = vec![];
    for i in 0..n64 {
        let mut c = transfer(i, to(&mut r), U256::from(1 + r.below(999_999)));
        match r.below(5) {
            0 => c = transfer(i, to(&mut r), U256::MAX),
            1 => c.gas_limit = 21_000 + r.below(60_000),
            2 => c.data = c.data.slice(..4 + r.below(64) as usize),
            3 => c.data = Bytes::copy_from_slice(&r.word().to_be_bytes::<32>()),
            _ => {}
        }
        failing.push(c);
    }
    add("failures", true, token, failing);

    let mut nested = db_with(assemble(CALLER_));
    let oracle = Bytecode::new_raw(assemble("0 CALLDATALOAD 3 MUL 0 MSTORE 32 0 RETURN"));
    nested.insert_account_info(ORACLE, AccountInfo::default().with_code(oracle));
    add("external-call", true, nested, (0..n64).map(quote).collect());

    add("single", true, route, vec![quote(7)]);
    out
}
