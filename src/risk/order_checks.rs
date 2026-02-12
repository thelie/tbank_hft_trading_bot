use chrono::{Timelike, Utc};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use tracing::warn;

use crate::config::RiskConfig;
use crate::error::BotError;
use crate::position::PositionTracker;
use crate::risk::kill_switch::KillSwitch;
use crate::risk::RiskManager;
use crate::types::{Fill, OrderRequest, QuoteUpdate, Side};

/// Default risk manager with quote-level risk checks and kill switch.
pub struct DefaultRiskManager {
    config: RiskConfig,
    daily_pnl: Decimal,
    drawdown_pct: f64,
    open_order_count: usize,
    mid_price: Option<Decimal>,
    kill_switch: KillSwitch,
}

impl DefaultRiskManager {
    pub fn new(config: RiskConfig, kill_switch: KillSwitch) -> Self {
        Self {
            config,
            daily_pnl: Decimal::ZERO,
            drawdown_pct: 0.0,
            open_order_count: 0,
            mid_price: None,
            kill_switch,
        }
    }

    fn check_trading_hours(&self) -> Result<(), BotError> {
        let now = Utc::now();
        let moscow_hour = ((now.hour() + 3) % 24) as u32;

        let start = self.config.trading_start_hour;
        let end = self.config.trading_end_hour;

        let in_hours = if start <= end {
            // Normal range (e.g., 7-23)
            moscow_hour >= start && moscow_hour <= end
        } else {
            // Overnight wrap (e.g., 23-7)
            moscow_hour >= start || moscow_hour <= end
        };

        if !in_hours {
            return Err(BotError::RiskRejected(format!(
                "Outside trading hours: Moscow hour {} (allowed {}-{})",
                moscow_hour, start, end
            )));
        }
        Ok(())
    }

    fn check_price_band(&self, price: Decimal) -> Result<(), BotError> {
        let mid = match self.mid_price {
            Some(m) => m,
            None => return Ok(()),
        };

        let deviation = ((price - mid) / mid * Decimal::ONE_HUNDRED)
            .abs()
            .to_f64()
            .unwrap_or(0.0);

        if deviation > self.config.price_band_pct {
            return Err(BotError::RiskRejected(format!(
                "Price {} deviates {:.2}% from mid {} (limit: {:.2}%)",
                price, deviation, mid, self.config.price_band_pct
            )));
        }
        Ok(())
    }

    fn check_max_open_orders(&self) -> Result<(), BotError> {
        if self.open_order_count >= self.config.max_open_orders {
            return Err(BotError::RiskRejected(format!(
                "Max open orders {} reached",
                self.config.max_open_orders
            )));
        }
        Ok(())
    }

    fn check_kill_switch(&self) -> Result<(), BotError> {
        if self.kill_switch.is_triggered() {
            return Err(BotError::KillSwitch("Kill switch is active".to_string()));
        }
        Ok(())
    }

    /// Check daily loss and drawdown; trigger kill switch if breached.
    fn check_pnl_and_drawdown(&self) -> Result<(), BotError> {
        if let Err(e) = super::pnl_limits::check_daily_loss(&self.config, self.daily_pnl) {
            warn!("Daily loss limit breached, triggering kill switch");
            self.kill_switch.trigger();
            return Err(e);
        }
        if let Err(e) = super::pnl_limits::check_drawdown(&self.config, self.drawdown_pct) {
            warn!("Drawdown limit breached, triggering kill switch");
            self.kill_switch.trigger();
            return Err(e);
        }
        Ok(())
    }
}

impl RiskManager for DefaultRiskManager {
    fn check_order(
        &self,
        request: &OrderRequest,
        position: &PositionTracker,
    ) -> Result<(), BotError> {
        self.check_kill_switch()?;
        self.check_trading_hours()?;
        super::position_limits::check_position_limits(&self.config, request, position)?;
        self.check_pnl_and_drawdown()?;
        if let Some(price) = request.price {
            self.check_price_band(price)?;
        }
        self.check_max_open_orders()?;
        Ok(())
    }

