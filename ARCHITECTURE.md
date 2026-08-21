# Architecture

## Problem

Sell the Aspera desktop app by verifying a $50 official-stable Transfer on an enabled rail, then issuing a short-lived, limited-use download token. There is no indexer or webhook: the submit/poll handlers call RPC and decode logs in-process.

## Codemap

- `src/main.rs` — thin bootstrap; `AppState` holds `rails: HashMap<u64, Rail>` and a separate `tron_rail: Option<TronRail>`.
- `src/config.rs` — `Config::from_env` (fail-fast), `load_rails`, `try_load_tron_rail` / `try_build_tron_rail`.
- `src/chain.rs` — EVM `RAIL_DEFS`, `Rail` / `RailDef` / `AcceptedToken`, `EXPECTED_AMOUNT_MICROS` (50.00 USD, 6-decimal accounting).
- `src/tron.rs` — `TronRail`, `TRON_CHAIN_ID` (728126428), `T…` Base58Check codec. Intentionally not a `RAIL_DEFS` row.
- `src/signature.rs` — `recover_signer` (EIP-191) vs `recover_tron_signer` (TIP-191 V2).
- `src/verifier.rs` — EVM: `eth_getTransactionReceipt` + head `eth_blockNumber` confirmations.
- `src/tron_verify.rs` — Tron: receipt + `eth_getBlockByNumber("finalized")`; credit only when `tx_block <= finalized`.
- `src/orders.rs` — `POST /api/orders`, `POST /api/orders/{id}/submit-tx`, `GET /api/orders/{id}`, `GET /api/rails`. Branches on Tron vs EVM.
- `src/download.rs` — `GET /api/download`; atomic claim of download starts (max 3, 24h).
- `src/server.rs` — actix `HttpServer`, origin-locked CORS, bind `127.0.0.1`.
- `src/db.rs` + `migrations/` — SQLite WAL; sqlx migrations run at startup.

## Invariants

- Tron MUST NOT live in `AppState.rails` or `RAIL_DEFS`. It is a separate optional slot. Handlers MUST use `AppState::tron_rail_for_chain` / `has_rail_for_chain`, not `rail()` for 728126428.
- EIP-191 MUST NOT satisfy a Tron order; TIP-191 V2 (`signMessageV2`) MUST NOT satisfy an EVM order. The recover paths in `signature.rs` stay separate.
- Product identity for Tron is checksum-valid `T…` and MUST NOT be lowercased. Hex / 20-byte form is RPC-internal (drop `0x41`).
- Token decimals are pinned on `RailDef` / `TronRail`. Env may override a contract address, never decimals. Price is always `EXPECTED_AMOUNT_MICROS`; raw token amount is derived per decimals (BNB stables are 18).
- Base (8453) is required to boot (`RPC_URL` or `RPC_URL_BASE`). Tron enables only with both `RPC_URL_TRON` and checksum-valid `RECIPIENT_WALLET_TRON`; missing either omits the slot (`unsupported_chain`), invalid `T…` is fail-fast.
- EVM rails accept USDC or USDT (any one qualifying Transfer pays). Tron is USDT-only and uses solidified finality, not head depth.
- `HttpServer` binds `127.0.0.1` only (`server.rs`). Do not bind `0.0.0.0`; Caddy/nginx on the host terminates TLS.
- A disabled-after-create rail is `503 rail_unavailable` (create/submit) or `failed` on poll — it MUST NOT hang.
- Download MUST NOT burn an attempt on 4xx/config/IO: open the product file, then atomic `UPDATE` with `download_count < 3`.

## Cross-cutting

- Persistence: SQLite via sqlx (`DATABASE_URL`), WAL in `db.rs`. Do not edit already-applied files in `migrations/`.
- Auth for pay: EIP-191 / TIP-191 over `aspera.dev order {id}` (`orders.rs`). CORS locked to `ALLOWED_ORIGIN_DEV` / `ALLOWED_ORIGIN_PROD`.
- Delivery: local files from `BINARY_PATH_LINUX` / `BINARY_PATH` and optional `BINARY_PATH_WINDOWS`. Missing files warn at boot and 503 at request time. Deploy of this crate does not ship those files.
