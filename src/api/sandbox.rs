use tracing::{info, warn};

use crate::api::client::TBankClients;
use crate::api::conversion::money_value_to_decimal;
use crate::error::Result;
use crate::proto;

/// Manage sandbox accounts for testing.
pub struct SandboxManager;

impl SandboxManager {
    /// Open a new sandbox account, or return existing one.
    pub async fn ensure_account(clients: &mut TBankClients) -> Result<String> {
        let accounts = clients
            .sandbox
            .get_sandbox_accounts(proto::GetAccountsRequest { status: None })
            .await?
            .into_inner();

        if let Some(account) = accounts.accounts.first() {
            info!(account_id = %account.id, "Using existing sandbox account");
            return Ok(account.id.clone());
        }

        let response = clients
            .sandbox
            .open_sandbox_account(proto::OpenSandboxAccountRequest {
                name: Some("HFT MM Bot Test".to_string()),
            })
            .await?
            .into_inner();

        info!(account_id = %response.account_id, "Opened new sandbox account");

        // Add initial balance (1,000,000 RUB)
        clients
            .sandbox
            .sandbox_pay_in(proto::SandboxPayInRequest {
                account_id: response.account_id.clone(),
                amount: Some(proto::MoneyValue {
                    currency: "RUB".to_string(),
                    units: 1_000_000,
                    nano: 0,
                }),
            })
            .await?;

        info!("Added 1,000,000 RUB to sandbox account");

        Ok(response.account_id)
    }

    /// Log current sandbox portfolio state.
    pub async fn log_portfolio(clients: &mut TBankClients, account_id: &str) -> Result<()> {
        let portfolio = clients
            .sandbox
            .get_sandbox_portfolio(proto::PortfolioRequest {
                account_id: account_id.to_string(),
                currency: Some(0),
            })
            .await?
            .into_inner();

        if let Some(total) = &portfolio.total_amount_portfolio {
            info!(
                total = %money_value_to_decimal(total),
                currency = %total.currency,
                "Sandbox portfolio total"
            );
        }

        for position in &portfolio.positions {
            let qty = position
                .quantity
                .as_ref()
                .map(|q| crate::api::conversion::quotation_to_decimal(q))
                .unwrap_or_default();
            let avg_price = position
                .average_position_price
                .as_ref()
                .map(|m| money_value_to_decimal(m))
                .unwrap_or_default();

            if !qty.is_zero() {
                info!(
                    figi = %position.figi,
                    instrument_id = %position.instrument_uid,
                    quantity = %qty,
                    avg_price = %avg_price,
                    "Sandbox position"
                );
            }
        }

        Ok(())
    }

    /// Close sandbox account.
    pub async fn close_account(clients: &mut TBankClients, account_id: &str) -> Result<()> {
        clients
            .sandbox
            .close_sandbox_account(proto::CloseSandboxAccountRequest {
                account_id: account_id.to_string(),
            })
            .await?;

        warn!(account_id = %account_id, "Closed sandbox account");
        Ok(())
    }
}