    fn check_quote(
        &self,
        quote: &QuoteUpdate,
        position: &PositionTracker,
    ) -> Result<QuoteUpdate, BotError> {
        self.check_kill_switch()?;
        self.check_trading_hours()?;
        self.check_pnl_and_drawdown()?;

        let mut result = quote.clone();

        // Check bid side position limit — zero bid if it fails
        let bid_request = OrderRequest {
            instrument_id: String::new(),
            side: Side::Buy,
            order_type: crate::types::OrderType::Limit,
            time_in_force: crate::types::TimeInForce::Gtc,
            lots: quote.bid_lots,
            price: Some(quote.bid_price),
            order_id: String::new(),
        };
        if let Err(e) = super::position_limits::check_position_limits(&self.config, &bid_request, position) {
            warn!(error = %e, "Bid side exceeds position limits, zeroing bid");
            result.bid_lots = 0;
        }

        // Check ask side position limit — zero ask if it fails
        let ask_request = OrderRequest {
            instrument_id: String::new(),
            side: Side::Sell,
            order_type: crate::types::OrderType::Limit,
            time_in_force: crate::types::TimeInForce::Gtc,
            lots: quote.ask_lots,
            price: Some(quote.ask_price),
            order_id: String::new(),
        };
        if let Err(e) = super::position_limits::check_position_limits(&self.config, &ask_request, position) {
            warn!(error = %e, "Ask side exceeds position limits, zeroing ask");
            result.ask_lots = 0;
        }

        // If both sides are zeroed, reject entirely
        if result.bid_lots == 0 && result.ask_lots == 0 {
            return Err(BotError::RiskRejected(
                "Both sides exceed position limits".to_string(),
            ));
        }

        // Check price bands (only for sides that are still active)
        if result.bid_lots > 0 {
            self.check_price_band(quote.bid_price)?;
        }
        if result.ask_lots > 0 {
            self.check_price_band(quote.ask_price)?;
        }

        // Ensure bid < ask (crossed quotes) — only if both sides active
        if result.bid_lots > 0 && result.ask_lots > 0 && quote.bid_price >= quote.ask_price {
            return Err(BotError::RiskRejected(format!(
                "Crossed quotes: bid {} >= ask {}",
                quote.bid_price, quote.ask_price
            )));
        }

        Ok(result)
    }

    fn should_kill_switch(&self) -> bool {
        self.kill_switch.is_triggered()
    }

    fn on_fill(&mut self, _fill: &Fill) {}

    fn update_mid_price(&mut self, mid: Decimal) {
        self.mid_price = Some(mid);
    }

    fn update_pnl(&mut self, total_pnl: Decimal) {
        self.daily_pnl = total_pnl;
    }

    fn update_drawdown(&mut self, drawdown_pct: f64) {
        self.drawdown_pct = drawdown_pct;
    }

