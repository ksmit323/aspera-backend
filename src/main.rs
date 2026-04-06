mod db;
mod indexer;

use actix_web::{get, post, web, App, HttpResponse, HttpServer, Responder};
use actix_cors::Cors;
use serde::{Deserialize, Serialize};
use std::env;
use tracing::{info, error};
use anyhow::Result;
use sqlx::PgPool;
use indexer::{EvmIndexer, IndexerConfig};

#[derive(Clone)]
struct AppState {
    db: PgPool,
}

#[derive(Deserialize)]
struct PaymentVerifyRequest {
    tx_hash: String,
    wallet_address: String,
    chain_id: u64,
}

#[derive(Serialize)]
struct PaymentVerifyResponse {
    success: bool,
    verified: bool,
    message: String,
    amount_detected: Option<String>,
}

#[derive(Deserialize)]
struct IndexerWebhookPayload {
    tx_hash: String,
    from: String,
    to: String,
    amount: String,
    block_number: u64,
    chain_id: u64,
}

#[get("/health")]
async fn health() -> impl Responder {
    HttpResponse::Ok().json(serde_json::json!({
        "status": "ok",
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "service": "aspera-backend"
    }))
}

#[get("/api/download")]
async fn download(
    query: web::Query<std::collections::HashMap<String, String>>,
    state: web::Data<AppState>,
) -> impl Responder {
    let token = query.get("token");

    match token {
        Some(t) => {
            // TODO: Verify token and return download URL
            HttpResponse::Ok().json(serde_json::json!({
                "success": false,
                "message": "Download system not yet implemented",
                "token": t
            }))
        }
        None => {
            HttpResponse::BadRequest().json(serde_json::json!({
                "success": false,
                "message": "Missing download token"
            }))
        }
    }
}

#[post("/api/payment/verify")]
async fn payment_verify(
    body: web::Json<PaymentVerifyRequest>,
    state: web::Data<AppState>,
) -> impl Responder {
    let expected_amount = 49.0; // $49 USDC
    let recipient = env::var("RECIPIENT_WALLET")
        .unwrap_or_else(|_| String::from("0x0"));

    // For now, return a mock response
    // In production, query the database for verified payments
    let response = PaymentVerifyResponse {
        success: true,
        verified: false,
        message: "Payment verification endpoint ready. Integrate with indexer database.".to_string(),
        amount_detected: None,
    };

    HttpResponse::Ok().json(response)
}

#[post("/api/webhook/indexer")]
async fn webhook_indexer(
    body: web::Json<IndexerWebhookPayload>,
    state: web::Data<AppState>,
) -> impl Responder {
    info!("Received indexer webhook: tx={}", body.tx_hash);

    // Store the webhook data in database
    let result = sqlx::query(
        r#"
        INSERT INTO payments (tx_hash, from_address, to_address, amount, block_number, timestamp, status)
        VALUES ($1, $2, $3, $4, $5, NOW(), 'detected')
        ON CONFLICT (tx_hash) DO UPDATE SET
            status = 'detected',
            updated_at = NOW()
        "#
    )
    .bind(&body.tx_hash)
    .bind(&body.from)
    .bind(&body.to)
    .bind(&body.amount)
    .bind(body.block_number as i64)
    .execute(&state.db)
    .await;

    match result {
        Ok(_) => {
            HttpResponse::Ok().json(serde_json::json!({
                "received": true,
                "stored": true
            }))
        }
        Err(e) => {
            error!("Failed to store webhook: {}", e);
            HttpResponse::InternalServerError().json(serde_json::json!({
                "received": true,
                "stored": false,
                "error": e.to_string()
            }))
        }
    }
}

#[get("/api/payments/{tx_hash}")]
async fn get_payment(
    path: web::Path<String>,
    state: web::Data<AppState>,
) -> impl Responder {
    let tx_hash = path.into_inner();

    let result: Option<(String, String, String, String)> = sqlx::query_as(
        r#"
        SELECT tx_hash, amount, status, to_address
        FROM payments WHERE tx_hash = $1
        "#
    )
    .bind(&tx_hash)
    .fetch_optional(&state.db)
    .await
    .unwrap_or(None);

    match result {
        Some((tx, amount, status, to)) => {
            HttpResponse::Ok().json(serde_json::json!({
                "found": true,
                "tx_hash": tx,
                "amount": amount,
                "status": status,
                "to_address": to
            }))
        }
        None => {
            HttpResponse::NotFound().json(serde_json::json!({
                "found": false,
                "tx_hash": tx_hash
            }))
        }
    }
}

async fn run_indexer(db: PgPool) -> Result<()> {
    let rpc_url = env::var("RPC_URL")
        .unwrap_or_else(|_| String::from("wss://ethereum-rpc.publicnode.com"));
    let chain_id = env::var("CHAIN_ID")
        .unwrap_or_else(|_| String::from("1"))
        .parse::<u64>()?;
    let start_block = env::var("START_BLOCK")
        .unwrap_or_else(|_| String::from("0"))
        .parse::<u64>()?;

    // Get USDC address for the chain
    let usdc_address = match chain_id {
        1 => "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".parse()?, // Ethereum
        137 => "0x2791Bca1f2de4661ED88A30C99A7a9449Aa84174".parse()?, // Polygon
        42161 => "0xFF970A61A04b1cA14834A43f5dE4533eBDDB5CC8".parse()?, // Arbitrum
        8453 => "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913".parse()?, // Base
        _ => return Err(anyhow::anyhow!("Unsupported chain ID: {}", chain_id)),
    };

    let poll_interval = env::var("POLL_INTERVAL_SECS")
        .unwrap_or_else(|_| String::from("10"))
        .parse::<u64>()?;

    let config = IndexerConfig {
        rpc_url,
        chain_id,
        usdc_address,
        start_block,
        poll_interval_secs: poll_interval,
    };

    info!("Starting EVM indexer for chain {}...", chain_id);

    let indexer = EvmIndexer::new(config, db).await?;
    indexer.start_indexing().await?;

    Ok(())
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

    let database_url = env::var("DATABASE_URL")
        .unwrap_or_else(|_| String::from("postgres://localhost/aspera"));

    info!("Starting Aspera backend on port {}", port);

    // Initialize database
    let db = match db::init_db(&database_url).await {
        Ok(pool) => {
            info!("Database connected successfully");
            // Ensure tables exist
            if let Err(e) = db::create_tables(&pool).await {
                error!("Failed to create tables: {}", e);
            }
            pool
        }
        Err(e) => {
            error!("Failed to connect to database: {}", e);
            std::process::exit(1);
        }
    };

    let db_clone = db.clone();

    // Start indexer in background if INDEXER_ENABLED is set
    if env::var("INDEXER_ENABLED").is_ok() {
        tokio::spawn(async move {
            if let Err(e) = run_indexer(db_clone).await {
                error!("Indexer error: {}", e);
            }
        });
    }

    let state = AppState { db };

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
            .service(download)
            .service(payment_verify)
            .service(webhook_indexer)
            .service(get_payment)
    })
    .bind(("0.0.0.0", port))?
    .run()
    .await
}
