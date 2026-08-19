# Aspera Backend

A production-grade Rust backend service that enables secure, on-demand USDC/USDT payments on Base, Ethereum, Arbitrum, and BNB Chain — plus an optional **Tron** rail with official Tether USDT (`TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t`, `T…` Base58Check, TIP-191 `signMessageV2`) — for one-time purchases of the Aspera desktop application.

Buyers create an order, send official USDC or official USDT directly on-chain to a recipient wallet, prove control of the sending address via an EIP-191 signature (Tron orders use TIP-191 `signMessageV2` to a `T…` address and a separately configured Tron recipient), and receive a short-lived, limited-use download token. The service performs real-time on-chain verification without relying on background indexers or third-party payment processors. Each enabled EVM rail (Base, Ethereum, Arbitrum, BNB Chain) accepts both official stables as an accepted set (50 whole tokens of either asset pays the $50 order); the optional Tron rail is USDT-only (50 official USDT, 6 decimals, `50_000_000` raw) and pays only when the Transfer is **solidified** (`eth_getTransactionReceipt` + `eth_getBlockByNumber("finalized")`, `tx_block <= finalized`), not head confirmations. The backend advertises each rail with `kind` / `address_format` / `signing` so frontends branch on `kind` (`evm` vs `tron`) not chain id, and each rail's `tokens` lists the official contracts with decimals and the $50 raw amount. The existing USDC create/rails fields remain backward compatible.

## Features

- **Direct on-chain verification** — No indexer or webhook dependency. Buyers submit a transaction hash and signature; the backend verifies the payment in real time using two RPC calls and ERC-20 `Transfer` log decoding. Tron uses `eth_getTransactionReceipt` + `eth_getBlockByNumber("finalized")` (solidified) instead of head confirmations.
- **Front-run protection** — Every payment submission requires a valid EIP-191 `personal_sign` over a unique message containing the order ID. Tron orders require TIP-191 V2 (`signMessageV2`, `\\x19TRON Signed Message:\\n`) recovered to a `T…` Base58Check address — EIP-191 does not satisfy a Tron order.
- **Tron rail (optional)** — Official Tether USDT on Tron (`TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t`, 6 decimals, `T…` addresses, separate Tron recipient, USDT-only `tokens`, `kind=tron` / `address_format=t_base58` / `signing=tip191`).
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
# Tron (optional — enable only when RPC + T… recipient are set; USDT-only, solidified)
# RPC_URL_TRON=https://api.trongrid.io/jsonrpc
# RECIPIENT_WALLET_TRON=TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t  # checksum-valid T… (never lowercased)
# ENABLE_RAIL_TRON=1   # set 0|false|no|off to disable even when RPC is set
# USDT_TRON=TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t  # optional override, must be T… (decimals stay 6)
# TRON_PRO_API_KEY=your-tron-api-key  # optional, sent as TRON-PRO-API-KEY header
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
| `RPC_URL_TRON`     | No\*     | Tron JSON-RPC endpoint (`https://api.trongrid.io/jsonrpc`) — when set with `RECIPIENT_WALLET_TRON`, Tron rail is enabled (USDT-only, solidified, KTD5) |
| `USDC_*` / `USDT_*`| No       | Per-rail contract overrides (`USDC_BASE`, `USDT_BASE`, etc.); decimals stay pinned (KTD1/KTD6) |
| `ENABLE_RAIL_*`    | No       | `0`/`false`/`no`/`off` disables a rail even when its RPC is set                         |
| `RECIPIENT_WALLET` | Yes      | 0x-prefixed address that will receive USDC/USDT payments (validated at startup)      |
| `RECIPIENT_WALLET_TRON` | No\*  | `T…` Base58Check address that will receive official Tron USDT (`TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t`, 6 decimals) — checksum-valid, never lowercased; fail-fast if invalid when `RPC_URL_TRON` is set |
| `ENABLE_RAIL_TRON` | No       | `0`/`false`/`no`/`off` disables Tron even when its RPC is set                           |
| `USDT_TRON`        | No       | Optional override for official Tron USDT contract — must be checksum-valid `T…` (decimals stay 6) |
| `TRON_PRO_API_KEY` | No       | Optional `TRON-PRO-API-KEY` header sent on Tron RPC (KTD5)                               |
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

