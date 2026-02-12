use std::time::Instant;

use rust_decimal::Decimal;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::api::rate_limiter::RateLimiter;
use crate::config::QuotingConfig;
use crate::error::{BotError, Result};
use crate::execution::ExecutionManager;
use crate::risk::kill_switch::KillSwitch;
use crate::types::{Fill, OrderRequest, OrderType, QuoteUpdate, Side, TimeInForce};

/// Tracks the state of one side of the quote (bid or ask).
#[derive(Debug)]
struct ActiveQuote {
    exchange_order_id: String,
    #[allow(dead_code)]
    client_order_id: String,
    price: Decimal,
    remaining_lots: i64,
    placed_at: Instant,
}

/// Manages exactly one active bid and one active ask order at any time.
///
/// Responsibilities:
/// 1. Receives QuoteUpdate from strategy
/// 2. Compares desired prices to currently resting orders
/// 3. If price moved beyond requote_threshold: cancel old, place new
/// 4. Rounds all prices to instrument tick size
/// 5. Enforces minimum spread floor
/// 6. Tracks stale quotes (max age) for periodic cleanup
/// 7. Clears all on kill switch / shutdown
pub struct QuoteManager {
    instrument_id: String,
    tick_size: Decimal,
    config: QuotingConfig,
    active_bid: Option<ActiveQuote>,
    active_ask: Option<ActiveQuote>,
    kill_switch: KillSwitch,
}

impl QuoteManager {
    pub fn new(instrument_id: String, tick_size: Decimal, config: QuotingConfig, kill_switch: KillSwitch) -> Self {
        Self {
            instrument_id,
            tick_size,
            config,
            active_bid: None,
            active_ask: None,
            kill_switch,
        }
    }

    /// Round a price to the nearest tick.
    fn round_to_tick(&self, price: Decimal) -> Decimal {
        if self.tick_size.is_zero() {
            return price;
        }
        (price / self.tick_size).round() * self.tick_size
    }

    /// Check if the price has moved enough to warrant a requote.
    fn needs_requote(&self, current: Decimal, desired: Decimal) -> bool {
        let threshold = self.tick_size * Decimal::from(self.config.requote_threshold_ticks);
        (current - desired).abs() >= threshold
    }

    /// Enforce minimum spread floor: widen quotes if too narrow.
    /// Takes the greater of the tick-based minimum and the commission break-even spread.
    fn enforce_min_spread(&self, bid: Decimal, ask: Decimal) -> (Decimal, Decimal) {
        let tick_min_spread = self.tick_size * Decimal::from(self.config.min_spread_ticks);

        // Commission-aware break-even spread:
        // fee_per_fill = max(mid * commission_pct, commission_min_rub)
        // break_even_spread = 2 * fee_per_fill (one fee per side)
        let mid = (bid + ask) / Decimal::TWO;
        let pct_fee = mid * Decimal::try_from(self.config.commission_pct).unwrap_or(Decimal::ZERO);
        let fee_per_fill = pct_fee.max(self.config.commission_min_rub);
        let break_even_spread = fee_per_fill * Decimal::TWO;

        let effective_min = tick_min_spread.max(break_even_spread);

        if break_even_spread > tick_min_spread {
            debug!(
                tick_min = %tick_min_spread,
                break_even = %break_even_spread,
                effective_min = %effective_min,
                "Commission floor activated"
            );
        }

        if ask - bid < effective_min {
            let half = effective_min / Decimal::TWO;
            let new_bid = self.round_to_tick(mid - half);
            let new_ask = self.round_to_tick(mid + half);
            // Ensure they're at least effective_min apart after rounding
            if new_ask - new_bid < effective_min {
                return (new_bid, self.round_to_tick(new_bid + effective_min));
            }
            (new_bid, new_ask)
        } else {
            (bid, ask)
        }
    }

