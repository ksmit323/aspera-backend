# Aspera Backend

A production-grade Rust backend service that enables secure, on-demand USDC/USDT payments on Base, Ethereum, Arbitrum, and BNB Chain for one-time purchases of the Aspera desktop application.

Buyers create an order, send official USDC or official USDT directly on-chain to a recipient wallet, prove control of the sending address via an EIP-191 signature, and receive a short-lived, limited-use download token. The service performs real-time on-chain verification without relying on background indexers or third-party payment processors. Each enabled rail (Base, Ethereum, Arbitrum, BNB Chain) accepts both official stables as an accepted set (50 whole tokens of either asset pays the $50 order); the backend advertises the set and records which token arrived. The existing USDC create/rails fields remain backward compatible.

## Features

- **Direct on-chain verification** — No indexer or webhook dependency. Buyers submit a transaction hash and signature; the backend verifies the payment in real time using two RPC calls and ERC-20 `Transfer` log decoding.
- **Front-run protection** — Every payment submission requires a valid EIP-191 `personal_sign` over a unique message containing the order ID.
- **One-time download tokens** — Tokens are single-use per download (capped at 3 attempts) with a 24-hour expiry. Tokens are issued only after successful on-chain confirmation.
- **Atomic delivery** — File serving and download-count increment happen atomically to prevent race conditions or over-delivery.
- **SQLite with WAL** — Reliable embedded database with write-ahead logging, normal synchronous mode, and busy timeout for concurrent access.
- **Structured observability** — All major state transitions are logged at `info` level (failures at `warn`/`error`) using the `tracing` crate.
- **Production CORS & configuration** — Origin-locked CORS, required environment validation at startup, and fail-fast behavior for misconfiguration.
- **Simple deployment model** — Single binary, local binary storage, designed to run behind Caddy or nginx with TLS.

## Architecture

```
┌──────────────┐     HTTPS      ┌─────────────────────┐
│  Frontend    │────────────────►│   Aspera Backend    │
│ (Next.js)    │                │  (Actix-web + Rust) │
└──────────────┘                └──────────┬──────────┘
                                           │
                    ┌──────────────────────┼──────────────────────┐
                    │                      │                      │
             ┌──────▼──────┐        ┌──────▼──────┐       ┌──────▼──────┐
             │   SQLite    │        │  Base RPC   │       │ Local FS    │
             │  (WAL)      │        │  (Alchemy)  │       │ (Binary)    │
             └─────────────┘        └─────────────┘       └─────────────┘
```

The backend exposes four main endpoints and performs all payment validation synchronously inside the request handler that needs it.

## Payment & Delivery Flow

1. **Create Order** (`POST /api/orders`)
   - Client sends `wallet_address`.
   - Backend returns `order_id`, `recipient`, `token_contract`, `chain_id`, `amount_micros`, `amount_display`, and `sign_message` (`"aspera.dev order {id}"`).

2. **On-chain Payment**
   - Buyer sends the exact (or greater) USDC amount on Base from the declared wallet to the recipient address.

3. **Submit & Prove** (`POST /api/orders/{id}/submit-tx`)
   - Client submits `tx_hash` + EIP-191 signature of the `sign_message`.
   - Backend verifies:
     - Signature recovers to the order's `wallet_address`.
     - Transaction receipt exists on Base with ≥2 confirmations.
     - Receipt status is success.
     - A `Transfer` event exists from the payer to the recipient for ≥ the expected amount (decoded via `ethabi`).
   - On success a one-time `download_token` is minted.

4. **Download** (`GET /api/download?token=...&platform=linux|windows`)
   - `platform` omitted → bound file (`order.platform`); old `linux` orders still serve `linux`, `windows` orders serve `win.exe`. Explicit mismatch → `409 platform_mismatch`.
   - Token must exist, not be expired, and have remaining uses (< 3).
   - Backend atomically increments the counter and streams the chosen product with the correct `Content-Disposition`.

All state transitions (order created, tx submitted, signature verified, verification result, order paid, download served) are logged.

## Prerequisites

- Rust (stable toolchain, 2021 edition)
- SQLite (embedded; no external server required)
- A Base RPC endpoint (public `https://mainnet.base.org` works for low volume; Alchemy or similar recommended for production)

## Getting Started

### 1. Clone and prepare environment

```bash
git clone <repo>
cd aspera-backend
cp .env.example .env
```

### 2. Edit `.env`

```env
DATABASE_URL=sqlite:./aspera.db
RPC_URL=https://mainnet.base.org          # or your Alchemy/Base RPC
RECIPIENT_WALLET=0xYourPersonalWallet     # must be valid 0x address
BINARY_PATH_LINUX=./aspera-product-linux.tar.gz   # Linux AppImage+deb archive
BINARY_PATH=./aspera-product-linux.tar.gz         # legacy alias (same as LINUX)
BINARY_PATH_WINDOWS=./aspera-product-win.exe      # Windows NSIS installer
ALLOWED_ORIGIN_DEV=http://localhost:3000  # local Next.js (at least one CORS origin required)
# ALLOWED_ORIGIN_PROD=https://asperacoding.com
PORT=3001
```

### 3. Build and run

```bash
cargo build --release
./target/release/aspera-backend
```

For development:

```bash
cargo run
```

The server binds to `0.0.0.0:PORT` and logs startup at `info` level.

## Configuration

All configuration is loaded from the environment at startup. Missing required variables cause a clear error and immediate exit.

