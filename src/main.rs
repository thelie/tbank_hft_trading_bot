use std::path::PathBuf;

use clap::Parser;
use rust_decimal::Decimal;
use tracing::{error, info, warn};
use tracing_subscriber::EnvFilter;

use tbank_hft_trading_bot::api::client::TBankClients;
use tbank_hft_trading_bot::api::rate_limiter::RateLimiter;
use tbank_hft_trading_bot::api::sandbox::SandboxManager;
use tbank_hft_trading_bot::config::{AppConfig, StrategyType, TradingMode};
use tbank_hft_trading_bot::engine::event::Event;
use tbank_hft_trading_bot::engine::pipeline::Pipeline;
use tbank_hft_trading_bot::execution::fill_processor::FillProcessor;
use tbank_hft_trading_bot::execution::quote_manager::QuoteManager;
use tbank_hft_trading_bot::execution::ExecutionManager;
use tbank_hft_trading_bot::market_data::MarketDataManager;
use tbank_hft_trading_bot::position::PositionTracker;
use tbank_hft_trading_bot::proto;
use tbank_hft_trading_bot::risk::kill_switch::KillSwitch;
use tbank_hft_trading_bot::risk::order_checks::DefaultRiskManager;
use tbank_hft_trading_bot::shutdown;
use tbank_hft_trading_bot::strategy::avellaneda_stoikov::AvellanedaStoikov;
use tbank_hft_trading_bot::strategy::symmetric::SymmetricQuoting;
use tbank_hft_trading_bot::strategy::MarketMakingStrategy;

#[derive(Parser)]
#[command(name = "tbank_hft_trading_bot")]
#[command(about = "T-Bank HFT Market Making Bot")]
struct Cli {
    /// Path to configuration file
    #[arg(short, long, default_value = "config/default.toml")]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    // Load configuration
    let mut config = AppConfig::load(&cli.config)?;