    /// Apply a quote update from the strategy. Cancels stale orders and places new ones.
    pub async fn apply_quote(
        &mut self,
        quote: &QuoteUpdate,
        execution: &mut ExecutionManager,
        rate_limiter: &RateLimiter,
    ) -> Result<Vec<Fill>> {
        // Check kill switch before placing any orders
        if self.kill_switch.is_triggered() {
            return Err(BotError::KillSwitch("Kill switch active, refusing to place quotes".to_string()));
        }

        let mut fills = Vec::new();

        // Round to tick
        let bid_price = self.round_to_tick(quote.bid_price);
        let ask_price = self.round_to_tick(quote.ask_price);

        // Enforce minimum spread
        let (bid_price, ask_price) = self.enforce_min_spread(bid_price, ask_price);

        // Handle bid side
        if quote.bid_lots > 0 {
            let should_replace = match &self.active_bid {
                Some(active) => self.needs_requote(active.price, bid_price),
                None => true,
            };

            if should_replace {
                // Cancel existing bid — only place new order if cancel succeeds
                let cancel_ok = if let Some(active) = self.active_bid.take() {
                    match self.cancel_quote(execution, rate_limiter, &active).await {
                        Ok(()) => true,
                        Err(e) => {
                            warn!(error = %e, "Failed to cancel bid, skipping requote (may be filled)");
                            false
                        }
                    }
                } else {
                    true // Nothing to cancel
                };

                if cancel_ok {
                    let f = self
                        .place_quote(
                            execution,
                            rate_limiter,
                            Side::Buy,
                            bid_price,
                            quote.bid_lots,
                        )
                        .await?;
                    fills.extend(f);
                }
            }
        } else {
            // Strategy says don't bid — cancel existing
            if let Some(active) = self.active_bid.take() {
                if let Err(e) = self.cancel_quote(execution, rate_limiter, &active).await {
                    warn!(error = %e, "Failed to cancel bid");
                }
            }
        }

        // Handle ask side
        if quote.ask_lots > 0 {
            let should_replace = match &self.active_ask {
                Some(active) => self.needs_requote(active.price, ask_price),
                None => true,
            };

            if should_replace {
                let cancel_ok = if let Some(active) = self.active_ask.take() {
                    match self.cancel_quote(execution, rate_limiter, &active).await {
                        Ok(()) => true,
                        Err(e) => {
                            warn!(error = %e, "Failed to cancel ask, skipping requote (may be filled)");
                            false
                        }
                    }
                } else {
                    true
                };

                if cancel_ok {
                    let f = self
                        .place_quote(
                            execution,
                            rate_limiter,
                            Side::Sell,
                            ask_price,
                            quote.ask_lots,
                        )
                        .await?;
                    fills.extend(f);
                }
            }
        } else {
            if let Some(active) = self.active_ask.take() {
                if let Err(e) = self.cancel_quote(execution, rate_limiter, &active).await {
                    warn!(error = %e, "Failed to cancel ask");
                }
            }
        }

        Ok(fills)
    }

    /// Place a new resting limit order.
    async fn place_quote(
        &mut self,
        execution: &mut ExecutionManager,
        rate_limiter: &RateLimiter,
        side: Side,
        price: Decimal,
        lots: i64,
    ) -> Result<Vec<Fill>> {
        rate_limiter.acquire("post_order").await?;

        let order_id = Uuid::new_v4().to_string();
        let request = OrderRequest {
            instrument_id: self.instrument_id.clone(),
            side,
            order_type: OrderType::Limit,
            time_in_force: TimeInForce::Gtc, // Day order (longest available)
            lots,
            price: Some(price),
            order_id: order_id.clone(),
        };

        let (exchange_id, fill) = execution.submit_order(&request).await?;

        let active = ActiveQuote {
            exchange_order_id: exchange_id,
            client_order_id: order_id,
            price,
            remaining_lots: lots,
            placed_at: Instant::now(),
        };

        match side {
            Side::Buy => self.active_bid = Some(active),
            Side::Sell => self.active_ask = Some(active),
        }

        debug!(
            side = ?side,
            price = %price,
            lots = lots,
            "Quote placed"
        );

        Ok(fill.into_iter().collect())
    }