| Variable           | Required | Description                                                                              |
| ------------------ | -------- | ---------------------------------------------------------------------------------------- |
| `DATABASE_URL`     | Yes      | SQLite connection string (e.g. `sqlite:./aspera.db` or `sqlite:///var/aspera/aspera.db`) |
| `RPC_URL` / `RPC_URL_BASE` | Yes\*  | Base mainnet HTTP RPC endpoint (legacy `RPC_URL` enables Base only)                           |
| `RPC_URL_ETHEREUM` | No\*     | Ethereum RPC (when set, Ethereum rail is enabled)                                        |
| `RPC_URL_ARBITRUM` | No\*     | Arbitrum RPC (when set, Arbitrum rail is enabled)                                        |
| `RPC_URL_BNB`      | No\*     | BNB Chain RPC (when set, BNB rail is enabled)                                            |
| `USDC_*` / `USDT_*`| No       | Per-rail contract overrides (`USDC_BASE`, `USDT_BASE`, etc.); decimals stay pinned (KTD1/KTD6) |
| `ENABLE_RAIL_*`    | No       | `0`/`false`/`no`/`off` disables a rail even when its RPC is set                         |
| `RECIPIENT_WALLET` | Yes      | 0x-prefixed address that will receive USDC/USDT payments (validated at startup)      |
| `BINARY_PATH` / `BINARY_PATH_LINUX` | Yes\* | Linux product tarball (`platform=linux`, default) |
| `BINARY_PATH_WINDOWS` | No\* | Windows NSIS installer (`platform=windows`); 503 if unset |
| `ALLOWED_ORIGIN_DEV`  | One of\* | Local frontend origin for CORS (e.g. `http://localhost:3000`)                         |
| `ALLOWED_ORIGIN_PROD` | One of\* | Production frontend origin for CORS (e.g. `https://asperacoding.com`)                 |
| `PORT`             | No       | HTTP port (default: 3001)                                                                |

\*If a product path is missing or the file does not exist at startup, the server logs a warning but continues. That platform's downloads fail until the file is present.

\*At least one of `ALLOWED_ORIGIN_DEV` / `ALLOWED_ORIGIN_PROD` must be set or the process exits.

The payment amount is defined centrally in `src/chain.rs` (`EXPECTED_AMOUNT_MICROS` and `EXPECTED_AMOUNT_DISPLAY`). It is returned dynamically in the order creation response.

## API

All responses are JSON. Error responses use the envelope `{ "error": "...", "message": "..." }`.

### Health

```
GET /health
```

### Create Order

```
POST /api/orders
Content-Type: application/json

{ "wallet_address": "0x..." }
```

Returns 201 with:

```json
{
  "order_id": "...",
  "recipient": "0x...",
  "token_contract": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
  "chain_id": 8453,
  "amount_micros": 1000000,
  "amount_display": "1.00",
  "sign_message": "aspera.dev order ..."
}
```

### Submit Transaction + Signature

```
POST /api/orders/{order_id}/submit-tx
Content-Type: application/json

{
  "tx_hash": "0x...",
  "signature": "0x..."
}
```

- Returns 202 while pending.
- Returns 200 with download token once verified.
- Returns 422 on on-chain failure (with reason).
- Returns 409 if the tx_hash was already used.

### Poll Order Status

```
GET /api/orders/{order_id}
```

Returns current status and `download_token` (null unless paid).

### Download

```
GET /api/download?token=...&platform=linux
GET /api/download?token=...&platform=windows
```

Streams the Linux tarball or Windows installer (increments usage count atomically). Returns 410 when expired or attempts exhausted; 400 for unknown platform; 503 if Windows is not configured.

## Development

```bash
# Format
cargo fmt

# Lint
cargo clippy -- -D warnings

# Test
cargo test

# Run with local database
DATABASE_URL=sqlite:./dev.db cargo run
```

The project uses `tracing` for structured logs. Run with `RUST_LOG=info` (or `debug`) to see state transitions.

## Deployment

Production runs on a single EC2 instance (see the `aspera-infra` repo).

### What gets deployed how

| Change | How |
|---|---|
| Backend Rust code | Push to `main` — GitHub Actions deploys automatically |
| Product tarball (buyers download this) | **Not** deployed by CI — run `aspera-infra/deploy/deploy.sh` |

CI uploads only the `aspera-backend` binary. If you release a new desktop app
build, you must run `./deploy/deploy.sh` or customers get the old tarball.
See `aspera-infra/DEPLOY.md` for the full guide. Terminal cheatsheet:
`aspera-infra/GITHUB.md` (`gh run list`, `gh run watch`, …).

### Production checklist

- Run behind Caddy with automatic HTTPS (not set up yet).
- Store `aspera.db` on a volume that is regularly backed up.
- Set `ALLOWED_ORIGIN_PROD` (and optionally `ALLOWED_ORIGIN_DEV`) to exact frontend origins.
- Provide a reliable Base RPC endpoint (Alchemy recommended).

See `.env.example` for required environment variables.

## Security Notes

- Payments are verified directly on-chain (receipt status + `Transfer` log) rather than trusting transaction input.
- Every submission requires a valid wallet signature over a per-order message.
- Download tokens are one-time-use (capped) and time-bound.
- CORS is strictly origin-locked in production.
- No user data beyond the on-chain wallet address and order metadata is stored.

## License

Private. All rights reserved.
