pub mod avellaneda_stoikov;
pub mod symmetric;

use crate::types::{Fill, OrderBookSnapshot, QuoteUpdate};

/// Trait for market-making strategies.
///
/// Unlike directional strategies that emit buy/sell signals, market-making strategies
/// return a `QuoteUpdate` (desired bid + ask prices and sizes) on every orderbook update.
///
/// Inventory is passed in from the canonical `PositionTracker` to avoid dual tracking.
pub trait MarketMakingStrategy: Send {
    /// Called on each orderbook update. `inventory` is the current net position from PositionTracker.
    fn on_orderbook_update(&mut self, snapshot: &OrderBookSnapshot, inventory: i64) -> Option<QuoteUpdate>;

    /// Called when a fill occurs to update strategy-specific state (not inventory).
    fn on_fill(&mut self, fill: &Fill);

    /// Strategy name for logging.
    fn name(&self) -> &str;

    /// Status line for periodic logging.
    fn status_line(&self) -> String;

    /// Returns (current, required) warmup progress, or None if not applicable.
    fn warmup_progress(&self) -> Option<(usize, usize)> {
        None
    }
}
