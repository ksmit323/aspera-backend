mod chain;
mod db;
mod download;
mod orders;
mod signature;
mod verifier;

use actix_cors::Cors;
use actix_web::{get, web, App, HttpResponse, HttpServer, Responder};
use alloy_primitives::Address;
use sqlx::SqlitePool;
use std::env;
use std::time::Duration;
use tracing::{error, info, warn};

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) db: SqlitePool,
    pub(crate) recipient: String,
    pub(crate) recipient_address: Address, // pre-parsed at startup; read by submit-tx/get_order handlers (orders.rs)
    pub(crate) rpc_url: String,
    pub(crate) http_client: reqwest::Client, // single pooled client; read by submit-tx/get_order (orders.rs)
    pub(crate) binary_path: String,          // from BINARY_PATH env; used only by download handler
}

#[get("/health")]
async fn health() -> impl Responder {
    HttpResponse::Ok().json(serde_json::json!({
        "status": "ok",
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "service": "aspera-backend"
    }))
}

#[actix_web::main]
async fn main() -> std::io::Result<()> {
    // Initialize tracing
    tracing_subscriber::fmt::init();

    // Load environment variables
    dotenvy::dotenv().ok();

    let port = env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(3001);

    let database_url =
        env::var("DATABASE_URL").unwrap_or_else(|_| String::from("sqlite:./aspera.db"));

    let recipient = match env::var("RECIPIENT_WALLET") {
        Ok(w) if orders::validate_wallet_address(&w) => w.to_lowercase(),
        _ => {
            error!("RECIPIENT_WALLET env var is required and must be a valid 0x-prefixed 40-hex address");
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
            error!("RPC_URL env var is required (Base mainnet RPC, e.g. https://mainnet.base.org or Alchemy)");
            std::process::exit(1);
        }
    };

    // One Client for the process (holds connection pool, DNS, etc.). Clone is cheap and shares it.
    // Timeout prevents a slow/hung RPC from pinning an actix worker indefinitely.
    let http_client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("failed to build reqwest client");

    let binary_path = env::var("BINARY_PATH").unwrap_or_else(|_| {
        warn!("BINARY_PATH env var not set; download endpoint will fail until configured");
        "./aspera-linux-x64.tar.gz".to_string()
    });
    if !std::path::Path::new(&binary_path).exists() {
        warn!(
            "BINARY_PATH file does not exist at startup: {}",
            binary_path
        );
    }

    info!("Starting Aspera backend on port {}", port);

    // Initialize database
    let db = match db::init_db(&database_url).await {
        Ok(pool) => {
            info!("Database connected successfully");
            pool
        }
        Err(e) => {
            error!("Failed to connect to database: {}", e);
            std::process::exit(1);
        }
    };

    let state = AppState {
        db,
        recipient,
        recipient_address,
        rpc_url,
        http_client,
        binary_path,
    };

    info!("Server running on port {}", port);

    HttpServer::new(move || {
        let cors = Cors::default()
            .allow_any_origin()
            .allow_any_method()
            .allow_any_header()
            .max_age(3600);

        App::new()
            .wrap(cors)
            .app_data(web::Data::new(state.clone()))
            .service(health)
            .service(download::download)
            .service(orders::create_order)
            .service(orders::submit_tx)
            .service(orders::get_order)
    })
    .bind(("0.0.0.0", port))?
    .run()
    .await
}
