use tokio::sync::mpsc;
use tracing::{error, info, warn};

use crate::api::rate_limiter::RateLimiter;
use crate::config::AppConfig;
use crate::engine::event::Event;
use crate::error::Result;
use crate::execution::quote_manager::QuoteManager;
use crate::execution::ExecutionManager;
use crate::position::PositionTracker;
use crate::risk::RiskManager;
use crate::strategy::MarketMakingStrategy;

/// Core market-making event loop.
///
/// Receives market data events, runs the strategy to compute quotes,
/// validates through risk management, and manages bid/ask order lifecycle
/// through the QuoteManager.
pub struct Pipeline {
    #[allow(dead_code)]
    config: AppConfig,
    strategy: Box<dyn MarketMakingStrategy>,
    risk_manager: Box<dyn RiskManager + Send>,
    execution: ExecutionManager,
    position: PositionTracker,
    rate_limiter: RateLimiter,
    quote_manager: QuoteManager,
    event_rx: mpsc::Receiver<Event>,

    // Counters
    orderbook_count: u64,
    candle_count: u64,
    quote_count: u64,
    fill_count: u64,
    last_mid_price: Option<rust_decimal::Decimal>,
    last_snapshot: Option<crate::types::OrderBookSnapshot>,
}

impl Pipeline {
    pub fn new(
        config: AppConfig,
        strategy: Box<dyn MarketMakingStrategy>,
        risk_manager: Box<dyn RiskManager + Send>,
        execution: ExecutionManager,
        position: PositionTracker,
        rate_limiter: RateLimiter,
        quote_manager: QuoteManager,
    ) -> (Self, mpsc::Sender<Event>) {
        let (event_tx, event_rx) = mpsc::channel(512);

        let pipeline = Self {
            config,
            strategy,
            risk_manager,
            execution,
            position,
            rate_limiter,
            quote_manager,
            event_rx,
            orderbook_count: 0,
            candle_count: 0,
            quote_count: 0,
            fill_count: 0,
            last_mid_price: None,
            last_snapshot: None,
        };

        (pipeline, event_tx)
    }

    /// Run the main event loop. Returns when Shutdown event is received.
    pub async fn run(&mut self) -> Result<()> {
        info!("Market making pipeline started");

        while let Some(event) = self.event_rx.recv().await {
            match event {
                Event::OrderBookUpdate(snapshot) => {
                    self.handle_orderbook_update(snapshot).await;
                }
                Event::CandleUpdate(_candle) => {
                    self.candle_count += 1;
                    // Candles are used by volatility estimator which is called
                    // internally by the strategy via mid-price updates
                }
                Event::QuoteUpdate(quote) => {
                    self.handle_quote_update(quote).await;
                }
                Event::TradeExecution(fill) => {
                    self.handle_fill(fill).await;
                }
                Event::Tick => {
                    self.handle_tick().await;
                }
                Event::KillSwitch(reason) => {
                    warn!(reason = %reason, "Kill switch activated!");
                    self.quote_manager
                        .cancel_all(&mut self.execution, &self.rate_limiter)
                        .await;
                    if let Err(e) = self.execution.cancel_all_orders().await {
                        error!(error = %e, "Failed to cancel all orders on kill switch");
                    }
                    break;
                }
                Event::Shutdown => {
                    info!("Shutdown event received");
                    break;
                }
            }
        }

        Ok(())
    }

    async fn handle_orderbook_update(
        &mut self,
        snapshot: crate::types::OrderBookSnapshot,
    ) {
        self.orderbook_count += 1;

        // Update mid price for risk manager
        if let Some(mid) = snapshot.mid_price() {
            self.last_mid_price = Some(mid);
            self.risk_manager.update_mid_price(mid);
        }

        // Check kill switch
        if self.risk_manager.should_kill_switch() {
            self.last_snapshot = Some(snapshot);
            warn!("Risk manager triggered kill switch, cancelling all quotes");
            self.quote_manager
                .cancel_all(&mut self.execution, &self.rate_limiter)
                .await;
            if let Err(e) = self.execution.cancel_all_orders().await {
                error!(error = %e, "Failed to cancel all orders on kill switch");
            }
            return;
        }

        // Run strategy — pass canonical inventory from PositionTracker
        let inventory = self.position.net_quantity();
        let quote = match self.strategy.on_orderbook_update(&snapshot, inventory) {
            Some(q) => q,
            None => {
                self.last_snapshot = Some(snapshot);
                if self.orderbook_count % 100 == 0 {
                    if let Some((current, required)) = self.strategy.warmup_progress() {
                        info!(
                            current = current,
                            required = required,
                            "Strategy warming up"
                        );
                    }
                }
                return;
            }
        };

        // Store snapshot for stale-quote requoting (move, no clone)
        self.last_snapshot = Some(snapshot);

        // Validate quote through risk manager (may modify lots if one side exceeds limits)
        let quote = match self.risk_manager.check_quote(&quote, &self.position) {
            Ok(q) => q,
            Err(e) => {
                warn!(error = %e, "Quote rejected by risk manager");
                return;
            }
        };

        // Apply quote via QuoteManager
        self.quote_count += 1;
        match self
            .quote_manager
            .apply_quote(&quote, &mut self.execution, &self.rate_limiter)
            .await
        {
            Ok(fills) => {
                // Process any immediate fills (sandbox mode)
                for fill in fills {
                    self.process_fill(fill).await;
                }
            }
            Err(e) => {
                error!(error = %e, "Failed to apply quote");
            }
        }
    }

