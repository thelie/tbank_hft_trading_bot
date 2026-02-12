//! Temporary script to reset sandbox — run with: cargo run --example reset_sandbox
use tbank_hft_trading_bot::api::client::TBankClients;
use tbank_hft_trading_bot::api::sandbox::SandboxManager;
use tbank_hft_trading_bot::config::AppConfig;
use std::path::Path;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = AppConfig::load(Path::new("config/default.toml"))?;
    let mut clients = TBankClients::connect(&config).await?;

    // List accounts
    let accounts = clients.sandbox
        .get_sandbox_accounts(tbank_hft_trading_bot::proto::GetAccountsRequest { status: None })
        .await?.into_inner();

    if accounts.accounts.is_empty() {
        println!("No sandbox accounts found.");
        return Ok(());
    }

    // Close all sandbox accounts
    for account in &accounts.accounts {
        println!("Closing sandbox account: {}", account.id);
        SandboxManager::close_account(&mut clients, &account.id).await?;
    }

    println!("All sandbox accounts closed. A fresh one will be created on next bot run.");
    Ok(())
}
