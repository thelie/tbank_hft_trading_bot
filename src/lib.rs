pub mod api;
pub mod config;
pub mod engine;
pub mod error;
pub mod execution;
pub mod market_data;
pub mod position;
pub mod risk;
pub mod shutdown;
pub mod strategy;
pub mod types;

/// Re-export generated proto types at a convenient path.
pub mod proto {
    tonic::include_proto!("tinkoff.public.invest.api.contract.v1");
}
