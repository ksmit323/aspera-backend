# aspera-backend

Rust/actix-web service that verifies on-chain USDC/USDT payments and issues capped download tokens for the Aspera desktop app. Stack and versions: `Cargo.toml`. API and env: `README.md`.

## Verify

```bash
make check          # cargo fmt --check, clippy -D warnings, cargo test (see Makefile)
cargo test <name>   # one test (verifier/tron_verify use wiremock, not live RPC)
cargo run           # binds 127.0.0.1:$PORT (default 3001); cp .env.example .env first
```

CI (`.github/workflows/ci.yml`) also `cargo build --release` and `cargo test --release`. It ships the Rust binary only, never product tarballs/installers.

## Hard rules

- MUST NOT lowercase Tron `T…` addresses (Base58Check is case-sensitive). EVM `0x` addresses are lowercased.
- MUST NOT accept EIP-191 for a Tron order, or TIP-191 for an EVM order (`signature.rs`: `recover_signer` vs `recover_tron_signer`).
- MUST NOT insert Tron into `AppState.rails` / `RAIL_DEFS`. Lookup with `tron_rail_for_chain`, not `rail()`.
- MUST NOT override token decimals via env; `USDC_*` / `USDT_*` / `USDT_TRON` may change the contract only.
- MUST NOT increment `download_count` on client, config, or IO errors (`download.rs` opens the file before the atomic UPDATE).
- `Config::from_env` fail-fasts with `process::exit`. Tests use the `Result` helpers in `config.rs`, not env mutation.

## Where to look

- `ARCHITECTURE.md` — module map and illegal edges
- `README.md` — endpoints, env vars, payment flow
- `.env.example` — required vs optional config
- `docs/plans/` — feature plans
