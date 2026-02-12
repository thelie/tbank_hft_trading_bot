use rust_decimal::Decimal;
use tracing::info;

use crate::types::{Fill, Side};

/// Tracks net position for the traded instrument.
#[derive(Debug)]
pub struct PositionTracker {
    instrument_id: String,
    /// Signed quantity: positive = long, negative = short
    net_quantity: i64,
    /// Average entry price
    avg_entry_price: Decimal,
    /// Total cost basis for the current position
    cost_basis: Decimal,
    /// Realized P&L for the session
    realized_pnl: Decimal,
    /// Total number of fills processed
    fill_count: u64,
    /// Starting capital for equity-based drawdown (0 = disabled)
    starting_capital: Decimal,
    /// Peak equity (starting_capital + peak PnL) for drawdown calculation
    peak_value: Decimal,
    /// Commission percentage as decimal (e.g. 0.0005 = 0.05%)
    commission_pct: f64,
    /// Minimum commission per fill in RUB
    commission_min: Decimal,
    /// Total commission paid across all fills
    total_commission: Decimal,
}

impl PositionTracker {
    pub fn new(instrument_id: String) -> Self {
        Self::with_commission(instrument_id, Decimal::ZERO, 0.0, Decimal::ZERO)
    }

    pub fn with_capital(instrument_id: String, starting_capital: Decimal) -> Self {
        Self::with_commission(instrument_id, starting_capital, 0.0, Decimal::ZERO)
    }

    pub fn with_commission(
        instrument_id: String,
        starting_capital: Decimal,
        commission_pct: f64,
        commission_min: Decimal,
    ) -> Self {
        Self {
            instrument_id,
            net_quantity: 0,
            avg_entry_price: Decimal::ZERO,
            cost_basis: Decimal::ZERO,
            realized_pnl: Decimal::ZERO,
            fill_count: 0,
            starting_capital,
            peak_value: starting_capital,
            commission_pct,
            commission_min,
            total_commission: Decimal::ZERO,
        }
    }

    /// Apply a fill to update position state.
    pub fn apply_fill(&mut self, fill: &Fill) {
        self.fill_count += 1;

        // Compute and accumulate commission for this fill
        let notional = fill.price * Decimal::from(fill.quantity);
        let pct_fee = notional * Decimal::try_from(self.commission_pct).unwrap_or(Decimal::ZERO);
        let fee = pct_fee.max(self.commission_min);
        self.total_commission += fee;

        let fill_qty = match fill.side {
            Side::Buy => fill.quantity,
            Side::Sell => -fill.quantity,
        };

        let prev_qty = self.net_quantity;
        let new_qty = prev_qty + fill_qty;

        // Check if this fill reduces the position (realize P&L)
        if (prev_qty > 0 && fill_qty < 0) || (prev_qty < 0 && fill_qty > 0) {
            let closing_qty = fill_qty.abs().min(prev_qty.abs());
            let pnl_per_unit = if prev_qty > 0 {
                fill.price - self.avg_entry_price
            } else {
                self.avg_entry_price - fill.price
            };
            self.realized_pnl += pnl_per_unit * Decimal::from(closing_qty);
        }

        // Update position
        if new_qty == 0 {
            self.avg_entry_price = Decimal::ZERO;
            self.cost_basis = Decimal::ZERO;
        } else if (prev_qty >= 0 && fill_qty > 0) || (prev_qty <= 0 && fill_qty < 0) {
            // Adding to position
            let total_cost = self.cost_basis + fill.price * Decimal::from(fill_qty.abs());
            let total_qty = prev_qty.abs() + fill_qty.abs();
            self.avg_entry_price = total_cost / Decimal::from(total_qty);
            self.cost_basis = total_cost;
        } else if new_qty.signum() != prev_qty.signum() && new_qty != 0 {
            // Flipped sides
            self.avg_entry_price = fill.price;
            self.cost_basis = fill.price * Decimal::from(new_qty.abs());
        } else {
            // Partially closing, avg_entry_price stays same
            self.cost_basis = self.avg_entry_price * Decimal::from(new_qty.abs());
        }

        self.net_quantity = new_qty;
    }

    pub fn net_quantity(&self) -> i64 {
        self.net_quantity
    }

    pub fn avg_entry_price(&self) -> Decimal {
        self.avg_entry_price
    }

    pub fn realized_pnl(&self) -> Decimal {
        self.realized_pnl
    }

    /// Calculate unrealized P&L at a given market price.
    pub fn unrealized_pnl(&self, market_price: Decimal) -> Decimal {
        if self.net_quantity == 0 {
            return Decimal::ZERO;
        }
        let qty = Decimal::from(self.net_quantity);
        (market_price - self.avg_entry_price) * qty
    }

    /// Total gross P&L (realized + unrealized).
    pub fn total_pnl(&self, market_price: Decimal) -> Decimal {
        self.realized_pnl + self.unrealized_pnl(market_price)
    }

    /// Net P&L after commissions (total_pnl - total_commission).
    pub fn net_pnl(&self, market_price: Decimal) -> Decimal {
        self.total_pnl(market_price) - self.total_commission
    }

    pub fn total_commission(&self) -> Decimal {
        self.total_commission
    }

    pub fn is_flat(&self) -> bool {
        self.net_quantity == 0
    }

    /// Update peak equity for drawdown calculation.
    /// `current_pnl` is total P&L (realized + unrealized).
    pub fn update_peak(&mut self, current_pnl: Decimal) {
        let current_equity = self.starting_capital + current_pnl;
        if current_equity > self.peak_value {
            self.peak_value = current_equity;
        }
    }

