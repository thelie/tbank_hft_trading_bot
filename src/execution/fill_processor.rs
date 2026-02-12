use tokio::sync::mpsc;
use tokio_stream::StreamExt;
use tracing::{debug, error, info, warn};

use crate::api::client::{AuthInterceptor, TBankClients};
use crate::api::conversion::{quotation_to_decimal, timestamp_to_datetime};
use crate::config::AppConfig;
use crate::engine::event::Event;
use crate::error::Result;
use crate::proto;
use crate::types::{Fill, Side};

/// Processes the TradesStream to receive fill notifications.
/// Reconnects automatically with exponential backoff.
pub struct FillProcessor;

enum StreamExit {
    ChannelClosed,
    StreamEnded,
}

impl FillProcessor {
    pub async fn run(
        config: AppConfig,
        accounts: Vec<String>,
        event_tx: mpsc::Sender<Event>,
    ) -> Result<()> {
        let mut backoff_secs = 1u64;
        const MAX_BACKOFF_SECS: u64 = 60;

        loop {
            let clients = match TBankClients::connect(&config).await {
                Ok(c) => c,
                Err(e) => {
                    error!(error = %e, retry_in_secs = backoff_secs, "Failed to connect trades stream");
                    tokio::time::sleep(tokio::time::Duration::from_secs(backoff_secs)).await;
                    backoff_secs = (backoff_secs * 2).min(MAX_BACKOFF_SECS);
                    continue;
                }
            };

            // Reset backoff on successful connection
            backoff_secs = 1;

            match Self::run_stream(clients.orders_stream, &accounts, &event_tx).await {
                Ok(StreamExit::ChannelClosed) => {
                    debug!("Event channel closed, stopping trades stream");
                    return Ok(());
                }
                Ok(StreamExit::StreamEnded) => {
                    warn!(retry_in_secs = backoff_secs, "Trades stream ended, reconnecting");
                }
                Err(e) => {
                    error!(error = %e, retry_in_secs = backoff_secs, "Trades stream error, reconnecting");
                }
            }

            tokio::time::sleep(tokio::time::Duration::from_secs(backoff_secs)).await;
            backoff_secs = (backoff_secs * 2).min(MAX_BACKOFF_SECS);
        }
    }

    async fn run_stream(
        mut orders_stream_client: proto::orders_stream_service_client::OrdersStreamServiceClient<
            tonic::service::interceptor::InterceptedService<
                tonic::transport::Channel,
                AuthInterceptor,
            >,
        >,
        accounts: &[String],
        event_tx: &mpsc::Sender<Event>,
    ) -> std::result::Result<StreamExit, crate::error::BotError> {
        let request = proto::TradesStreamRequest {
            accounts: accounts.to_vec(),
            ping_delay_ms: None,
        };

        let mut stream = orders_stream_client
            .trades_stream(request)
            .await?
            .into_inner();

        info!("Trades stream connected");

        while let Some(result) = stream.next().await {
            match result {
                Ok(response) => {
                    if let Some(payload) = response.payload {
                        match payload {
                            proto::trades_stream_response::Payload::OrderTrades(trades) => {
                                let direction = trades.direction;
                                let order_id = trades.order_id.clone();

                                for trade in &trades.trades {
                                    let side = if direction == proto::OrderDirection::Buy as i32 {
                                        Side::Buy
                                    } else {
                                        Side::Sell
                                    };

                                    let price = trade
                                        .price
                                        .as_ref()
                                        .map(quotation_to_decimal)
                                        .unwrap_or_default();

                                    let fill = Fill {
                                        order_id: order_id.clone(),
                                        instrument_id: trades.instrument_uid.clone(),
                                        side,
                                        price,
                                        quantity: trade.quantity,
                                        timestamp: trade
                                            .date_time
                                            .as_ref()
                                            .map(timestamp_to_datetime)
                                            .unwrap_or_default(),
                                    };

                                    info!(
                                        order_id = %fill.order_id,
                                        side = ?fill.side,
                                        price = %fill.price,
                                        qty = fill.quantity,
                                        "Fill received from stream"
                                    );

                                    if event_tx.send(Event::TradeExecution(fill)).await.is_err() {
                                        return Ok(StreamExit::ChannelClosed);
                                    }
                                }
                            }
                            proto::trades_stream_response::Payload::Ping(_) => {
                                debug!("Trades stream ping");
                            }
                            _ => {}
                        }
                    }
                }
                Err(e) => {
                    return Err(crate::error::BotError::MarketData(format!(
                        "Trades stream error: {e}"
                    )));
                }
            }
        }

        Ok(StreamExit::StreamEnded)
    }
}
