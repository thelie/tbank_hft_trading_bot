pub mod fill_processor;
pub mod order_tracker;
pub mod quote_manager;

use tonic::service::interceptor::InterceptedService;
use tonic::transport::Channel;
use tracing::{error, info};

use chrono::Utc;

use crate::api::client::AuthInterceptor;
use crate::api::conversion::{decimal_to_quotation, money_value_to_decimal};
use crate::config::{AppConfig, TradingMode};
use crate::error::Result;
use crate::proto;
use crate::types::{Fill, OrderRequest, OrderType, Side, TimeInForce};

use self::order_tracker::OrderTracker;

/// Manages order submission and lifecycle tracking.
/// Simplified for market making: no stop orders.
pub struct ExecutionManager {
    account_id: String,
    config: AppConfig,
    orders_client: proto::orders_service_client::OrdersServiceClient<
        InterceptedService<Channel, AuthInterceptor>,
    >,
    sandbox_client: proto::sandbox_service_client::SandboxServiceClient<
        InterceptedService<Channel, AuthInterceptor>,
    >,
    tracker: OrderTracker,
}

impl ExecutionManager {
    pub fn new(
        account_id: String,
        config: AppConfig,
        orders_client: proto::orders_service_client::OrdersServiceClient<
            InterceptedService<Channel, AuthInterceptor>,
        >,
        sandbox_client: proto::sandbox_service_client::SandboxServiceClient<
            InterceptedService<Channel, AuthInterceptor>,
        >,
    ) -> Self {
        Self {
            account_id,
            config,
            orders_client,
            sandbox_client,
            tracker: OrderTracker::new(),
        }
    }

    /// Submit an order to the exchange (sandbox or live).
    /// Returns (exchange_order_id, Option<Fill>). Fill is present in sandbox mode.
    pub async fn submit_order(&mut self, request: &OrderRequest) -> Result<(String, Option<Fill>)> {
        let direction = match request.side {
            Side::Buy => proto::OrderDirection::Buy as i32,
            Side::Sell => proto::OrderDirection::Sell as i32,
        };

        let order_type = match request.order_type {
            OrderType::Market => proto::OrderType::Market as i32,
            OrderType::Limit => proto::OrderType::Limit as i32,
            OrderType::BestPrice => proto::OrderType::Bestprice as i32,
        };

        let time_in_force = match request.time_in_force {
            TimeInForce::Gtc => proto::TimeInForceType::TimeInForceDay as i32,
            TimeInForce::Ioc => proto::TimeInForceType::TimeInForceFillAndKill as i32,
            TimeInForce::Fok => proto::TimeInForceType::TimeInForceFillOrKill as i32,
        };

        let price = request.price.map(decimal_to_quotation);

        let post_request = proto::PostOrderRequest {
            instrument_id: request.instrument_id.clone(),
            quantity: request.lots,
            direction,
            account_id: self.account_id.clone(),
            order_type,
            order_id: request.order_id.clone(),
            price,
            time_in_force,
            price_type: proto::PriceType::Currency as i32,
            ..Default::default()
        };

        let response = if self.config.mode == TradingMode::Sandbox {
            self.sandbox_client
                .post_sandbox_order(post_request)
                .await?
                .into_inner()
        } else {
            self.orders_client
                .post_order(post_request)
                .await?
                .into_inner()
        };

        let order_id = response.order_id.clone();
        let status = response.execution_report_status;
        let lots_executed = response.lots_executed;

        info!(
            order_id = %order_id,
            status = status,
            lots_requested = request.lots,
            lots_executed = lots_executed,
            side = ?request.side,
            price = ?request.price,
            "Order submitted"
        );

        self.tracker.track_order(request.clone(), order_id.clone());

        // In sandbox mode, extract fill from the response directly
        let fill = if self.config.mode == TradingMode::Sandbox && lots_executed > 0 {
            let exec_price = response
                .executed_order_price
                .as_ref()
                .map(money_value_to_decimal)
                .or(request.price)
                .unwrap_or_default();

            if exec_price.is_zero() {
                error!(order_id = %order_id, "Execution price is zero — response missing price and no limit price");
            }

            self.tracker.add_fill(&request.order_id, lots_executed);

            Some(Fill {
                order_id: order_id.clone(),
                instrument_id: request.instrument_id.clone(),
                side: request.side,
                price: exec_price,
                quantity: lots_executed,
                timestamp: Utc::now(),
            })
        } else {
            None
        };

        Ok((order_id, fill))
    }

    /// Cancel an order by exchange order ID.
    pub async fn cancel_order(&mut self, order_id: &str) -> Result<()> {
        let request = proto::CancelOrderRequest {
            account_id: self.account_id.clone(),
            order_id: order_id.to_string(),
            order_id_type: None,
        };

        if self.config.mode == TradingMode::Sandbox {
            self.sandbox_client
                .cancel_sandbox_order(request)
                .await?;
        } else {
            self.orders_client.cancel_order(request).await?;
        }

        info!(order_id = %order_id, "Order cancelled");
        if let Some(client_id) = self
            .tracker
            .resolve_client_id(order_id)
            .map(|s| s.to_string())
        {
            self.tracker.mark_cancelled(&client_id);
        }
        Ok(())
    }

    /// Cancel all open orders.
    pub async fn cancel_all_orders(&mut self) -> Result<()> {
        let exchange_ids: Vec<String> = self.tracker.open_exchange_order_ids().collect();

        for exchange_id in exchange_ids {
            if let Err(e) = self.cancel_order(&exchange_id).await {
                error!(order_id = %exchange_id, error = %e, "Failed to cancel order");
            }
        }

        Ok(())
    }

    pub fn open_order_count(&self) -> usize {
        self.tracker.open_count()
    }

    /// Mark an order as filled by exchange order ID (for live mode fills).
    pub fn mark_filled_by_exchange_id(&mut self, exchange_order_id: &str, quantity: i64) -> bool {
        self.tracker
            .add_fill_by_exchange_id(exchange_order_id, quantity)
            .is_some()
    }

    /// Prune completed/cancelled orders to prevent unbounded memory growth.
    pub fn prune_closed_orders(&mut self) {
        self.tracker.prune_closed();
    }

    pub fn tracker(&self) -> &OrderTracker {
        &self.tracker
    }
}
