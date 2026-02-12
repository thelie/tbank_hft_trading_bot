# T-Bank HFT Market Making Bot

High-frequency market making bot for the [T-Bank Invest API](https://github.com/RussianInvestments/investAPI) (MOEX). Continuously quotes both sides of the order book and profits from the bid-ask spread while managing inventory risk.

Configurable instrument — default presets for **CNYRUB_TOM** (CETS), **SBER**, **VTBR** (TQBR), or any MOEX instrument.

## How It Works

```
Order Book Stream (gRPC, depth=20)
        │
        ▼
┌─────────────────┐
│    Strategy      │  Avellaneda-Stoikov or Symmetric Quoting
│  computes bid/   │  (inventory from PositionTracker)
│  ask quotes      │
└────────┬────────┘
         │ QuoteUpdate (bid_price, ask_price, lots)
         ▼
┌─────────────────┐
│  Risk Manager    │  Position limits, P&L limits, price band,
│  validates       │  trading hours, kill switch
└────────┬────────┘
         │
         ▼
┌─────────────────┐
│  Quote Manager   │  Cancel-and-replace when mid moves,
│  manages resting │  tick rounding, min spread floor,
│  bid + ask       │  commission-aware break-even floor,
│                  │  stale quote refresh + requote,
│                  │  kill switch guard
└────────┬────────┘
         │
         ▼
    T-Bank API (PostOrder / CancelOrder)
```

Unlike directional trading bots that emit buy/sell signals, this bot:
- Maintains **resting limit orders** on both sides (Day/GTC)
- **Requotes** when the mid-price moves beyond a configurable tick threshold
- **Re-quotes after stale cancellation** — cancelled stale orders are immediately replaced
- Manages **inventory risk** via a single canonical `PositionTracker` passed to strategies
- Tracks **commissions** per fill and reports net P&L (gross minus fees)
- Enforces a **commission-aware spread floor** — never quotes tighter than the break-even spread
- Triggers a **kill switch** on loss/drawdown breaches, cancelling all quotes
- Kill switch is checked both in the pipeline and inside QuoteManager (no race window)

## Strategies

### Avellaneda-Stoikov (`avellaneda_stoikov`)

Optimal market making model from the 2008 paper by Avellaneda & Stoikov.

- **Reservation price**: `r = s - q × γ × σ² × τ` — shifts mid based on inventory `q`
- **Optimal spread**: `δ = γ × σ² × τ + (2/γ) × ln(1 + γ/κ)` — widens with volatility
- **Quotes**: `bid = r - δ/2`, `ask = r + δ/2`
- **Cyclic time horizon**: `τ` resets every `time_horizon_secs`, so the bot operates continuously without degrading to a constant minimum spread
- **Parameters**: `γ` (risk aversion, must be > 0), `κ` (order arrival rate, must be > 0), `σ` (real-time volatility from rolling log-returns)

### Symmetric Quoting (`symmetric_quoting`)

Simple fixed-spread strategy with linear inventory skew.

- **Quotes**: `bid = mid - spread`, `ask = mid + spread`
- **Inventory skew**: both quotes shift by `skew_factor × inventory × tick_size`
- **Position guard**: stops quoting on one side when inventory hits `max_position_lots`

## Project Structure

```
src/
├── main.rs                     Entry point, CLI, component wiring
├── lib.rs                      Module declarations, proto re-export
├── config.rs                   TOML config with startup validation
├── types.rs                    Side, OrderBookSnapshot, Fill, QuoteUpdate, Candle
├── error.rs                    BotError enum
├── shutdown.rs                 Ctrl+C handler
├── api/
│   ├── client.rs               gRPC clients, AuthInterceptor, TLS channel
│   ├── conversion.rs           Quotation <-> Decimal, Timestamp <-> DateTime
│   ├── rate_limiter.rs         Token-bucket per API method
│   └── sandbox.rs              Sandbox account management
├── market_data/
│   ├── mod.rs                  Order book + candle stream subscriptions
│   ├── orderbook.rs            OrderBookTracker
│   └── volatility.rs           Rolling mid-price volatility estimator
├── engine/
│   ├── event.rs                Event enum (OrderBookUpdate, TradeExecution, Tick, ...)
│   └── pipeline.rs             Market making event loop
├── strategy/
│   ├── mod.rs                  MarketMakingStrategy trait (inventory passed in)
│   ├── avellaneda_stoikov.rs   A-S optimal quoting
│   └── symmetric.rs            Fixed spread + inventory skew
├── execution/
│   ├── mod.rs                  ExecutionManager (order submission)
│   ├── order_tracker.rs        Client <-> exchange order ID mapping
│   ├── quote_manager.rs        Active bid/ask lifecycle, cancel-and-replace, kill switch guard
│   └── fill_processor.rs       TradesStream processor (live mode)
├── position/
│   └── mod.rs                  PositionTracker (net qty, avg price, P&L, commission tracking)
└── risk/
    ├── mod.rs                  RiskManager trait (check_order, check_quote)
    ├── order_checks.rs         DefaultRiskManager (all checks + kill switch)
    ├── position_limits.rs      Max position / order size
    ├── pnl_limits.rs           Daily loss & drawdown limits
    └── kill_switch.rs          Atomic kill switch (shared via Arc)
```

## Configuration

Three config presets are provided:

| File | Mode | Strategy | Description |
|------|------|----------|-------------|
| `config/default.toml` | Sandbox | Avellaneda-Stoikov | Development & testing |
| `config/symmetric.toml` | Sandbox | Symmetric Quoting | Simpler strategy testing |
| `config/live.toml` | Live | Avellaneda-Stoikov | Production template |

All configs are **validated at load time** — invalid values (zero gamma/kappa, positive daily_loss_limit, negative limits, etc.) are rejected with a clear error message before the bot starts.

### Key Config Sections

```toml
[instrument]
ticker = "CNYRUB_TOM"
class_code = "CETS"
orderbook_depth = 20        # Deeper book for MM intelligence

[strategy]
strategy_type = "avellaneda_stoikov"
gamma = 0.1                 # Risk aversion (must be > 0, higher = tighter spread)
kappa = 1.5                 # Order arrival rate (must be > 0)
time_horizon_secs = 3600.0  # Session time horizon (must be > 0)
volatility_window = 50      # Mid-price observations for sigma (must be >= 2)
order_lots = 10             # Lots per side

[quoting]
requote_threshold_ticks = 1  # Requote when price moves 1+ ticks
min_spread_ticks = 1         # Minimum spread floor
max_quote_age_ms = 5000      # Cancel stale quotes after 5s (then requote)
commission_pct = 0.0005      # 0.05% per fill (0.0 for sandbox)
commission_min_rub = "0.04"  # Min fee per fill in RUB ("0" for sandbox)

[risk]
max_position_lots = 100
max_single_order_lots = 10
daily_loss_limit = "-50000"
max_drawdown_pct = 2.0
price_band_pct = 0.5         # Max deviation from mid
max_open_orders = 4
trading_start_hour = 7       # Moscow time
trading_end_hour = 23
```

## Prerequisites

- Rust 1.70+
- T-Bank Invest API token ([get one here](https://www.tinkoff.ru/invest/))
- Git (for proto submodule)

## Build & Run

```bash
# Clone and build
git clone <repo-url>
cd tbank_hft_trading_bot
git submodule update --init --recursive
cargo build

# Run tests (87 tests)
cargo test

# Run in sandbox mode (default)
export TBANK_API_TOKEN=<your-token>
cargo run -- -c config/default.toml

# Run with symmetric strategy
cargo run -- -c config/symmetric.toml

# Reset sandbox (close all sandbox accounts)
cargo run --example reset_sandbox
```

## Tests

87 unit tests covering all core components:

| Module | Tests | What's covered |
|--------|-------|----------------|
| `config` | 19 | Validation of all strategy/quoting/risk/commission params, daily_loss_limit sign, config file loading |
| `risk/order_checks` | 13 | Kill switch, price band, max orders, crossed quotes, P&L/drawdown triggers, position-limit single-side pass-through |
| `execution/order_tracker` | 11 | Track/resolve, partial/full fills, cancel, prune, exchange ID lookup |
| `risk/pnl_limits` | 8 | Daily loss/drawdown boundary conditions |
| `risk/position_limits` | 6 | Single order limit, position limit, long/short sides |
| `risk/kill_switch` | 5 | Trigger, reset, clone shares state, idempotent |
| `api/rate_limiter` | 7 | Token bucket, acquire, check, global token refund on method exhaustion |
| `market_data/volatility` | 4 | Warmup, rolling window, constant price, positive sigma |
| `strategy/avellaneda_stoikov` | 3 | Warmup, quote production, inventory skew |
| `strategy/symmetric` | 3 | Basic quotes, inventory skew, max inventory guard |
| `api/conversion` | 3 | Quotation roundtrip, zero, negative |
| `position` | 5 | Buy→sell P&L, short→cover P&L, commission % tracking, min fee floor, zero commission |

## Risk Controls

| Control | Default | Trigger |
|---------|---------|---------|
| Max position | 100 lots | Zeros the overweight side, allows reducing side through |
| Max single order | 10 lots | Rejects oversized orders |
| Daily loss limit | -50,000 RUB | Kill switch: cancels all quotes |
| Max drawdown | 2% | Kill switch: cancels all quotes |
| Price band | ±0.5% from mid | Rejects quotes outside band |
| Max open orders | 4 | Rejects new quotes |
| Trading hours | 07:00–23:00 MSK | Rejects quotes outside hours (supports overnight wrap) |
| Commission spread floor | 2 × max(mid×pct, min) | Widens quotes to break-even when commission dominates |
| Stale quote age | 5,000 ms | Auto-cancels and requotes |
| Config validation | Startup | Rejects invalid gamma/kappa/lots/commission/etc. |

The **kill switch** is an atomic flag shared via `Arc<AtomicBool>` — once triggered by a loss or drawdown breach, all quotes are immediately cancelled and no new quotes are placed until restart. It is checked at two levels: in the pipeline event loop and inside QuoteManager before every order placement.

## API Rate Limits

The built-in token-bucket rate limiter enforces T-Bank API limits:

- Global: 50 req/sec
- PostOrder: 15/sec
- CancelOrder: 100/min
- Market data: 300/min
- Stream subscriptions: 100/min

When a method-specific bucket is exhausted, the consumed global token is properly refunded to avoid token leakage.

## Sandbox vs Live

- **Sandbox** (default): Fills arrive in the `PostOrderResponse` directly. No TradesStream needed.
- **Live**: Fills arrive asynchronously via the `TradesStream` (gRPC streaming). The fill processor reconnects automatically with exponential backoff.

Switch modes by setting `mode = "live"` in the config file.

## Architecture Notes

- **Single source of inventory**: `PositionTracker` is the canonical inventory source, passed to strategies via `on_orderbook_update(snapshot, inventory)`. Strategies never track their own position.
- **Partial fill tracking**: `QuoteManager` tracks remaining lots per active quote — partial fills decrement the count, and the quote is only cleared when fully filled (preventing duplicate replacement orders).
- **One-sided quoting at position limits**: When position hits the max on one side, `check_quote` zeros that side's lots instead of rejecting the entire quote — the reducing side continues to quote, enabling inventory recovery.
- **Stale quote recovery**: When quotes exceed `max_quote_age_ms`, they are cancelled and immediately replaced using the last orderbook snapshot.
- **Execution price fallback**: If the exchange doesn't return an execution price (rare), the limit price from the request is used as fallback.
- **Safe numeric conversions**: `decimal_to_quotation` clamps on overflow instead of panicking; `timestamp_to_datetime` safely handles negative nanos; Decimal-to-f64 conversions use `ToPrimitive` instead of string parsing.
- **Reconnection with backoff reset**: Both market data and fill processor streams reset their exponential backoff after a successful connection, preventing permanent slow reconnection after transient errors.
