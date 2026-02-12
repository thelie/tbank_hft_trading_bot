pub mod kill_switch;
pub mod order_checks;
pub mod pnl_limits;
pub mod position_limits;

use rust_decimal::Decimal;

use crate::error::BotError;
use crate::position::PositionTracker;
use crate::types::{Fill, OrderRequest, QuoteUpdate};

/// Trait for risk management checks (extended for market making).
pub trait RiskManager {
    /// Check if an order is allowed.
    fn check_order(
        &self,
        request: &OrderRequest,
        position: &PositionTracker,
    ) -> Result<(), BotError>;

    /// Check if a quote update is allowed (both bid and ask).
    /// Returns a (possibly modified) QuoteUpdate — if one side exceeds position limits,
    /// that side's lots are zeroed so the other side can still quote.
    fn check_quote(
        &self,
        quote: &QuoteUpdate,
        position: &PositionTracker,
    ) -> Result<QuoteUpdate, BotError>;

    /// Whether the kill switch has been triggered.
    fn should_kill_switch(&self) -> bool;

    /// Called after a fill to update risk state.
    fn on_fill(&mut self, fill: &Fill);

    /// Update current market mid price.
    fn update_mid_price(&mut self, mid: Decimal);

    /// Update realized + unrealized P&L.
    fn update_pnl(&mut self, total_pnl: Decimal);

    /// Update drawdown percentage.
    fn update_drawdown(&mut self, drawdown_pct: f64);

    /// Update open order count.
    fn update_open_orders(&mut self, count: usize);
}