    async fn handle_quote_update(&mut self, quote: crate::types::QuoteUpdate) {
        // External quote update (e.g., from a separate computation task)
        let quote = match self.risk_manager.check_quote(&quote, &self.position) {
            Ok(q) => q,
            Err(e) => {
                warn!(error = %e, "External quote rejected by risk");
                return;
            }
        };

        match self
            .quote_manager
            .apply_quote(&quote, &mut self.execution, &self.rate_limiter)
            .await
        {
            Ok(fills) => {
                for fill in fills {
                    self.process_fill(fill).await;
                }
            }
            Err(e) => {
                error!(error = %e, "Failed to apply external quote");
            }
        }
    }

    async fn handle_fill(&mut self, fill: crate::types::Fill) {
        // Mark fill in execution tracker
        self.execution
            .mark_filled_by_exchange_id(&fill.order_id, fill.quantity);

        // Update active quote remaining lots (clears when fully filled)
        self.quote_manager.on_fill(&fill.order_id, fill.quantity);

        self.process_fill(fill).await;
    }

    async fn process_fill(&mut self, fill: crate::types::Fill) {
        self.fill_count += 1;

        // Update position
        self.position.apply_fill(&fill);

        // Update strategy inventory
        self.strategy.on_fill(&fill);

        // Update risk manager
        self.risk_manager.on_fill(&fill);

        if let Some(mid) = self.last_mid_price {
            let total_pnl = self.position.total_pnl(mid);
            self.risk_manager.update_pnl(total_pnl);
        }

        info!(
            side = ?fill.side,
            price = %fill.price,
            qty = fill.quantity,
            net_qty = self.position.net_quantity(),
            realized_pnl = %self.position.realized_pnl(),
            "Fill processed"
        );
    }

    async fn handle_tick(&mut self) {
        // Update risk state
        self.risk_manager
            .update_open_orders(self.execution.open_order_count());

        if let Some(mid) = self.last_mid_price {
            let total_pnl = self.position.total_pnl(mid);
            self.risk_manager.update_pnl(total_pnl);
            self.position.update_peak(total_pnl);
            let dd = self.position.drawdown_pct(total_pnl);
            self.risk_manager.update_drawdown(dd);
        }

        // Refresh stale quotes — requote immediately if any were cancelled
        let stale_refreshed = self.quote_manager
            .refresh_stale_quotes(&mut self.execution, &self.rate_limiter)
            .await;
        if stale_refreshed {
            if let Some(snapshot) = &self.last_snapshot {
                let snapshot = snapshot.clone();
                let inventory = self.position.net_quantity();
                if let Some(quote) = self.strategy.on_orderbook_update(&snapshot, inventory) {
                    if let Ok(quote) = self.risk_manager.check_quote(&quote, &self.position) {
                        self.quote_count += 1;
                        match self.quote_manager.apply_quote(&quote, &mut self.execution, &self.rate_limiter).await {
                            Ok(fills) => {
                                for fill in fills {
                                    self.process_fill(fill).await;
                                }
                            }
                            Err(e) => {
                                error!(error = %e, "Failed to requote after stale refresh");
                            }
                        }
                    }
                }
            }
        }

        // Prune closed orders
        self.execution.prune_closed_orders();

        // Log status
        if let Some(mid) = self.last_mid_price {
            self.position.log_status_with_market(mid);
        }

        info!(
            orderbooks = self.orderbook_count,
            candles = self.candle_count,
            quotes = self.quote_count,
            fills = self.fill_count,
            open_orders = self.execution.open_order_count(),
            bid_active = self.quote_manager.has_active_bid(),
            ask_active = self.quote_manager.has_active_ask(),
            strategy = %self.strategy.status_line(),
            "Pipeline tick"
        );
    }

    /// Graceful shutdown: cancel all quotes and log final P&L.
    pub async fn shutdown(&mut self) {
        warn!("Initiating graceful shutdown...");

        self.quote_manager
            .cancel_all(&mut self.execution, &self.rate_limiter)
            .await;

        if let Err(e) = self.execution.cancel_all_orders().await {
            error!(error = %e, "Error cancelling orders during shutdown");
        }

        self.position.log_status();
        info!(
            realized_pnl = %self.position.realized_pnl(),
            net_quantity = self.position.net_quantity(),
            "Final P&L report"
        );

        if !self.position.is_flat() {
            warn!(
                net_quantity = self.position.net_quantity(),
                "WARNING: Position is not flat at shutdown!"
            );
        }

        info!("Graceful shutdown complete");
    }
}
