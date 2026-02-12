use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Side {
    Buy,
    Sell,
}

impl Side {
    pub fn opposite(self) -> Self {
        match self {
            Side::Buy => Side::Sell,
            Side::Sell => Side::Buy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderType {
    Market,
    Limit,
    BestPrice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimeInForce {
    /// Good-till-cancel (mapped to Day on T-Bank)
    Gtc,
    /// Immediate-or-cancel (Fill-and-Kill)
    Ioc,
    /// Fill-or-kill
    Fok,
}

#[derive(Debug, Clone)]
pub struct OrderRequest {
    pub instrument_id: String,
    pub side: Side,
    pub order_type: OrderType,
    pub time_in_force: TimeInForce,
    pub lots: i64,
    pub price: Option<Decimal>,
    pub order_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderStatus {
    New,
    PartiallyFilled,
    Filled,
    Cancelled,
    Rejected,
}

#[derive(Debug, Clone)]
pub struct Fill {
    pub order_id: String,
    pub instrument_id: String,
    pub side: Side,
    pub price: Decimal,
    pub quantity: i64,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct OrderBookLevel {
    pub price: Decimal,
    pub quantity: i64,
}

#[derive(Debug, Clone)]
pub struct OrderBookSnapshot {
    pub instrument_id: String,
    pub bids: Vec<OrderBookLevel>,
    pub asks: Vec<OrderBookLevel>,
    pub timestamp: DateTime<Utc>,
}

impl OrderBookSnapshot {
    pub fn best_bid(&self) -> Option<Decimal> {
        self.bids.first().map(|l| l.price)
    }

    pub fn best_ask(&self) -> Option<Decimal> {
        self.asks.first().map(|l| l.price)
    }

    pub fn mid_price(&self) -> Option<Decimal> {
        match (self.best_bid(), self.best_ask()) {
            (Some(bid), Some(ask)) => Some((bid + ask) / Decimal::TWO),
            _ => None,
        }
    }

    pub fn spread(&self) -> Option<Decimal> {
        match (self.best_bid(), self.best_ask()) {
            (Some(bid), Some(ask)) => Some(ask - bid),
            _ => None,
        }
    }

    /// Total bid volume across all levels.
    pub fn total_bid_volume(&self) -> i64 {
        self.bids.iter().map(|l| l.quantity).sum()
    }

    /// Total ask volume across all levels.
    pub fn total_ask_volume(&self) -> i64 {
        self.asks.iter().map(|l| l.quantity).sum()
    }
}

#[derive(Debug, Clone)]
pub struct Candle {
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: i64,
    pub timestamp: DateTime<Utc>,
    pub is_complete: bool,
}

/// Desired bid and ask quote prices/sizes from a market-making strategy.
#[derive(Debug, Clone)]
pub struct QuoteUpdate {
    pub bid_price: Decimal,
    pub ask_price: Decimal,
    pub bid_lots: i64,
    pub ask_lots: i64,
    pub timestamp: DateTime<Utc>,
}
