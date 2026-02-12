use crate::config::RiskConfig;
use crate::error::BotError;
use crate::position::PositionTracker;
use crate::types::OrderRequest;

/// Check position size limits.
pub fn check_position_limits(
    config: &RiskConfig,
    request: &OrderRequest,
    position: &PositionTracker,
) -> Result<(), BotError> {
    if request.lots > config.max_single_order_lots {
        return Err(BotError::RiskRejected(format!(
            "Order size {} exceeds max single order limit {}",
            request.lots, config.max_single_order_lots
        )));
    }

    let new_position = position.net_quantity()
        + match request.side {
            crate::types::Side::Buy => request.lots,
            crate::types::Side::Sell => -request.lots,
        };

    if new_position.abs() > config.max_position_lots {
        return Err(BotError::RiskRejected(format!(
            "Resulting position {} would exceed max position limit {}",
            new_position, config.max_position_lots
        )));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{OrderType, Side, TimeInForce};
    use rust_decimal::Decimal;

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

    fn make_request(side: Side, lots: i64) -> OrderRequest {
        OrderRequest {
            instrument_id: "test".to_string(),
            side,
            order_type: OrderType::Limit,
            time_in_force: TimeInForce::Gtc,
            lots,
            price: Some(Decimal::from(100)),
            order_id: "test-1".to_string(),
        }
    }

    #[test]
    fn test_order_within_limits() {
        let config = make_config();
        let position = PositionTracker::new("test".to_string());
        let request = make_request(Side::Buy, 5);
        assert!(check_position_limits(&config, &request, &position).is_ok());
    }

    #[test]
    fn test_order_exceeds_single_order_limit() {
        let config = make_config();
        let position = PositionTracker::new("test".to_string());
        let request = make_request(Side::Buy, 11);
        assert!(check_position_limits(&config, &request, &position).is_err());
    }

    #[test]
    fn test_order_at_single_order_limit() {
        let config = make_config();
        let position = PositionTracker::new("test".to_string());
        let request = make_request(Side::Buy, 10);
        assert!(check_position_limits(&config, &request, &position).is_ok());
    }

    #[test]
    fn test_order_exceeds_position_limit() {
        let config = make_config();
        let mut position = PositionTracker::new("test".to_string());
        // Build up position to 95
        for _ in 0..19 {
            position.apply_fill(&crate::types::Fill {
                order_id: "t".to_string(),
                instrument_id: "t".to_string(),
                side: Side::Buy,
                price: Decimal::from(100),
                quantity: 5,
                timestamp: chrono::Utc::now(),
            });
        }
        assert_eq!(position.net_quantity(), 95);
        // Buying 6 more would make 101 > 100 limit
        let request = make_request(Side::Buy, 6);
        assert!(check_position_limits(&config, &request, &position).is_err());
    }

    #[test]
    fn test_sell_reduces_long_position_ok() {
        let config = make_config();
        let mut position = PositionTracker::new("test".to_string());
        position.apply_fill(&crate::types::Fill {
            order_id: "t".to_string(),
            instrument_id: "t".to_string(),
            side: Side::Buy,
            price: Decimal::from(100),
            quantity: 10,
            timestamp: chrono::Utc::now(),
        });
        // Selling from a long position is always fine
        let request = make_request(Side::Sell, 5);
        assert!(check_position_limits(&config, &request, &position).is_ok());
    }

    #[test]
    fn test_short_position_limit() {
        let config = make_config();
        let mut position = PositionTracker::new("test".to_string());
        // Build short position to -95
        for _ in 0..19 {
            position.apply_fill(&crate::types::Fill {
                order_id: "t".to_string(),
                instrument_id: "t".to_string(),
                side: Side::Sell,
                price: Decimal::from(100),
                quantity: 5,
                timestamp: chrono::Utc::now(),
            });
        }
        assert_eq!(position.net_quantity(), -95);
        // Selling 6 more would make abs(-101) > 100
        let request = make_request(Side::Sell, 6);
        assert!(check_position_limits(&config, &request, &position).is_err());
    }
}
