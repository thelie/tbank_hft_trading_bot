use chrono::Utc;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::config::StrategyConfig;
use crate::market_data::volatility::VolatilityEstimator;
use crate::strategy::MarketMakingStrategy;
use crate::types::{Fill, OrderBookSnapshot, QuoteUpdate};

/// Avellaneda-Stoikov market making strategy.
///
/// Computes optimal bid/ask quotes based on:
/// - Reservation price: r = s - q * gamma * sigma^2 * (T - t)
///   Shifts the mid-price based on current inventory risk.
/// - Optimal spread: delta = gamma * sigma^2 * (T - t) + (2/gamma) * ln(1 + gamma/kappa)
///   Widens with volatility and risk aversion.
/// - Bid = r - delta/2, Ask = r + delta/2
pub struct AvellanedaStoikov {
    config: StrategyConfig,
    tick_size: f64,
    volatility: VolatilityEstimator,
    session_start_secs: f64,
    time_horizon_secs: f64,
    last_inventory: i64,
    last_sigma: Option<f64>,
}

impl AvellanedaStoikov {
    pub fn new(config: StrategyConfig, tick_size: Decimal) -> Self {
        let vol_window = config.volatility_window;
        let time_horizon = config.time_horizon_secs;
        Self {
            config,
            tick_size: tick_size.to_f64().unwrap_or(0.005),
            volatility: VolatilityEstimator::new(vol_window),
            session_start_secs: Utc::now().timestamp() as f64,
            time_horizon_secs: time_horizon,
            last_inventory: 0,
            last_sigma: None,
        }
    }

    /// Fraction of time remaining in the current period [0, 1].
    /// Cycles every `time_horizon_secs` so the bot works continuously.
    fn time_remaining_frac(&self) -> f64 {
        let now = Utc::now().timestamp() as f64;
        let elapsed = now - self.session_start_secs;
        let elapsed_in_period = elapsed % self.time_horizon_secs;
        let remaining = self.time_horizon_secs - elapsed_in_period;
        remaining / self.time_horizon_secs
    }
}

impl MarketMakingStrategy for AvellanedaStoikov {
    fn on_orderbook_update(&mut self, snapshot: &OrderBookSnapshot, inventory: i64) -> Option<QuoteUpdate> {
        let mid = snapshot.mid_price()?;
        let mid_f64 = mid.to_f64()?;

        self.volatility.update(mid_f64);
        let sigma = self.volatility.volatility()?;
        self.last_sigma = Some(sigma);
        self.last_inventory = inventory;

        let gamma = self.config.gamma;
        let kappa = self.config.kappa;
        let q = inventory as f64;
        let tau = self.time_remaining_frac().max(0.001); // avoid zero

        // Reservation price: shifts mid based on inventory
        // A-S theoretical skew (γσ²τ per lot) + explicit tick-based skew
        let inventory_skew = q * self.config.inventory_skew_ticks * self.tick_size;
        let reservation = mid_f64 - q * gamma * sigma * sigma * tau - inventory_skew;

        // Optimal spread
        let spread = gamma * sigma * sigma * tau + (2.0 / gamma) * (1.0 + gamma / kappa).ln();
        let half_spread = spread / 2.0;

        let bid_f64 = reservation - half_spread;
        let ask_f64 = reservation + half_spread;

        // Convert back to Decimal
        let bid_price = Decimal::from_f64_retain(bid_f64)?;
        let ask_price = Decimal::from_f64_retain(ask_f64)?;

        // Sanity check
        if bid_price <= Decimal::ZERO || ask_price <= Decimal::ZERO || bid_price >= ask_price {
            return None;
        }

        Some(QuoteUpdate {
            bid_price,
            ask_price,
            bid_lots: self.config.order_lots,
            ask_lots: self.config.order_lots,
            timestamp: Utc::now(),
        })
    }

    fn on_fill(&mut self, _fill: &Fill) {
        // Inventory is tracked by PositionTracker and passed via on_orderbook_update.
    }

    fn name(&self) -> &str {
        "Avellaneda-Stoikov"
    }

    fn status_line(&self) -> String {
        let vol = self
            .last_sigma
            .map(|v| format!("{:.6}", v))
            .unwrap_or_else(|| "N/A".to_string());
        let tau = self.time_remaining_frac();
        format!(
            "inv={} sigma={} tau={:.3} gamma={} kappa={}",
            self.last_inventory, vol, tau, self.config.gamma, self.config.kappa
        )
    }

    fn warmup_progress(&self) -> Option<(usize, usize)> {
        if self.last_sigma.is_some() {
            None
        } else {
            Some((self.volatility.observation_count(), self.config.volatility_window))
        }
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
            strategy_type: StrategyType::AvellanedaStoikov,
            gamma: 0.1,
            kappa: 1.5,
            time_horizon_secs: 3600.0,
            volatility_window: 5,
            base_spread_ticks: 3,
            skew_factor: 0.5,
            order_lots: 1,
            inventory_skew_ticks: 1.0,
        }
    }

    fn make_snapshot(bid: f64, ask: f64) -> OrderBookSnapshot {
        OrderBookSnapshot {
            instrument_id: "test".to_string(),
            bids: vec![OrderBookLevel {
                price: Decimal::from_f64_retain(bid).unwrap(),
                quantity: 100,
            }],
            asks: vec![OrderBookLevel {
                price: Decimal::from_f64_retain(ask).unwrap(),
                quantity: 100,
            }],
            timestamp: Utc::now(),
        }
    }

    #[test]
    fn test_warmup_required() {
        let mut strategy = AvellanedaStoikov::new(make_config(), Decimal::new(1, 1));
        // First update should return None (insufficient volatility data)
        let result = strategy.on_orderbook_update(&make_snapshot(99.0, 101.0), 0);
        assert!(result.is_none());
    }

    #[test]
    fn test_produces_quotes_after_warmup() {
        let mut strategy = AvellanedaStoikov::new(make_config(), Decimal::new(1, 1));
        let prices = [
            (99.0, 101.0),
            (99.5, 100.5),
            (98.0, 102.0),
            (99.0, 101.0),
            (100.0, 100.2),
            (99.8, 100.4),
        ];
        let mut result = None;
        for (bid, ask) in &prices {
            result = strategy.on_orderbook_update(&make_snapshot(*bid, *ask), 0);
        }
        let quote = result.expect("Should produce quotes after warmup");
        assert!(quote.bid_price < quote.ask_price, "bid should be less than ask");
        assert!(quote.bid_lots > 0);
        assert!(quote.ask_lots > 0);
    }

    #[test]
    fn test_inventory_skews_quotes() {
        let mut strategy = AvellanedaStoikov::new(make_config(), Decimal::new(1, 1));
        let prices = [
            (99.0, 101.0),
            (99.5, 100.5),
            (98.0, 102.0),
            (99.0, 101.0),
            (100.0, 100.2),
            (99.8, 100.4),
        ];
        for (bid, ask) in &prices {
            strategy.on_orderbook_update(&make_snapshot(*bid, *ask), 0);
        }

        // Get baseline quotes at zero inventory
        let baseline = strategy.on_orderbook_update(&make_snapshot(99.9, 100.1), 0).unwrap();

        // Pass inventory=10 (long) directly — no on_fill needed for inventory
        let long_quote = strategy.on_orderbook_update(&make_snapshot(99.9, 100.1), 10).unwrap();
        // With long inventory, reservation price shifts down → both quotes shift down
        assert!(
            long_quote.bid_price < baseline.bid_price,
            "Long inventory should lower bid"
        );
    }
}