    /// Calculate drawdown from peak equity.
    /// `current_pnl` is total P&L (realized + unrealized).
    /// Returns 0.0 if starting_capital is zero (drawdown check disabled).
    pub fn drawdown_pct(&self, current_pnl: Decimal) -> f64 {
        use rust_decimal::prelude::ToPrimitive;

        // When no starting capital is configured, disable %-based drawdown.
        // The daily_loss_limit still provides absolute protection.
        if self.starting_capital.is_zero() {
            return 0.0;
        }

        if self.peak_value.is_zero() {
            return 0.0;
        }

        let current_equity = self.starting_capital + current_pnl;
        let dd = (self.peak_value - current_equity) / self.peak_value * Decimal::ONE_HUNDRED;
        dd.to_f64().unwrap_or(0.0).max(0.0)
    }

    pub fn log_status(&self) {
        info!(
            instrument = %self.instrument_id,
            net_qty = self.net_quantity,
            avg_price = %self.avg_entry_price,
            realized_pnl = %self.realized_pnl,
            commission = %self.total_commission,
            net_pnl = %(self.realized_pnl - self.total_commission),
            fills = self.fill_count,
            "Position status"
        );
    }

    /// Log status with unrealized P&L based on current market price.
    pub fn log_status_with_market(&self, market_price: Decimal) {
        let unrealized = self.unrealized_pnl(market_price);
        let total = self.realized_pnl + unrealized;
        let net = total - self.total_commission;
        info!(
            instrument = %self.instrument_id,
            net_qty = self.net_quantity,
            avg_price = %self.avg_entry_price,
            market_price = %market_price,
            unrealized_pnl = %unrealized,
            realized_pnl = %self.realized_pnl,
            total_pnl = %total,
            commission = %self.total_commission,
            net_pnl = %net,
            fills = self.fill_count,
            "Position status"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn make_fill(side: Side, price: Decimal, quantity: i64) -> Fill {
        Fill {
            order_id: "test".to_string(),
            instrument_id: "test".to_string(),
            side,
            price,
            quantity,
            timestamp: Utc::now(),
        }
    }

    #[test]
    fn test_buy_then_sell() {
        let mut tracker = PositionTracker::new("test".to_string());

        tracker.apply_fill(&make_fill(Side::Buy, Decimal::from(100), 10));
        assert_eq!(tracker.net_quantity(), 10);
        assert_eq!(tracker.avg_entry_price(), Decimal::from(100));

        tracker.apply_fill(&make_fill(Side::Sell, Decimal::from(110), 10));
        assert_eq!(tracker.net_quantity(), 0);
        assert_eq!(tracker.realized_pnl(), Decimal::from(100));
    }

    #[test]
    fn test_short_then_cover() {
        let mut tracker = PositionTracker::new("test".to_string());

        tracker.apply_fill(&make_fill(Side::Sell, Decimal::from(200), 5));
        assert_eq!(tracker.net_quantity(), -5);

        tracker.apply_fill(&make_fill(Side::Buy, Decimal::from(190), 5));
        assert_eq!(tracker.net_quantity(), 0);
        assert_eq!(tracker.realized_pnl(), Decimal::from(50));
    }

    #[test]
    fn test_commission_pct_tracking() {
        // 0.05% commission, no minimum
        let mut tracker = PositionTracker::with_commission(
            "test".to_string(),
            Decimal::ZERO,
            0.0005,
            Decimal::ZERO,
        );

        // Buy 10 @ 100 → notional 1000, fee = 1000 * 0.0005 = 0.50
        tracker.apply_fill(&make_fill(Side::Buy, Decimal::from(100), 10));
        assert_eq!(tracker.total_commission(), Decimal::new(5, 1)); // 0.50

        // Sell 10 @ 110 → notional 1100, fee = 1100 * 0.0005 = 0.55
        tracker.apply_fill(&make_fill(Side::Sell, Decimal::from(110), 10));
        assert_eq!(tracker.total_commission(), Decimal::new(105, 2)); // 1.05

        // Gross P&L = 100, net = 100 - 1.05 = 98.95
        assert_eq!(tracker.realized_pnl(), Decimal::from(100));
        assert_eq!(tracker.net_pnl(Decimal::from(110)), Decimal::new(9895, 2));
    }

    #[test]
    fn test_commission_min_floor() {
        // 0.05% commission, min 0.04 RUB
        let mut tracker = PositionTracker::with_commission(
            "test".to_string(),
            Decimal::ZERO,
            0.0005,
            Decimal::new(4, 2), // 0.04
        );

        // Buy 1 @ 10 → notional 10, pct_fee = 0.005, min = 0.04 → fee = 0.04
        tracker.apply_fill(&make_fill(Side::Buy, Decimal::from(10), 1));
        assert_eq!(tracker.total_commission(), Decimal::new(4, 2)); // 0.04

        // Buy 1 @ 1000 → notional 1000, pct_fee = 0.50, min = 0.04 → fee = 0.50
        tracker.apply_fill(&make_fill(Side::Buy, Decimal::from(1000), 1));
        assert_eq!(tracker.total_commission(), Decimal::new(54, 2)); // 0.54
    }

    #[test]
    fn test_zero_commission() {
        let mut tracker = PositionTracker::new("test".to_string());

        tracker.apply_fill(&make_fill(Side::Buy, Decimal::from(100), 10));
        tracker.apply_fill(&make_fill(Side::Sell, Decimal::from(110), 10));

        assert_eq!(tracker.total_commission(), Decimal::ZERO);
        assert_eq!(tracker.net_pnl(Decimal::from(110)), Decimal::from(100));
    }
}
