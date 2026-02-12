use thiserror::Error;

#[derive(Error, Debug)]
pub enum BotError {
    #[error("gRPC error: {0}")]
    Grpc(#[from] tonic::Status),

    #[error("gRPC transport error: {0}")]
    Transport(#[from] tonic::transport::Error),

    #[error("Configuration error: {0}")]
    Config(String),

    #[error("API token not set: set TBANK_API_TOKEN environment variable")]
    MissingToken,

    #[error("Instrument not found: {0}")]
    InstrumentNotFound(String),

    #[error("Risk check failed: {0}")]
    RiskRejected(String),

    #[error("Rate limit exceeded for {method}")]
    RateLimited { method: String },

    #[error("Order rejected: {0}")]
    OrderRejected(String),

    #[error("Position error: {0}")]
    Position(String),

    #[error("Market data error: {0}")]
    MarketData(String),

    #[error("Strategy error: {0}")]
    Strategy(String),

    #[error("Kill switch activated: {0}")]
    KillSwitch(String),

    #[error("Shutdown in progress")]
    ShuttingDown,

    #[error("Decimal conversion error: {0}")]
    Decimal(#[from] rust_decimal::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, BotError>;
