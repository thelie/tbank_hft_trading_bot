pub mod orderbook;
pub mod volatility;

use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tokio_stream::StreamExt;
use tracing::{debug, error, info, warn};

use crate::api::client::TBankClients;
use crate::api::conversion::{quotation_to_decimal, timestamp_to_datetime};
use crate::config::AppConfig;
use crate::engine::event::Event;
use crate::error::Result;
use crate::proto;
use crate::types::{Candle, OrderBookLevel, OrderBookSnapshot};

enum StreamExit {
    ChannelClosed,
    StreamEnded,
}

/// Manages market data subscriptions and forwards events to the pipeline.
pub struct MarketDataManager {
    config: AppConfig,
}

impl MarketDataManager {
    pub fn new(config: AppConfig) -> Self {
        Self { config }
    }

    /// Subscribe to order book and candle streams, forwarding events to the pipeline.
    /// Reconnects automatically on stream errors with exponential backoff.
    pub async fn run(
        &self,
        clients: &mut TBankClients,
        event_tx: mpsc::Sender<Event>,
    ) -> Result<()> {
        let mut backoff_secs = 1u64;
        const MAX_BACKOFF_SECS: u64 = 60;

        loop {
            match self.run_stream(clients, &event_tx).await {
                Ok(StreamExit::ChannelClosed) => {
                    debug!("Event channel closed, stopping market data");
                    return Ok(());
                }
                Ok(StreamExit::StreamEnded) => {
                    warn!(
                        retry_in_secs = backoff_secs,
                        "Market data stream ended, reconnecting"
                    );
                }
                Err(e) => {
                    error!(
                        error = %e,
                        retry_in_secs = backoff_secs,
                        "Market data stream error, reconnecting"
                    );
                }
            }

            tokio::time::sleep(tokio::time::Duration::from_secs(backoff_secs)).await;
            backoff_secs = (backoff_secs * 2).min(MAX_BACKOFF_SECS);

            match TBankClients::connect(&self.config).await {
                Ok(new_clients) => {
                    *clients = new_clients;
                    backoff_secs = 1;
                    info!("Market data stream reconnected");
                }
                Err(e) => {
                    error!(error = %e, "Failed to reconnect, will retry");
                }
            }
        }
    }

