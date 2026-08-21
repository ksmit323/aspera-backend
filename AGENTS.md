# AGENTS.md

Agents read this file as project rules when it runs in this directory.

## Project

**aspera-backend** — Production Rust backend for one-time USDC/USDT payments for the Aspera desktop app. Buyers pay exactly 50 USD of an official stable on-chain, prove wallet ownership via signature, and receive a short-lived single-use download token.

- Stack: Rust (2021 edition), Actix-web 4, SQLite (sqlx + WAL), reqwest, alloy-primitives, ethabi, k256, bs58/sha2 (Tron Base58Check)
- No background indexer: verification is synchronous inside the request handler (2 RPC calls).

## Build & Check Commands

```bash
cargo build                 # debug build
cargo build --release       # release (LTO, opt-level 3)
cargo test                  # run unit tests (wiremock for verifier)
cargo test --release        # CI mode
cargo fmt -- --check        # must pass in CI
cargo clippy -- -D warnings # must pass in CI (no warnings)
```

CI (`.github/workflows/ci.yml`): fmt check → clippy `-D warnings` → build --release → test --release. Deploy job runs only on `push` to `main` (build → S3 → SSM to EC2).

## Project Layout

```
src/
  main.rs         # minimal bootstrap: tracing + Config::from_env + db init + AppState
  config.rs       # env → Config/Rails/TronRail (fail-fast validation, try_build_tron_rail)
  chain.rs        # RailDef / Rail / AcceptedToken, RAIL_DEFS, constants (TRANSFER_TOPIC, 50_000_000 micros, etc.)
  orders.rs       # POST /api/orders, POST /api/orders/{id}/submit-tx, GET /api/orders/{id}
  verifier.rs     # EVM verification: eth_getTransactionReceipt + eth_blockNumber, Transfer log scanning
  signature.rs    # EIP-191 personal_sign + TIP-191 V2 Tron recovery (k256, never mix the two)
  tron.rs         # Tron address helpers: T… Base58Check ↔ 20-byte, chain id 728126428, USDT pin
  tron_verify.rs  # Tron solidified verification: receipt + eth_getBlockByNumber("finalized")
  download.rs     # GET /api/download?token=&platform= (atomic counter, 3 uses, 24h expiry)
  server.rs       # Actix App + CORS setup
  db.rs           # SQLite pool init (WAL, busy timeout)
migrations/       # sqlx migrations
docs/             # docs/ + docs/plans/
```

## Setup

```bash
cp .env.example .env   # then edit required vars
cargo run              # listens on PORT (default 3001)
```

Health: `GET /health` → `200 ok`.

## Environment Variables

Required (process exits if missing/invalid):

- `RECIPIENT_WALLET` — EVM `0x` recipient (40 hex, lowercased at startup)
- `RPC_URL` or `RPC_URL_BASE` — Base RPC (at least Base must be enabled; `RPC_URL` is the legacy Base alias)
- `DATABASE_URL` — default `sqlite:./aspera.db`
- At least one of `ALLOWED_ORIGIN_PROD` / `ALLOWED_ORIGIN_DEV` (CORS)

Per-rail EVM (optional, enables additional chains):

- `RPC_URL_ETHEREUM`, `RPC_URL_ARBITRUM`, `RPC_URL_BNB`
- `USDC_*` / `USDT_*` overrides per rail (e.g. `USDC_BNB`, `USDT_BASE`); decimals stay pinned per `RAIL_DEFS`
- `ENABLE_RAIL_<NAME>=0|false|no|off` disables a rail even when RPC is set

Tron rail (optional, independent slot — not in `RAIL_DEFS`, chain `728126428`):

- `RPC_URL_TRON` + `RECIPIENT_WALLET_TRON` (checksum-valid `T…`, never lowercased) — both required to enable; missing either omits Tron (→ `unsupported_chain` for 728126428)
- `USDT_TRON` — optional `T…` override (decimals stay 6); invalid `T…` with RPC set is fail-fast
- `ENABLE_RAIL_TRON=0|false|no|off` disables even when RPC set
- `TRON_PRO_API_KEY` — sent as `TRON-PRO-API-KEY` header

Product binaries:

- `BINARY_PATH_LINUX` (preferred) or `BINARY_PATH` (legacy alias) → Linux tarball
- `BINARY_PATH_WINDOWS` → Windows installer (if unset, `platform=windows` returns 503)
- `PORT` — default `3001`

## Payment Rails

Product price is always `50_000_000` micros (50.00 USD, 6-decimal accounting). Per-token raw amount = `token_raw_to_product_micros` inversion based on token decimals.

| Chain    | chain_id  | contracts (defaults)                                 | decimals | min_conf   | rpc env                    |
| -------- | --------- | ---------------------------------------------------- | -------- | ---------- | -------------------------- |
| Base     | 8453      | USDC `0x8335…2913`, USDT `0xfde4…9bb2`               | 6        | 2          | `RPC_URL` / `RPC_URL_BASE` |
| Ethereum | 1         | USDC `0xa0b8…eb48`, USDT `0xdac1…ec7`                | 6        | 2          | `RPC_URL_ETHEREUM`         |
| Arbitrum | 42161     | USDC `0xaf88…5831`, USDT `0xfd08…cbb9`               | 6        | 2          | `RPC_URL_ARBITRUM`         |
| BNB      | 56        | USDC `0x8ac7…580d`, USDT `0x55d3…7955` (Binance-peg) | 18       | 3          | `RPC_URL_BNB`              |
| Tron     | 728126428 | USDT `TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t` only       | 6        | solidified | `RPC_URL_TRON`             |

