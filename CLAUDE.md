# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

A Rust/actix-web backend that verifies on-chain USDC/USDT payments (Base, Ethereum, Arbitrum, BNB Chain, plus an optional Tron rail) and issues short-lived, capped-use download tokens for the Aspera desktop app. No indexer/webhook — every payment is verified synchronously in the request handler by calling the chain's RPC directly and decoding the ERC-20 `Transfer` log (or, for Tron, confirming the log is solidified).

Read `README.md` for the full API contract (request/response shapes, status codes, env vars) — it is kept in sync with the code and is the source of truth for behavior. This file is about orientation, not endpoint specs.

## Commands

```bash
cargo build --release        # production build (LTO enabled, see Cargo.toml)
cargo run                    # dev run, binds 0.0.0.0:$PORT (default 3001)
cargo fmt -- --check         # CI formatting gate
cargo clippy -- -D warnings  # CI lint gate — warnings fail CI
cargo test                   # unit tests; verifier/tron_verify tests use wiremock to mock RPC responses
cargo test <name>            # run a single test by name/substring
```

CI (`.github/workflows/*.yml`) runs fmt check, clippy (deny warnings), build, and test on every push/PR to `main`/`develop`, then on push to `main` builds a release binary and ships it to the EC2 host via S3 + SSM. **CI only deploys the Rust binary** — the product tarball/installer buyers download is a separate manual step (`aspera-infra/deploy/deploy.sh`); don't assume shipping backend code updates what customers download.

There is no separate lint/format config beyond rustfmt/clippy defaults.

## Architecture

Entry point `src/main.rs` is intentionally a thin bootstrap: load config → init DB → build `AppState` → hand off to `server::run`. All business logic lives in feature modules. Module responsibilities:

- `config.rs` — reads env vars at startup, builds the `rails: HashMap<u64, Rail>` (one entry per enabled EVM chain) and an optional `TronRail`. Missing required vars or an invalid recipient address cause a fail-fast exit before the server binds. Per-rail RPC/contract overrides and disable flags are resolved here (`ENABLE_RAIL_*`, `USDC_*`/`USDT_*`).
- `chain.rs` — `Rail` / `RailDef` / `AcceptedToken`: the static definition of each EVM chain (chain id, RPC, accepted USDC/USDT contracts + decimals, expected raw payment amount). This is where the $50 price point (`EXPECTED_AMOUNT_MICROS`/`EXPECTED_AMOUNT_DISPLAY`) lives.
- `tron.rs` — Tron-specific constants and address handling: Base58Check `T…` address encode/decode/checksum, the pinned official USDT contract (hex + Tron form), and the Tron chain id sentinel (`728126428`). Tron is deliberately **not** part of the `rails` map — it's a separate `Option<TronRail>` slot on `AppState` (see `AppState::tron_rail_for_chain` in `main.rs`) because its address format, signing scheme, and finality model all differ from EVM.
- `signature.rs` — recovers a signer address from a message + signature. EVM orders use EIP-191 `personal_sign`; Tron orders require TIP-191 **V2** `signMessageV2` (`\x19TRON Signed Message:\n` + len + message) — V1 or plain EIP-191 signatures on a Tron order must fail verification.
- `verifier.rs` — EVM payment verification: two RPC calls (`eth_getTransactionReceipt` + current block for confirmation depth), decodes the `Transfer` event log, checks payer/recipient/amount/token against the `Rail`. Confirmation model is **head depth** (N confirmations).
- `tron_verify.rs` — Tron payment verification. Different finality model than EVM: a payment only counts once the tx is **solidified** (`tx_block <= finalized`, checked via `eth_getBlockByNumber("finalized")` or the walletsolidity endpoint), not head confirmations. Two verification paths exist (`verify_tron_tx` and `verify_tron_tx_walletsolidity`) — check which one `orders.rs` calls before assuming the confirmation source.
- `orders.rs` — the HTTP handlers (`create_order`, `submit_tx`, `get_order`, `list_rails`) and all order-lifecycle logic (status transitions, signature checks, rail dispatch). This is the biggest file (~1350 lines) and the one most likely to need touching for new rails or payment logic. Handlers branch on whether `chain_id` is the Tron sentinel vs an EVM rail id, then call into `verifier.rs` or `tron_verify.rs` accordingly.
- `download.rs` — serves the product binary. Enforces one-time-use token semantics (expiry + capped attempt count) and increments the usage counter atomically with the file stream to avoid race conditions/over-delivery. Handles platform selection (`linux`/`windows`) and backward-compat for orders created before the platform field existed.
- `db.rs` — SQLite pool init (WAL mode) and migration runner.
- `server.rs` — actix `HttpServer` construction and route registration only; CORS origin lockdown happens here (locked to `ALLOWED_ORIGIN_DEV`/`ALLOWED_ORIGIN_PROD`). The server binds to `127.0.0.1` only — Caddy/nginx on the same host is expected to terminate TLS and reverse-proxy in.

### Adding a new rail

The `kind` (`evm` vs `tron`) / `address_format` / `signing` fields on rail responses exist so frontends can branch on rail _shape_ rather than chain id. If you add a chain that follows the EVM shape (hex address, EIP-191 signing, head-confirmation finality), it likely just needs a new `RailDef` in `chain.rs` plus env plumbing in `config.rs`. If you add a chain with a different address format, signing scheme, or finality model (like Tron), follow the Tron pattern: a separate slot on `AppState` rather than forcing it into the EVM `rails` map, since `Rail`'s shape assumes EVM addressing/signing.

### Database

SQLite with WAL, migrations in `migrations/*.sql` run automatically at startup (`sqlx::migrate!`). Add new migrations as new numbered files — don't edit already-applied ones. `aspera.db` in the repo root is a local dev database (gitignored working files `.db-shm`/`.db-wal` accompany it).

### Config-driven behavior worth knowing

- Rails are enabled purely by env var presence (`RPC_URL_*` + recipient set) and can be individually disabled via `ENABLE_RAIL_*=0`. A rail disabled _after_ an order was created against it must surface as `503 rail_unavailable` (create/submit) or transition the order to `failed` (poll during `submitted`) — not hang forever.
- Contract addresses for USDC/USDT per chain are pinned constants with optional env overrides; decimals are never overridable (always pinned to the real token's decimals).

### Testing conventions

Tests are inline `#[cfg(test)] mod tests` blocks per file (see `chain.rs`, `verifier.rs`, `tron_verify.rs`). RPC-dependent tests use `wiremock` to stub JSON-RPC responses rather than hitting real networks.