    async fn run_stream(
        &self,
        clients: &mut TBankClients,
        event_tx: &mpsc::Sender<Event>,
    ) -> std::result::Result<StreamExit, crate::error::BotError> {
        let instrument_id = self
            .config
            .instrument
            .instrument_id
            .clone()
            .ok_or_else(|| {
                crate::error::BotError::InstrumentNotFound("instrument_id not resolved".to_string())
            })?;

        let depth = self.config.instrument.orderbook_depth;

        info!(
            instrument_id = %instrument_id,
            depth = depth,
            "Subscribing to market data streams"
        );

        // Order book subscription (depth=20 for deeper MM intelligence)
        let orderbook_sub = proto::MarketDataRequest {
            payload: Some(
                proto::market_data_request::Payload::SubscribeOrderBookRequest(
                    proto::SubscribeOrderBookRequest {
                        subscription_action: proto::SubscriptionAction::Subscribe as i32,
                        #[allow(deprecated)]
                        instruments: vec![proto::OrderBookInstrument {
                            figi: String::new(),
                            instrument_id: instrument_id.clone(),
                            depth,
                            order_book_type: 0,
                        }],
                    },
                ),
            ),
        };

        // Candle subscription (1-min) for volatility estimation
        let candle_sub = proto::MarketDataRequest {
            payload: Some(
                proto::market_data_request::Payload::SubscribeCandlesRequest(
                    proto::SubscribeCandlesRequest {
                        subscription_action: proto::SubscriptionAction::Subscribe as i32,
                        #[allow(deprecated)]
                        instruments: vec![proto::CandleInstrument {
                            figi: String::new(),
                            instrument_id: instrument_id.clone(),
                            interval: proto::SubscriptionInterval::OneMinute as i32,
                        }],
                        waiting_close: true,
                        candle_source_type: None,
                    },
                ),
            ),
        };

        let (req_tx, req_rx) = tokio::sync::mpsc::channel(16);
        req_tx.send(orderbook_sub).await.map_err(|_| {
            crate::error::BotError::MarketData("Failed to send orderbook subscription".into())
        })?;
        req_tx.send(candle_sub).await.map_err(|_| {
            crate::error::BotError::MarketData("Failed to send candle subscription".into())
        })?;

        let request_stream = ReceiverStream::new(req_rx);
        let mut response_stream = clients
            .market_data_stream
            .market_data_stream(request_stream)
            .await?
            .into_inner();

        let _keep_alive = req_tx;

        info!("Market data stream connected");

        while let Some(result) = response_stream.next().await {
            match result {
                Ok(response) => {
                    if let Some(payload) = response.payload {
                        match payload {
                            proto::market_data_response::Payload::Orderbook(ob) => {
                                let snapshot = parse_orderbook(&ob);
                                if event_tx
                                    .send(Event::OrderBookUpdate(snapshot))
                                    .await
                                    .is_err()
                                {
                                    return Ok(StreamExit::ChannelClosed);
                                }
                            }
                            proto::market_data_response::Payload::Candle(c) => {
                                let candle = parse_candle(&c);
                                if event_tx
                                    .send(Event::CandleUpdate(candle))
                                    .await
                                    .is_err()
                                {
                                    return Ok(StreamExit::ChannelClosed);
                                }
                            }
                            proto::market_data_response::Payload::SubscribeOrderBookResponse(
                                resp,
                            ) => {
                                for sub in &resp.order_book_subscriptions {
                                    let ok = sub.subscription_status
                                        == proto::SubscriptionStatus::Success as i32;
                                    if ok {
                                        info!(
                                            instrument = %sub.instrument_uid,
                                            "Order book subscription OK"
                                        );
                                    } else {
                                        error!(
                                            instrument = %sub.instrument_uid,
                                            status = sub.subscription_status,
                                            "Order book subscription FAILED"
                                        );
                                    }
                                }
                            }
                            proto::market_data_response::Payload::SubscribeCandlesResponse(
                                resp,
                            ) => {
                                for sub in &resp.candles_subscriptions {
                                    let ok = sub.subscription_status
                                        == proto::SubscriptionStatus::Success as i32;
                                    if ok {
                                        info!(
                                            instrument = %sub.instrument_uid,
                                            "Candles subscription OK"
                                        );
                                    } else {
                                        error!(
                                            instrument = %sub.instrument_uid,
                                            status = sub.subscription_status,
                                            "Candles subscription FAILED"
                                        );
                                    }
                                }
                            }
                            proto::market_data_response::Payload::Ping(_) => {
                                debug!("Market data ping");
                            }
                            other => {
                                debug!(?other, "Unhandled market data payload");
                            }
                        }
                    }
                }
                Err(e) => {
                    return Err(crate::error::BotError::MarketData(e.to_string()));
                }
            }
        }

        Ok(StreamExit::StreamEnded)
    }
}

fn parse_orderbook(ob: &proto::OrderBook) -> OrderBookSnapshot {
    let bids = ob
        .bids
        .iter()
        .map(|o| OrderBookLevel {
            price: o
                .price
                .as_ref()
                .map(quotation_to_decimal)
                .unwrap_or_default(),
            quantity: o.quantity,
        })
        .collect();

    let asks = ob
        .asks
        .iter()
        .map(|o| OrderBookLevel {
            price: o
                .price
                .as_ref()
                .map(quotation_to_decimal)
                .unwrap_or_default(),
            quantity: o.quantity,
        })
        .collect();

    let timestamp = ob
        .time
        .as_ref()
        .map(timestamp_to_datetime)
        .unwrap_or_default();

    OrderBookSnapshot {
        instrument_id: ob.instrument_uid.clone(),
        bids,
        asks,
        timestamp,
    }
}

fn parse_candle(c: &proto::Candle) -> Candle {
    Candle {
        open: c
            .open
            .as_ref()
            .map(quotation_to_decimal)
            .unwrap_or_default(),
        high: c
            .high
            .as_ref()
            .map(quotation_to_decimal)
            .unwrap_or_default(),
        low: c
            .low
            .as_ref()
            .map(quotation_to_decimal)
            .unwrap_or_default(),
        close: c
            .close
            .as_ref()
            .map(quotation_to_decimal)
            .unwrap_or_default(),
        volume: c.volume,
        timestamp: c
            .time
            .as_ref()
            .map(timestamp_to_datetime)
            .unwrap_or_default(),
        is_complete: {
            let candle_time = c
                .time
                .as_ref()
                .map(timestamp_to_datetime)
                .unwrap_or_default();
            let age = chrono::Utc::now() - candle_time;
            age.num_seconds() >= 60
        },
    }
}