    fn update_open_orders(&mut self, count: usize) {
        self.open_order_count = count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::position::PositionTracker;
    use crate::types::{Fill, OrderType, TimeInForce};
    use chrono::Utc;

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
            trading_start_hour: 0,  // Allow all hours for testing
            trading_end_hour: 23,
        }
    }

    fn make_order(side: Side, lots: i64, price: Decimal) -> OrderRequest {
        OrderRequest {
            instrument_id: "test".to_string(),
            side,
            order_type: OrderType::Limit,
            time_in_force: TimeInForce::Gtc,
            lots,
            price: Some(price),
            order_id: "test-1".to_string(),
        }
    }

    fn make_quote(bid: Decimal, ask: Decimal, lots: i64) -> QuoteUpdate {
        QuoteUpdate {
            bid_price: bid,
            ask_price: ask,
            bid_lots: lots,
            ask_lots: lots,
            timestamp: Utc::now(),
        }
    }

    #[test]
    fn test_order_accepted() {
        let ks = KillSwitch::new();
        let mut rm = DefaultRiskManager::new(make_config(), ks);
        rm.update_mid_price(Decimal::from(100));
        let position = PositionTracker::new("test".to_string());
        let order = make_order(Side::Buy, 5, Decimal::from(100));
        assert!(rm.check_order(&order, &position).is_ok());
    }

    #[test]
    fn test_kill_switch_rejects_order() {
        let ks = KillSwitch::new();
        ks.trigger();
        let mut rm = DefaultRiskManager::new(make_config(), ks);
        rm.update_mid_price(Decimal::from(100));
        let position = PositionTracker::new("test".to_string());
        let order = make_order(Side::Buy, 5, Decimal::from(100));
        assert!(rm.check_order(&order, &position).is_err());
    }

    #[test]
    fn test_kill_switch_rejects_quote() {
        let ks = KillSwitch::new();
        ks.trigger();
        let mut rm = DefaultRiskManager::new(make_config(), ks);
        rm.update_mid_price(Decimal::from(100));
        let position = PositionTracker::new("test".to_string());
        let quote = make_quote(Decimal::new(999, 1), Decimal::new(1001, 1), 1);
        assert!(rm.check_quote(&quote, &position).is_err());
    }

    #[test]
    fn test_quote_allows_reducing_side_when_at_position_limit() {
        let ks = KillSwitch::new();
        let mut rm = DefaultRiskManager::new(make_config(), ks);
        rm.update_mid_price(Decimal::from(100));

        // Build up to max long position (100 lots)
        let mut position = PositionTracker::new("test".to_string());
        for _ in 0..10 {
            position.apply_fill(&Fill {
                order_id: "t".to_string(),
                instrument_id: "t".to_string(),
                side: Side::Buy,
                price: Decimal::from(100),
                quantity: 10,
                timestamp: Utc::now(),
            });
        }
        assert_eq!(position.net_quantity(), 100);

        // Quote with bid (would exceed limit) and ask (reduces position)
        let quote = make_quote(Decimal::new(999, 1), Decimal::new(1001, 1), 5);
        let result = rm.check_quote(&quote, &position);
        assert!(result.is_ok(), "Should allow ask-only quoting when at max long");
        let modified = result.unwrap();
        assert_eq!(modified.bid_lots, 0, "Bid should be zeroed at max long position");
        assert_eq!(modified.ask_lots, 5, "Ask should be preserved for inventory reduction");
    }

    #[test]
    fn test_should_kill_switch() {
        let ks = KillSwitch::new();
        let rm = DefaultRiskManager::new(make_config(), ks.clone());
        assert!(!rm.should_kill_switch());
        ks.trigger();
        assert!(rm.should_kill_switch());
    }

    #[test]
    fn test_price_band_rejects_far_price() {
        let ks = KillSwitch::new();
        let mut rm = DefaultRiskManager::new(make_config(), ks);
        rm.update_mid_price(Decimal::from(100));
        let position = PositionTracker::new("test".to_string());
        // price_band_pct = 0.5%, so 101 is 1% away — should be rejected
        let order = make_order(Side::Buy, 5, Decimal::from(101));
        assert!(rm.check_order(&order, &position).is_err());
    }

    #[test]
    fn test_price_band_accepts_close_price() {
        let ks = KillSwitch::new();
        let mut rm = DefaultRiskManager::new(make_config(), ks);
        rm.update_mid_price(Decimal::from(100));
        let position = PositionTracker::new("test".to_string());
        // 0.3% away, under the 0.5% limit
        let order = make_order(Side::Buy, 5, Decimal::new(1003, 1));
        assert!(rm.check_order(&order, &position).is_ok());
    }

    #[test]
    fn test_max_open_orders_rejects() {
        let ks = KillSwitch::new();
        let mut rm = DefaultRiskManager::new(make_config(), ks);
        rm.update_mid_price(Decimal::from(100));
        rm.update_open_orders(4); // At the limit
        let position = PositionTracker::new("test".to_string());
        let order = make_order(Side::Buy, 5, Decimal::from(100));
        assert!(rm.check_order(&order, &position).is_err());
    }

    #[test]
    fn test_quote_crossed_rejected() {
        let ks = KillSwitch::new();
        let mut rm = DefaultRiskManager::new(make_config(), ks);
        rm.update_mid_price(Decimal::from(100));
        let position = PositionTracker::new("test".to_string());
        // Crossed: bid > ask
        let quote = make_quote(Decimal::new(1001, 1), Decimal::new(999, 1), 1);
        assert!(rm.check_quote(&quote, &position).is_err());
    }

    #[test]
    fn test_quote_accepted() {
        let ks = KillSwitch::new();
        let mut rm = DefaultRiskManager::new(make_config(), ks);
        rm.update_mid_price(Decimal::from(100));
        let position = PositionTracker::new("test".to_string());
        let quote = make_quote(Decimal::new(999, 1), Decimal::new(1001, 1), 1);
        assert!(rm.check_quote(&quote, &position).is_ok());
    }

    #[test]
    fn test_daily_loss_triggers_kill_switch() {
        let ks = KillSwitch::new();
        let mut rm = DefaultRiskManager::new(make_config(), ks.clone());
        rm.update_mid_price(Decimal::from(100));
        rm.update_pnl(Decimal::new(-60000, 0)); // Exceeds -50000 limit

        let position = PositionTracker::new("test".to_string());
        let order = make_order(Side::Buy, 5, Decimal::from(100));
        assert!(rm.check_order(&order, &position).is_err());
        assert!(ks.is_triggered(), "Kill switch should be triggered by loss breach");
    }

    #[test]
    fn test_drawdown_triggers_kill_switch() {
        let ks = KillSwitch::new();
        let mut rm = DefaultRiskManager::new(make_config(), ks.clone());
        rm.update_mid_price(Decimal::from(100));
        rm.update_drawdown(3.0); // Exceeds 2.0% limit

        let position = PositionTracker::new("test".to_string());
        let order = make_order(Side::Buy, 5, Decimal::from(100));
        assert!(rm.check_order(&order, &position).is_err());
        assert!(ks.is_triggered(), "Kill switch should be triggered by drawdown breach");
    }
}
