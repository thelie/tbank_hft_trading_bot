use crate::types::{Candle, Fill, OrderBookSnapshot, QuoteUpdate};

/// Events flowing through the market-making pipeline.
#[derive(Debug)]
pub enum Event {
    /// New order book snapshot from market data stream.
    OrderBookUpdate(OrderBookSnapshot),
    /// New candle from market data stream.
    CandleUpdate(Candle),
    /// Quote update computed by the strategy.
    QuoteUpdate(QuoteUpdate),
    /// A fill from the exchange (sandbox response or TradesStream).
    TradeExecution(Fill),
    /// Periodic tick for housekeeping (10 seconds).
    Tick,
    /// Kill switch triggered — cancel all and stop.
    KillSwitch(String),
    /// Graceful shutdown requested.
    Shutdown,
}
