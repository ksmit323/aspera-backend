mod chain;
mod config;
mod db;
mod download;
mod orders;
mod server;
mod signature;
mod verifier;

use alloy_primitives::Address;
use sqlx::SqlitePool;
use std::path::PathBuf;
use tracing::info;

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) db: SqlitePool,
    pub(crate) recipient: String,
    pub(crate) recipient_address: Address, // pre-parsed at startup; read by submit-tx/get_order handlers (orders.rs)
    pub(crate) rpc_url: String,
    pub(crate) http_client: reqwest::Client, // single pooled client; read by submit-tx/get_order (orders.rs)
    pub(crate) binary_path: PathBuf,         // from BINARY_PATH env; used only by download handler
}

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
        rpc_url: config.rpc_url,
        http_client: config.http_client,
        binary_path: config.binary_path,
    };

    info!("Starting Aspera backend on port {}", config.port);

    server::run(state, config.port).await
}