    // Initialize logging
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(&config.logging.level));

    if config.logging.json {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .json()
            .init();
    } else {
        tracing_subscriber::fmt().with_env_filter(filter).init();
    }

    info!(
        mode = ?config.mode,
        ticker = %config.instrument.ticker,
        strategy = ?config.strategy.strategy_type,
        "Starting T-Bank HFT Market Making Bot"
    );

    // Connect to T-Bank API
    let mut clients = TBankClients::connect(&config).await?;
    info!("Connected to T-Bank API");

    // Resolve instrument
    let instrument = resolve_instrument(&mut clients, &config).await?;
    config.instrument.figi = Some(instrument.figi.clone());
    config.instrument.instrument_id = Some(instrument.uid.clone());

    info!(
        ticker = %instrument.ticker,
        figi = %instrument.figi,
        uid = %instrument.uid,
        name = %instrument.name,
        "Instrument resolved"
    );

    // Query instrument details for tick size
    let instrument_detail = clients
        .instruments
        .get_instrument_by(proto::InstrumentRequest {
            id_type: proto::InstrumentIdType::Uid as i32,
            class_code: Some(config.instrument.class_code.clone()),
            id: instrument.uid.clone(),
        })
        .await?
        .into_inner();

    let tick_size = if let Some(instr) = &instrument_detail.instrument {
        let min_price_inc = instr
            .min_price_increment
            .as_ref()
            .map(|q| tbank_hft_trading_bot::api::conversion::quotation_to_decimal(q));
        config.instrument.min_price_increment = min_price_inc;
        info!(
            lot = instr.lot,
            min_price_increment = ?min_price_inc,
            currency = %instr.currency,
            instrument_type = %instr.instrument_type,
            name = %instr.name,
            "Instrument details"
        );
        min_price_inc.unwrap_or(Decimal::new(1, 4)) // fallback 0.0001
    } else {
        Decimal::new(1, 4)
    };

    // Get or create account
    let account_id = match config.mode {
        TradingMode::Sandbox => {
            let id = SandboxManager::ensure_account(&mut clients).await?;
            SandboxManager::log_portfolio(&mut clients, &id).await?;
            id
        }
        TradingMode::Live => {
            let accounts = clients
                .users
                .get_accounts(proto::GetAccountsRequest { status: None })
                .await?
                .into_inner();
            accounts
                .accounts
                .first()
                .map(|a| a.id.clone())
                .ok_or_else(|| anyhow::anyhow!("No live accounts found"))?
        }
    };

    info!(account_id = %account_id, "Using account");

    // Initialize strategy
    let strategy: Box<dyn MarketMakingStrategy> = match config.strategy.strategy_type {
        StrategyType::AvellanedaStoikov => {
            info!("Using strategy: Avellaneda-Stoikov");
            Box::new(AvellanedaStoikov::new(config.strategy.clone(), tick_size))
        }
        StrategyType::SymmetricQuoting => {
            info!("Using strategy: Symmetric Quoting");
            Box::new(SymmetricQuoting::new(
                config.strategy.clone(),
                config.risk.max_position_lots,
                tick_size,
            ))
        }
    };

    // Initialize components
    let kill_switch = KillSwitch::new();
    let risk_manager = Box::new(DefaultRiskManager::new(
        config.risk.clone(),
        kill_switch.clone(),
    ));
    let execution = ExecutionManager::new(
        account_id.clone(),
        config.clone(),
        clients.orders.clone(),
        clients.sandbox.clone(),
    );
    let position = PositionTracker::with_commission(
        instrument.uid.clone(),
        config.risk.starting_capital,
        config.quoting.commission_pct,
        config.quoting.commission_min_rub,
    );
    let rate_limiter = RateLimiter::new();
    let quote_manager = QuoteManager::new(
        instrument.uid.clone(),
        tick_size,
        config.quoting.clone(),
        kill_switch.clone(),
    );

    // Create pipeline
    let (mut pipeline, event_tx) = Pipeline::new(
        config.clone(),
        strategy,
        risk_manager,
        execution,
        position,
        rate_limiter,
        quote_manager,
    );

    // Set up graceful shutdown
    shutdown::setup_shutdown_signal(event_tx.clone());

    // Spawn market data stream
    let md_config = config.clone();
    let md_event_tx = event_tx.clone();
    let md_handle = tokio::spawn(async move {
        let mut md_clients = match TBankClients::connect(&md_config).await {
            Ok(c) => c,
            Err(e) => {
                error!(error = %e, "Failed to connect market data clients");
                return;
            }
        };
        let md_manager = MarketDataManager::new(md_config);
        if let Err(e) = md_manager.run(&mut md_clients, md_event_tx).await {
            error!(error = %e, "Market data stream fatal error");
        }
    });

    // Spawn trades stream (live mode only)
    let fill_handle = if config.mode == TradingMode::Live {
        let fill_event_tx = event_tx.clone();
        let fill_account_id = account_id.clone();
        let fill_config = config.clone();
        Some(tokio::spawn(async move {
            if let Err(e) = FillProcessor::run(
                fill_config,
                vec![fill_account_id],
                fill_event_tx,
            )
            .await
            {
                error!(error = %e, "Trades stream fatal error");
            }
        }))
    } else {
        info!("Sandbox mode: TradesStream skipped (fills from order responses)");
        None
    };

    // Spawn periodic tick (10 seconds for HFT)
    let tick_tx = event_tx.clone();
    let tick_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(tokio::time::Duration::from_secs(10));
        loop {
            interval.tick().await;
            if tick_tx.send(Event::Tick).await.is_err() {
                break;
            }
        }
    });

    // Run the main pipeline
    info!("Starting market making event pipeline");
    pipeline.run().await?;

    // Graceful shutdown
    pipeline.shutdown().await;

    // Cleanup spawned tasks
    tick_handle.abort();
    md_handle.abort();
    if let Some(h) = fill_handle {
        h.abort();
    }

    info!("HFT Market Making Bot stopped");
    Ok(())
}

/// Resolve the instrument FIGI and UID from ticker and class code.
async fn resolve_instrument(
    clients: &mut TBankClients,
    config: &AppConfig,
) -> anyhow::Result<proto::InstrumentShort> {
    let response = clients
        .instruments
        .find_instrument(proto::FindInstrumentRequest {
            query: config.instrument.ticker.clone(),
            instrument_kind: None,
            api_trade_available_flag: None,
        })
        .await?
        .into_inner();

    // Find exact match by ticker and class code
    for instr in &response.instruments {
        if instr.ticker == config.instrument.ticker
            && instr.class_code == config.instrument.class_code
        {
            return Ok(instr.clone());
        }
    }

    // Fallback: first match by ticker
    for instr in &response.instruments {
        if instr.ticker == config.instrument.ticker {
            warn!(
                class_code = %instr.class_code,
                "Exact class code match not found, using first ticker match"
            );
            return Ok(instr.clone());
        }
    }

    Err(anyhow::anyhow!(
        "Instrument {} not found",
        config.instrument.ticker
    ))
}
