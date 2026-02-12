use chrono::Utc;
use rust_decimal::Decimal;

use crate::config::StrategyConfig;
use crate::strategy::MarketMakingStrategy;
use crate::types::{Fill, OrderBookSnapshot, QuoteUpdate};

/// Simple symmetric market making strategy.
///
/// - Quotes bid/ask at `mid +/- base_spread_ticks * tick_size`
/// - Inventory skew: shifts both quotes by `skew_factor * inventory * tick_size`
///   (positive inventory shifts quotes down to attract selling)
/// - Stops quoting on one side when inventory hits max.
pub struct SymmetricQuoting {
    config: StrategyConfig,
    max_inventory: i64,
    tick_size: Decimal,
    last_inventory: i64,
}

impl SymmetricQuoting {
    pub fn new(config: StrategyConfig, max_inventory: i64, tick_size: Decimal) -> Self {
        Self {
            config,
            max_inventory,
            tick_size,
            last_inventory: 0,
        }
    }
}

impl MarketMakingStrategy for SymmetricQuoting {
    fn on_orderbook_update(&mut self, snapshot: &OrderBookSnapshot, inventory: i64) -> Option<QuoteUpdate> {
        let mid = snapshot.mid_price()?;
        self.last_inventory = inventory;

        let half_spread = self.tick_size * Decimal::from(self.config.base_spread_ticks);

        // Inventory skew: shift quotes to reduce inventory
        let skew = Decimal::from_f64_retain(self.config.skew_factor)?
            * Decimal::from(inventory)
            * self.tick_size;

        let mut bid_price = mid - half_spread - skew;
        let mut ask_price = mid + half_spread - skew;

        let mut bid_lots = self.config.order_lots;
        let mut ask_lots = self.config.order_lots;

        // Stop quoting on the side that would increase inventory beyond max
        if inventory >= self.max_inventory {
            bid_lots = 0; // Don't buy more
        }
        if inventory <= -self.max_inventory {
            ask_lots = 0; // Don't sell more
        }

        // Sanity: both sides must be positive and uncrossed
        if bid_price <= Decimal::ZERO {
            bid_price = self.tick_size;
        }
        if ask_price <= bid_price {
            ask_price = bid_price + self.tick_size;
        }

        // If both sides are zero lots, don't quote
        if bid_lots == 0 && ask_lots == 0 {
            return None;
        }

        Some(QuoteUpdate {
            bid_price,
            ask_price,
            bid_lots,
            ask_lots,
            timestamp: Utc::now(),
        })
    }

    fn on_fill(&mut self, _fill: &Fill) {
        // Inventory is tracked by PositionTracker and passed via on_orderbook_update.
    }

    fn name(&self) -> &str {
        "Symmetric Quoting"
    }

    fn status_line(&self) -> String {
        format!(
            "inv={} max_inv={} spread_ticks={} skew_factor={}",
            self.last_inventory,
            self.max_inventory,
            self.config.base_spread_ticks,
            self.config.skew_factor,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StrategyType;
    use crate::types::OrderBookLevel;
    use chrono::Utc;

    fn make_config() -> StrategyConfig {
        StrategyConfig {
            strategy_type: StrategyType::SymmetricQuoting,
            gamma: 0.1,
            kappa: 1.5,
            time_horizon_secs: 3600.0,
            volatility_window: 100,
            base_spread_ticks: 3,
            skew_factor: 0.5,
            order_lots: 1,
            inventory_skew_ticks: 0.0,
        }
    }

    fn make_snapshot(bid: &str, ask: &str) -> OrderBookSnapshot {
        OrderBookSnapshot {
            instrument_id: "test".to_string(),
            bids: vec![OrderBookLevel {
                price: bid.parse().unwrap(),
                quantity: 100,
            }],
            asks: vec![OrderBookLevel {
                price: ask.parse().unwrap(),
                quantity: 100,
            }],
            timestamp: Utc::now(),
        }
    }

    #[test]
    fn test_symmetric_basic() {
        let tick = Decimal::new(1, 2); // 0.01
        let mut strategy = SymmetricQuoting::new(make_config(), 100, tick);

        let snapshot = make_snapshot("99.97", "100.03");
        let quote = strategy.on_orderbook_update(&snapshot, 0).unwrap();

        // mid = 100.00, half_spread = 0.03, skew = 0 (no inventory)
        assert_eq!(quote.bid_price, Decimal::new(9997, 2)); // 99.97
        assert_eq!(quote.ask_price, Decimal::new(10003, 2)); // 100.03
    }

    #[test]
    fn test_inventory_skew() {
        let tick = Decimal::new(1, 2);
        let mut strategy = SymmetricQuoting::new(make_config(), 100, tick);

        let snapshot = make_snapshot("99.97", "100.03");
        // Pass inventory=10 directly instead of calling on_fill
        let quote = strategy.on_orderbook_update(&snapshot, 10).unwrap();

        // skew = 0.5 * 10 * 0.01 = 0.05
        // Both quotes shift down by 0.05
        assert_eq!(quote.bid_price, Decimal::new(9992, 2)); // 99.97 - 0.05
        assert_eq!(quote.ask_price, Decimal::new(9998, 2)); // 100.03 - 0.05
    }

    #[test]
    fn test_max_inventory_stops_buying() {
        let tick = Decimal::new(1, 2);
        let mut strategy = SymmetricQuoting::new(make_config(), 5, tick);

        let snapshot = make_snapshot("99.97", "100.03");
        // Pass inventory=5 (at max)
        let quote = strategy.on_orderbook_update(&snapshot, 5).unwrap();

        assert_eq!(quote.bid_lots, 0, "Should stop bidding at max inventory");
        assert!(quote.ask_lots > 0, "Should still offer");
    }
}
