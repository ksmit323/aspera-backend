//! Aspera backend entry point (actix-web).
//!
//! This file is intentionally kept as a minimal bootstrap:
//! - Initialize tracing and dotenv
//! - Load configuration (see `config` module)
//! - Initialize DB
//! - Assemble AppState
//! - Hand off to the server runner
//!
//! All business logic lives in the feature modules (orders, download, verifier, etc.).

mod chain;
mod config;
mod db;
mod download;
mod orders;
mod server;
mod signature;
mod tron;
mod tron_verify;
mod verifier;

use alloy_primitives::Address;
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::PathBuf;
use tracing::info;

use crate::chain::Rail;
use crate::tron::TronRail;

/// Shared application state passed to all request handlers via `web::Data`.
///
/// Constructed once at startup in `main`. Handlers access the DB pool,
/// recipient details (for verification), per-rail RPC, and binary path.
#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) db: SqlitePool,
    pub(crate) recipient: String,
    pub(crate) recipient_address: Address, // pre-parsed at startup; read by submit-tx/get_order handlers (orders.rs)
    pub(crate) rails: HashMap<u64, Rail>,
    /// Optional Tron rail — separate slot, not in `rails` (KTD1, KTD5).
    pub(crate) tron_rail: Option<TronRail>,
    pub(crate) http_client: reqwest::Client, // single pooled client; read by submit-tx/get_order (orders.rs)
    /// Linux product tarball (BINARY_PATH_LINUX or BINARY_PATH).
    pub(crate) binary_path_linux: PathBuf,
    /// Windows NSIS installer (BINARY_PATH_WINDOWS); None if not configured.
    pub(crate) binary_path_windows: Option<PathBuf>,
    pub(crate) allowed_origins: Vec<String>, // from ALLOWED_ORIGIN_PROD + ALLOWED_ORIGIN_DEV env; used for CORS lockdown in server.rs
}

impl AppState {
    pub(crate) fn rail(&self, chain_id: u64) -> Option<&Rail> {
        self.rails.get(&chain_id)
    }

    /// Tron slot accessor (KTD1).
    #[allow(dead_code)]
    pub(crate) fn tron_rail(&self) -> Option<&TronRail> {
        self.tron_rail.as_ref()
    }

    /// Whether `chain_id` is the Tron chain (728126428) — helper for current and future rail branching.
    #[allow(dead_code)]
    pub(crate) fn is_tron_chain(chain_id: u64) -> bool {
        crate::tron::is_tron_chain_id(chain_id)
    }

    /// Lookup helper: EVM ids use the `rails` map; `728126428` uses the Tron slot (KTD1).
    ///
    /// Returns `Some(TronRail)` only when the Tron slot is enabled *and* the chain id matches Tron.
    /// EVM lookup remains via `rail()`. This helper exists so order handlers can branch without
    /// manually checking the slot.
    #[allow(dead_code)]
    pub(crate) fn tron_rail_for_chain(&self, chain_id: u64) -> Option<&TronRail> {
        if crate::tron::is_tron_chain_id(chain_id) {
            self.tron_rail.as_ref()
        } else {
            None
        }
    }

    /// Whether any rail (EVM or Tron) is enabled for `chain_id`.
    #[allow(dead_code)]
    pub(crate) fn has_rail_for_chain(&self, chain_id: u64) -> bool {
        if crate::tron::is_tron_chain_id(chain_id) {
            self.tron_rail.is_some()
        } else {
            self.rails.contains_key(&chain_id)
        }
    }
}

/// Application entry point.
///
/// Any fatal misconfiguration (missing required env vars) will cause an early exit
/// with a clear message.
#[actix_web::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt::init();
    dotenvy::dotenv().ok();

    let config = config::Config::from_env();

    let db = db::init_db(&config.database_url).await.expect("db init");

    let state = AppState {
        db,
        recipient: config.recipient,
        recipient_address: config.recipient_address,
        rails: config.rails,
        tron_rail: config.tron_rail,
        http_client: config.http_client,
        binary_path_linux: config.binary_path_linux,
        binary_path_windows: config.binary_path_windows,
        allowed_origins: config.allowed_origins,
    };

    info!("Starting Aspera backend on port {}", config.port);

    server::run(state, config.port).await
}