{ "wallet_address": "0x...", "chain_id": 8453 }
# Tron: { "wallet_address": "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t", "chain_id": 728126428 }
```

Returns 201 with (EVM example):

```json
{
  "order_id": "...",
  "recipient": "0x...",
  "token_contract": "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913",
  "chain_id": 8453,
  "amount_micros": 50000000,
  "amount_raw": "50000000",
  "decimals": 6,
  "amount_display": "50.00",
  "sign_message": "aspera order ...",
  "platform": "linux",
  "tokens": [{ "symbol": "USDC", "contract": "0x833...", "decimals": 6, "amount_raw": "50000000" }],
  "kind": "evm",
  "address_format": "evm_hex",
  "signing": "eip191"
}
```

Tron create (chain `728126428`) validates a checksum-valid `T…` address (never lowercased; `0x` is `400 invalid_wallet_address`), returns the Tron recipient and official USDT only (`T…`, 6 decimals, `50000000` raw) with no USDC projection:

```json
{
  "order_id": "...",
  "recipient": "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t",
  "token_contract": "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t",
  "chain_id": 728126428,
  "amount_micros": 50000000,
  "amount_raw": "50000000",
  "decimals": 6,
  "amount_display": "50.00",
  "sign_message": "aspera order ...",
  "platform": "linux",
  "tokens": [{ "symbol": "USDT", "contract": "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t", "decimals": 6, "amount_raw": "50000000" }],
  "kind": "tron",
  "address_format": "t_base58",
  "signing": "tip191"
}
```

`GET /api/rails` lists every enabled rail with `kind` / `address_format` / `signing` and `tokens` (Tron is USDT-only `T…`, appended last when enabled; disabled Tron omits it and `728126428` is `unsupported_chain`). Clients should branch on `kind` (`evm` vs `tron`) not chain id.

### Submit Transaction + Signature

```
POST /api/orders/{order_id}/submit-tx
Content-Type: application/json

{
  "tx_hash": "0x...",
  "signature": "0x..."
}
```

- `signature` is EIP-191 `personal_sign` of `aspera order {id}` for EVM orders; for Tron orders it must be TIP-191 V2 `signMessageV2` (`\x19TRON Signed Message:\n` + len + message) recovered to the order's `T…` — EIP-191 or V1 `\n32` fails as `401 invalid_signature` / `signature_mismatch` (AE6).
- Returns 202 while pending (`confirmations` / `confirmations_required`: EVM uses head depth, Tron uses `0/1` until `tx_block <= finalized` then success/fail).
- Returns 200 with download token once verified (Tron `paid_token_symbol=USDT`, `paid_token_contract` as `T…`).
- Returns 422 on on-chain failure (with reason) — unofficial ticker, underpay (49), wrong payer/recipient, reverted, or Tron native TRX with no Transfer all fail.
- Returns 409 if the tx_hash was already used (UNIQUE).
- Returns 401 for signature mismatch / bad `v`, 400 for stale status, 503 `rail_unavailable` if the order's rail is disabled after create.

### Poll Order Status

```
GET /api/orders/{order_id}
```

Returns current status and `download_token` (null unless paid). While `submitted`, polling re-verifies on the order's rail: EVM re-checks head confirmations, Tron re-checks `tx_block <= finalized` (pending `0/1` until solidified, then `1/1` or terminal `failed`). A disabled rail after submit transitions the order to `failed` (not forever `submitted`).

### List Rails

```
GET /api/rails
```

Returns `{ rails: [ { chain_id, name, tokens, kind, address_format, signing } ] }` — EVM rails are `kind=evm` (`evm_hex` / `eip191`), Tron is `kind=tron` (`t_base58` / `tip191`) with USDT-only `T…` tokens, appended last. Missing `RPC_URL_TRON` or `RECIPIENT_WALLET_TRON` omits Tron; `ENABLE_RAIL_TRON=0` disables it.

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
