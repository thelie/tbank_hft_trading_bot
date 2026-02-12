use rust_decimal::Decimal;
use serde::Deserialize;
use std::path::Path;

use crate::error::BotError;

#[derive(Debug, Clone, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub mode: TradingMode,
    pub api: ApiConfig,
    pub instrument: InstrumentConfig,
    pub strategy: StrategyConfig,
    pub quoting: QuotingConfig,
    pub risk: RiskConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TradingMode {
    #[default]
    Sandbox,
    Live,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiConfig {
    #[serde(default = "default_endpoint")]
    pub endpoint: String,
    #[serde(default = "default_app_name")]
    pub app_name: String,
}

fn default_endpoint() -> String {
    "https://invest-public-api.tinkoff.ru:443".to_string()
}

fn default_app_name() -> String {
    "tbank_hft_trading_bot".to_string()
}

#[derive(Debug, Clone, Deserialize)]
pub struct InstrumentConfig {
    #[serde(default = "default_ticker")]
    pub ticker: String,
    #[serde(default = "default_class_code")]
    pub class_code: String,
    pub figi: Option<String>,
    pub instrument_id: Option<String>,
    #[serde(default = "default_orderbook_depth")]
    pub orderbook_depth: i32,
    /// Minimum price increment (tick size) -- resolved at startup
    #[serde(skip)]
    pub min_price_increment: Option<Decimal>,
}

fn default_ticker() -> String {
    "CNYRUB_TOM".to_string()
}

fn default_class_code() -> String {
    "CETS".to_string()
}

fn default_orderbook_depth() -> i32 {
    20
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StrategyType {
    #[default]
    AvellanedaStoikov,
    SymmetricQuoting,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StrategyConfig {
    #[serde(default)]
    pub strategy_type: StrategyType,

    // --- Avellaneda-Stoikov parameters ---
    /// Risk aversion parameter (gamma). Higher = tighter spreads, less inventory risk.
    #[serde(default = "default_gamma")]
    pub gamma: f64,
    /// Order arrival rate (kappa). Higher = more aggressive quoting.
    #[serde(default = "default_kappa")]
    pub kappa: f64,
    /// Time horizon in seconds (T). Remaining session time.
    #[serde(default = "default_time_horizon_secs")]
    pub time_horizon_secs: f64,
    /// Volatility estimation window (number of mid-price observations).
    #[serde(default = "default_volatility_window")]
    pub volatility_window: usize,

    // --- Symmetric quoting parameters ---
    /// Base half-spread in ticks.
    #[serde(default = "default_base_spread_ticks")]
    pub base_spread_ticks: i64,
    /// Inventory skew factor: shift = skew_factor * inventory * tick_size.
    #[serde(default = "default_skew_factor")]
    pub skew_factor: f64,

    // --- Common ---
    /// Order size in lots for each side.
    #[serde(default = "default_order_lots")]
    pub order_lots: i64,
    /// Inventory skew: shift quotes by this many ticks per lot of inventory.
    /// Ensures the bot actively unwinds positions when the A-S σ²-based skew is negligible.
    #[serde(default = "default_inventory_skew_ticks")]
    pub inventory_skew_ticks: f64,
}

fn default_gamma() -> f64 { 0.1 }
fn default_kappa() -> f64 { 1.5 }
fn default_time_horizon_secs() -> f64 { 3600.0 }
fn default_volatility_window() -> usize { 100 }
fn default_base_spread_ticks() -> i64 { 3 }
fn default_skew_factor() -> f64 { 0.5 }
fn default_order_lots() -> i64 { 1 }
fn default_inventory_skew_ticks() -> f64 { 0.0 }

#[derive(Debug, Clone, Deserialize)]
pub struct QuotingConfig {
    /// Requote when price moves by this many ticks.
    #[serde(default = "default_requote_threshold_ticks")]
    pub requote_threshold_ticks: i64,
    /// Minimum spread floor in ticks.
    #[serde(default = "default_min_spread_ticks")]
    pub min_spread_ticks: i64,
    /// Max quote age before forced refresh (milliseconds).
    #[serde(default = "default_max_quote_age_ms")]
    pub max_quote_age_ms: u64,
    /// Commission percentage as decimal (e.g., 0.0005 = 0.05%).
    #[serde(default)]
    pub commission_pct: f64,
    /// Minimum commission per fill in RUB.
    #[serde(default)]
    pub commission_min_rub: Decimal,
}

fn default_requote_threshold_ticks() -> i64 { 1 }
fn default_min_spread_ticks() -> i64 { 1 }
fn default_max_quote_age_ms() -> u64 { 5000 }

#[derive(Debug, Clone, Deserialize)]
pub struct RiskConfig {
    #[serde(default = "default_max_position_lots")]
    pub max_position_lots: i64,
    #[serde(default = "default_max_single_order_lots")]
    pub max_single_order_lots: i64,
    #[serde(default = "default_daily_loss_limit")]
    pub daily_loss_limit: Decimal,
    #[serde(default = "default_max_drawdown_pct")]
    pub max_drawdown_pct: f64,
    #[serde(default = "default_price_band_pct")]
    pub price_band_pct: f64,
    #[serde(default = "default_max_open_orders")]
    pub max_open_orders: usize,
    /// Starting capital for equity-based drawdown calculation.
    /// When set to 0 (default), percentage-based drawdown check is disabled
    /// (daily_loss_limit still provides absolute protection).
    #[serde(default)]
    pub starting_capital: Decimal,
    /// Unused — rate limiting is handled by the token-bucket RateLimiter.
    /// Kept for config compatibility.
    #[serde(default = "default_max_orders_per_sec")]
    pub max_orders_per_sec: f64,
    #[serde(default = "default_trading_hours")]
    pub trading_start_hour: u32,
    #[serde(default = "default_trading_end_hour")]
    pub trading_end_hour: u32,
}

fn default_max_position_lots() -> i64 { 100 }
fn default_max_single_order_lots() -> i64 { 20 }
fn default_daily_loss_limit() -> Decimal { Decimal::new(-50_000, 0) }
fn default_max_drawdown_pct() -> f64 { 2.0 }
fn default_price_band_pct() -> f64 { 0.5 }
fn default_max_open_orders() -> usize { 4 }
fn default_max_orders_per_sec() -> f64 { 10.0 }
fn default_trading_hours() -> u32 { 7 }
fn default_trading_end_hour() -> u32 { 23 }

#[derive(Debug, Clone, Deserialize)]
pub struct LoggingConfig {
    #[serde(default = "default_log_level")]
    pub level: String,
    #[serde(default)]
    pub json: bool,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: default_log_level(),
            json: false,
        }
    }
}

fn default_log_level() -> String {
    "info".to_string()
}

impl AppConfig {
    pub fn load(path: &Path) -> crate::error::Result<Self> {
        let contents = std::fs::read_to_string(path)
            .map_err(|e| BotError::Config(format!("Failed to read config file {}: {e}", path.display())))?;
        let config: Self = toml::from_str(&contents)
            .map_err(|e| BotError::Config(format!("Failed to parse config: {e}")))?;
        config.validate()?;
        Ok(config)
    }

    /// Validate config values to prevent NaN/infinity in strategy calculations.
    pub fn validate(&self) -> crate::error::Result<()> {
        if self.strategy.gamma <= 0.0 {
            return Err(BotError::Config("strategy.gamma must be > 0".to_string()));
        }
        if self.strategy.kappa <= 0.0 {
            return Err(BotError::Config("strategy.kappa must be > 0".to_string()));
        }
        if self.strategy.time_horizon_secs <= 0.0 {
            return Err(BotError::Config("strategy.time_horizon_secs must be > 0".to_string()));
        }
        if self.strategy.volatility_window < 2 {
            return Err(BotError::Config("strategy.volatility_window must be >= 2".to_string()));
        }
        if self.strategy.order_lots <= 0 {
            return Err(BotError::Config("strategy.order_lots must be > 0".to_string()));
        }
        if self.quoting.requote_threshold_ticks <= 0 {
            return Err(BotError::Config("quoting.requote_threshold_ticks must be > 0".to_string()));
        }
        if self.quoting.min_spread_ticks <= 0 {
            return Err(BotError::Config("quoting.min_spread_ticks must be > 0".to_string()));
        }
        if self.risk.max_position_lots <= 0 {
            return Err(BotError::Config("risk.max_position_lots must be > 0".to_string()));
        }
        if self.risk.max_single_order_lots <= 0 {
            return Err(BotError::Config("risk.max_single_order_lots must be > 0".to_string()));
        }
        if self.risk.max_drawdown_pct <= 0.0 {
            return Err(BotError::Config("risk.max_drawdown_pct must be > 0".to_string()));
        }
        if self.risk.price_band_pct <= 0.0 {
            return Err(BotError::Config("risk.price_band_pct must be > 0".to_string()));
        }
        if self.risk.daily_loss_limit >= Decimal::ZERO {
            return Err(BotError::Config("risk.daily_loss_limit must be negative (e.g., -50000)".to_string()));
        }
        if self.quoting.commission_pct < 0.0 {
            return Err(BotError::Config("quoting.commission_pct must be >= 0".to_string()));
        }
        if self.quoting.commission_min_rub < Decimal::ZERO {
            return Err(BotError::Config("quoting.commission_min_rub must be >= 0".to_string()));
        }
        Ok(())
    }

    pub fn api_token() -> crate::error::Result<String> {
        std::env::var("TBANK_API_TOKEN").map_err(|_| BotError::MissingToken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_config() -> AppConfig {
        AppConfig {
            mode: TradingMode::Sandbox,
            api: ApiConfig {
                endpoint: default_endpoint(),
                app_name: default_app_name(),
            },
            instrument: InstrumentConfig {
                ticker: "TEST".to_string(),
                class_code: "TQBR".to_string(),
                figi: None,
                instrument_id: None,
                orderbook_depth: 20,
                min_price_increment: None,
            },
            strategy: StrategyConfig {
                strategy_type: StrategyType::AvellanedaStoikov,
                gamma: 0.1,
                kappa: 1.5,
                time_horizon_secs: 3600.0,
                volatility_window: 50,
                base_spread_ticks: 3,
                skew_factor: 0.5,
                order_lots: 1,
                inventory_skew_ticks: 0.0,
            },
            quoting: QuotingConfig {
                requote_threshold_ticks: 1,
                min_spread_ticks: 1,
                max_quote_age_ms: 5000,
                commission_pct: 0.0,
                commission_min_rub: Decimal::ZERO,
            },
            risk: RiskConfig {
                max_position_lots: 100,
                max_single_order_lots: 10,
                daily_loss_limit: Decimal::new(-50000, 0),
                max_drawdown_pct: 2.0,
                price_band_pct: 0.5,
                max_open_orders: 4,
                starting_capital: Decimal::ZERO,
                max_orders_per_sec: 10.0,
                trading_start_hour: 7,
                trading_end_hour: 23,
            },
            logging: LoggingConfig::default(),
        }
    }

    #[test]
    fn test_valid_config_passes() {
        assert!(valid_config().validate().is_ok());
    }

    #[test]
    fn test_zero_gamma_rejected() {
        let mut config = valid_config();
        config.strategy.gamma = 0.0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_negative_gamma_rejected() {
        let mut config = valid_config();
        config.strategy.gamma = -0.1;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_zero_kappa_rejected() {
        let mut config = valid_config();
        config.strategy.kappa = 0.0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_zero_time_horizon_rejected() {
        let mut config = valid_config();
        config.strategy.time_horizon_secs = 0.0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_volatility_window_too_small_rejected() {
        let mut config = valid_config();
        config.strategy.volatility_window = 1;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_zero_order_lots_rejected() {
        let mut config = valid_config();
        config.strategy.order_lots = 0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_zero_requote_threshold_rejected() {
        let mut config = valid_config();
        config.quoting.requote_threshold_ticks = 0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_zero_min_spread_rejected() {
        let mut config = valid_config();
        config.quoting.min_spread_ticks = 0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_zero_max_position_rejected() {
        let mut config = valid_config();
        config.risk.max_position_lots = 0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_zero_drawdown_rejected() {
        let mut config = valid_config();
        config.risk.max_drawdown_pct = 0.0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_zero_price_band_rejected() {
        let mut config = valid_config();
        config.risk.price_band_pct = 0.0;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_positive_daily_loss_limit_rejected() {
        let mut config = valid_config();
        config.risk.daily_loss_limit = Decimal::from(1000);
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_zero_daily_loss_limit_rejected() {
        let mut config = valid_config();
        config.risk.daily_loss_limit = Decimal::ZERO;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_negative_commission_pct_rejected() {
        let mut config = valid_config();
        config.quoting.commission_pct = -0.001;
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_negative_commission_min_rejected() {
        let mut config = valid_config();
        config.quoting.commission_min_rub = Decimal::new(-1, 0);
        assert!(config.validate().is_err());
    }

    #[test]
    fn test_load_default_config() {
        let config = AppConfig::load(Path::new("config/default.toml"));
        assert!(config.is_ok(), "default.toml should load and validate: {:?}", config.err());
    }

    #[test]
    fn test_load_symmetric_config() {
        let config = AppConfig::load(Path::new("config/symmetric.toml"));
        assert!(config.is_ok(), "symmetric.toml should load and validate: {:?}", config.err());
    }

    #[test]
    fn test_load_live_config() {
        let config = AppConfig::load(Path::new("config/live.toml"));
        assert!(config.is_ok(), "live.toml should load and validate: {:?}", config.err());
    }
}
