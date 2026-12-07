use guillotine_rs::full_evm::{EvmFactory, Inspector, ResultAndState};
use revm::{
    context::TxEnv,
    database::InMemoryDB,
    primitives::{address, TxKind},
};
struct ReceiptPrinter;
impl Inspector for ReceiptPrinter {
    fn before_transaction(&mut self, tx: &TxEnv) {
        println!("caller={}", tx.caller);
    }
    fn after_transaction(&mut self, result: &ResultAndState) {
        println!(
            "success={} changed_accounts={}",
            result.result.success(),
            result.state.len()
        );
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut evm = EvmFactory::default().create(InMemoryDB::default());
    let tx = TxEnv::builder()
        .kind(TxKind::Call(address!(
            "1000000000000000000000000000000000000001"
        )))
        .gas_limit(100_000)
        .gas_price(0)
        .build()
        .expect("valid legacy transaction");
    let result = evm.transact_inspected(tx, &mut ReceiptPrinter)?;
    assert!(result.result.success());
    Ok(())
}
