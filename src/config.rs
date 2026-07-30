//! Application configuration loaded from the environment.
//!
//! All required variables are validated at startup (with clear error messages and
//! process exit on fatal misconfiguration). This centralizes what used to be
//! scattered logic in main.rs.

use std::env;
use std::path::PathBuf;
use std::time::Duration;

use alloy_primitives::Address;
use reqwest::Client;
use tracing::warn;

use crate::orders;

/// Configuration loaded from environment at startup.
///
/// Centralizes parsing of all environment variables, construction of the shared
/// `reqwest::Client` (with timeout), address parsing, and `PathBuf` handling for
/// the downloadable binary.
#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub port: u16,
    pub recipient: String,
    pub recipient_address: Address,
    pub rpc_url: String,
    pub http_client: Client,
    pub binary_path: PathBuf,
    /// Allowed CORS origins, parsed from `ALLOWED_ORIGIN_PROD` and `ALLOWED_ORIGIN_DEV`.
    /// At least one origin must be configured; production deployments set both.
    pub allowed_origins: Vec<String>,
}

impl Config {
    /// Loads and validates configuration from the process environment.
    ///
    /// - `DATABASE_URL`, `RPC_URL`, `RECIPIENT_WALLET`, `BINARY_PATH` are effectively required.
    /// - `RECIPIENT_WALLET` must pass `orders::validate_wallet_address`.
    /// - Fatal problems cause `eprintln!` + `std::process::exit(1)` (classic for bootstrap).
    /// - Non-fatal problems (missing optional `BINARY_PATH` or file not present) only warn.
    ///
    /// The returned `http_client` has a 10s timeout to avoid pinning actix workers.
    pub fn from_env() -> Self {
        let port = env::var("PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(3001);

        let database_url =
            env::var("DATABASE_URL").unwrap_or_else(|_| String::from("sqlite:./aspera.db"));

        let recipient = match env::var("RECIPIENT_WALLET") {
            Ok(w) if orders::validate_wallet_address(&w) => w.to_lowercase(),
            _ => {
                eprintln!("RECIPIENT_WALLET env var is required and must be a valid 0x-prefixed 40-hex address");
                std::process::exit(1);
            }
        };

        // Pre-parse once. The string form is still needed for JSON responses and logs.
        let recipient_address: Address = recipient
            .parse()
            .expect("RECIPIENT_WALLET was validated as a well-formed address at startup");

        let rpc_url = match env::var("RPC_URL") {
            Ok(u) if !u.trim().is_empty() => u,
            _ => {
                eprintln!("RPC_URL env var is required (Base mainnet RPC, e.g. https://mainnet.base.org or Alchemy)");
                std::process::exit(1);
            }
        };

        // One Client for the process (holds connection pool, DNS, etc.). Clone is cheap and shares it.
        // Timeout prevents a slow/hung RPC from pinning an actix worker indefinitely.
        let http_client = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("failed to build reqwest client");

        let binary_path: PathBuf = env::var("BINARY_PATH")
            .unwrap_or_else(|_| {
                warn!("BINARY_PATH env var not set; download endpoint will fail until configured");
                "./aspera-linux-x64.tar.gz".to_string()
            })
            .into();
        if !binary_path.exists() {
            warn!(
                "BINARY_PATH file does not exist at startup: {}",
                binary_path.display()
            );
        }

        // Multi-origin CORS. Production deployment sets ALLOWED_ORIGIN_PROD; dev sets
        // ALLOWED_ORIGIN_DEV. Both default to empty with a warning so missing config is
        // visible. The actix-cors .allowed_origin() call requires the literal origin
        // (e.g. "https://asperacoding.com"), not a regex.
        let mut allowed_origins: Vec<String> = Vec::new();
        match env::var("ALLOWED_ORIGIN_PROD") {
            Ok(v) if !v.trim().is_empty() => allowed_origins.push(v),
            _ => warn!("ALLOWED_ORIGIN_PROD not set; production CORS requests will be rejected"),
        }
        match env::var("ALLOWED_ORIGIN_DEV") {
            Ok(v) if !v.trim().is_empty() => allowed_origins.push(v),
            _ => warn!("ALLOWED_ORIGIN_DEV not set; localhost dev CORS requests will be rejected"),
        }
        if allowed_origins.is_empty() {
            eprintln!("No CORS origins configured (set ALLOWED_ORIGIN_PROD and/or ALLOWED_ORIGIN_DEV); exiting");
            std::process::exit(1);
        }

        Self {
            database_url,
            port,
            recipient,
            recipient_address,
            rpc_url,
            http_client,
            binary_path,
            allowed_origins,
        }
    }
}