    /// Cancel an active quote.
    async fn cancel_quote(
        &self,
        execution: &mut ExecutionManager,
        rate_limiter: &RateLimiter,
        active: &ActiveQuote,
    ) -> Result<()> {
        rate_limiter.acquire("cancel_order").await?;
        execution.cancel_order(&active.exchange_order_id).await
    }

    /// Cancel all active quotes (for shutdown / kill switch).
    pub async fn cancel_all(
        &mut self,
        execution: &mut ExecutionManager,
        rate_limiter: &RateLimiter,
    ) {
        if let Some(active) = self.active_bid.take() {
            if let Err(e) = self.cancel_quote(execution, rate_limiter, &active).await {
                warn!(error = %e, "Failed to cancel bid during shutdown");
            }
        }
        if let Some(active) = self.active_ask.take() {
            if let Err(e) = self.cancel_quote(execution, rate_limiter, &active).await {
                warn!(error = %e, "Failed to cancel ask during shutdown");
            }
        }
        info!("All quotes cancelled");
    }

    /// Refresh stale quotes that exceed max_quote_age_ms.
    /// Returns true if any quotes were cancelled due to staleness.
    /// The caller should trigger a requote via the strategy after this returns true.
    pub async fn refresh_stale_quotes(
        &mut self,
        execution: &mut ExecutionManager,
        rate_limiter: &RateLimiter,
    ) -> bool {
        let max_age = std::time::Duration::from_millis(self.config.max_quote_age_ms);
        let mut refreshed = false;

        if let Some(active) = &self.active_bid {
            if active.placed_at.elapsed() > max_age {
                info!(side = "bid", age_ms = active.placed_at.elapsed().as_millis(), "Cancelling stale quote");
                let active = self.active_bid.take().unwrap();
                if let Err(e) = self.cancel_quote(execution, rate_limiter, &active).await {
                    warn!(error = %e, "Failed to cancel stale bid");
                }
                refreshed = true;
            }
        }

        if let Some(active) = &self.active_ask {
            if active.placed_at.elapsed() > max_age {
                info!(side = "ask", age_ms = active.placed_at.elapsed().as_millis(), "Cancelling stale quote");
                let active = self.active_ask.take().unwrap();
                if let Err(e) = self.cancel_quote(execution, rate_limiter, &active).await {
                    warn!(error = %e, "Failed to cancel stale ask");
                }
                refreshed = true;
            }
        }

        refreshed
    }

    /// Handle a fill notification.
    /// Decrements remaining lots; clears active quote only when fully filled.
    pub fn on_fill(&mut self, exchange_order_id: &str, filled_qty: i64) {
        if let Some(active) = &mut self.active_bid {
            if active.exchange_order_id == exchange_order_id {
                active.remaining_lots -= filled_qty;
                if active.remaining_lots <= 0 {
                    self.active_bid = None;
                }
                return;
            }
        }
        if let Some(active) = &mut self.active_ask {
            if active.exchange_order_id == exchange_order_id {
                active.remaining_lots -= filled_qty;
                if active.remaining_lots <= 0 {
                    self.active_ask = None;
                }
            }
        }
    }

    pub fn has_active_bid(&self) -> bool {
        self.active_bid.is_some()
    }

    pub fn has_active_ask(&self) -> bool {
        self.active_ask.is_some()
    }

    pub fn active_bid_price(&self) -> Option<Decimal> {
        self.active_bid.as_ref().map(|a| a.price)
    }

    pub fn active_ask_price(&self) -> Option<Decimal> {
        self.active_ask.as_ref().map(|a| a.price)
    }
}
