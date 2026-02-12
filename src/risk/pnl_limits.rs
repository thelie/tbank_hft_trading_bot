use rust_decimal::Decimal;

use crate::config::RiskConfig;
use crate::error::BotError;

/// Check daily P&L limits.
pub fn check_daily_loss(config: &RiskConfig, daily_pnl: Decimal) -> Result<(), BotError> {
    if daily_pnl < config.daily_loss_limit {
        return Err(BotError::RiskRejected(format!(
            "Daily loss {} exceeds limit {}",
            daily_pnl, config.daily_loss_limit
        )));
    }
    Ok(())
}

/// Check max drawdown limit.
pub fn check_drawdown(config: &RiskConfig, drawdown_pct: f64) -> Result<(), BotError> {
    if drawdown_pct > config.max_drawdown_pct {
        return Err(BotError::RiskRejected(format!(
            "Drawdown {:.2}% exceeds limit {:.2}%",
            drawdown_pct, config.max_drawdown_pct
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_config() -> RiskConfig {
        RiskConfig {
            max_position_lots: 100,
            max_single_order_lots: 10,
            daily_loss_limit: Decimal::new(-50000, 0),
            max_drawdown_pct: 2.0,
            price_band_pct: 0.5,
            max_open_orders: 4,
            starting_capital: Decimal::ZERO,
            max_orders_per_sec: 10.0,
            trading_start_hour: 7,
            trading_end_hour: 23,
        }
    }

    #[test]
    fn test_daily_loss_within_limit() {
        let config = make_config();
        assert!(check_daily_loss(&config, Decimal::new(-10000, 0)).is_ok());
    }

    #[test]
    fn test_daily_loss_at_limit() {
        let config = make_config();
        assert!(check_daily_loss(&config, Decimal::new(-50000, 0)).is_ok());
    }

    #[test]
    fn test_daily_loss_exceeds_limit() {
        let config = make_config();
        assert!(check_daily_loss(&config, Decimal::new(-50001, 0)).is_err());
    }

    #[test]
    fn test_daily_loss_positive_pnl() {
        let config = make_config();
        assert!(check_daily_loss(&config, Decimal::new(10000, 0)).is_ok());
    }

    #[test]
    fn test_drawdown_within_limit() {
        let config = make_config();
        assert!(check_drawdown(&config, 1.5).is_ok());
    }

    #[test]
    fn test_drawdown_at_limit() {
        let config = make_config();
        assert!(check_drawdown(&config, 2.0).is_ok());
    }

    #[test]
    fn test_drawdown_exceeds_limit() {
        let config = make_config();
        assert!(check_drawdown(&config, 2.01).is_err());
    }

    #[test]
    fn test_drawdown_zero() {
        let config = make_config();
        assert!(check_drawdown(&config, 0.0).is_ok());
    }
}