Each rail advertises `kind` (`evm` vs `tron`), `address_format` (`hex` vs `t_base58`), `signing` (`eip191` vs `tip191`), and `tokens[]` with `symbol`/`contract`/`decimals`/`expected_token_raw`. Frontend branches on `kind`, not chain id.

- EVM rails accept **both** USDC and USDT (any one Transfer log qualifying pays).
- Tron rail is **USDT-only** and requires **solidified** finality (`tx_block <= finalized`), not head confirmations.
- BNB USDC/USDT use 18 decimals → `50e18` raw for $50.

## API

- `POST /api/orders` — body `{ wallet_address, chain_id?, platform? }`. Returns `{ order_id, recipient, token_contract, chain_id, amount_micros, amount_display, sign_message: "aspera.dev order {id}", kind, address_format, signing, tokens }`. `chain_id` defaults to Base; Tron address validated as `T…` when `chain_id=728126428`.
- `POST /api/orders/{id}/submit-tx` — body `{ tx_hash, signature }`. Verifies signature (EIP-191 for EVM, TIP-191 V2 for Tron), then on-chain logs + confirmations/finality. Idempotent CAS on `tx_hash`/`status`. Returns `{ download_token }` on success.
- `GET /api/orders/{id}` — polling; re-verifies while `submitted`.
- `GET /api/download?token=...&platform=linux|windows` — `platform` omitted → `order.platform` (old `linux` orders serve `linux`). Mismatch → `409 platform_mismatch`. Token: max 3 starts, 24h expiry, counter incremented atomically.
- `GET /api/rails` — list enabled rails (for frontend).
- `GET /health` — liveness.

## Verification Details

- **EVM** (`verifier.rs`): `eth_getTransactionReceipt` + `eth_blockNumber`. Checks: receipt exists, status=success, chain id matches rail, confirmations ≥ `min_confirmations`, then scans **every** log — a log qualifies only if `topic0 == TRANSFER_TOPIC`, 3 topics, contract ∈ accepted set, `from == order wallet`, `to == recipient`, `value ≥ expected_token_raw(decimals)`. Any one qualifying log → `Ok`; per-log failures are skipped.
- **Tron** (`tron_verify.rs`): `eth_getTransactionReceipt` + `eth_getBlockByNumber("finalized")`. Same log scan but against `TRON_USDT_T_ADDR` (or override), decoded via `ethabi` from Tron JSON-RPC receipt logs; pays only if `tx_block <= finalized`.
- **Signatures** (`signature.rs`): EVM = `keccak256("\x19Ethereum Signed Message:\n"||len||msg)`, Tron = `keccak256("\x19TRON Signed Message:\n"||len||msg)` (V2, `signMessageV2`). Both use `k256` recovery over `r||s||v` (v 0/1 or 27/28). The two paths are intentionally separate — EIP-191 never satisfies a Tron order.

## Coding Conventions

See `/home/ken/coding/aspera/CODING_STYLE.md` (root of the aspera monorepo):

- Simplicity over abstraction: no premature traits/generics/indirection; if used once, keep it concrete.
- Minimal diffs: only change lines directly related to the task; do not refactor unrelated code.
- Idiomatic Rust: explicit data flow, small modules, standard library first.
- Comments explain _why_, not _what_; no restatement of code.
- Final check: can it be simpler? Is every new type/fn justified? Would a senior Rust engineer find it immediate?
- **Do not `git commit` unless the user explicitly says so** (this repo's rule).

Additional project norms:

- `RECIPIENT_WALLET` / EVM contracts are lowercased; Tron `T…` addresses are **never** lowercased (checksum).
- `alloy-primitives::Address` is the canonical EVM address type (pre-parsed at startup into `AppState::recipient_address`).
- Use `AppState::rail(chain_id)` for EVM and `tron_rail_for_chain` / `tron_rail()` for Tron — do not manually inspect `rails` for Tron.
- `Config::from_env` and `try_build_tron_rail` are fail-fast (`process::exit(1)` on invalid pin/recipient when rail is enabled); `try_build_tron_rail` is the pure/testable helper.

## Testing

- `config::tests` covers Tron slot enable/disable, override, and invalid-address fail-fast without touching env or exiting.
- Verifier tests use `wiremock` to mock RPC; keep that pattern for new verifier changes.
- Keep `cargo fmt` and `cargo clippy -- -D warnings` green.

## Gotchas

- Base (8453) is required — at least `RPC_URL` or `RPC_URL_BASE` must be set or the process exits.
- An enabled EVM rail without a valid USDT pin is fatal (same as missing USDC).
- Tron enablement needs both `RPC_URL_TRON` and `RECIPIENT_WALLET_TRON`; missing either silently disables Tron.
- Download tokens are single-use per _delivery_, 3 attempts total; counter increment and file streaming are atomic.
- Product binaries are served from local FS (`BINARY_PATH_*`); missing files warn at startup but fail at request time.
