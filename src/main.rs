mod chain;
mod db;

use actix_cors::Cors;
use actix_web::{get, web, App, HttpResponse, HttpServer, Responder};
use sqlx::SqlitePool;
use std::env;
use tracing::{error, info};

#[derive(Clone)]
struct AppState {
    // db is unused in M1 (no order handlers yet) but required for AppState shape used by later milestones.
    #[allow(dead_code)]
    db: SqlitePool,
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
    _state: web::Data<AppState>,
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
        None => HttpResponse::BadRequest().json(serde_json::json!({
            "success": false,
            "message": "Missing download token"
        })),
    }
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
        .unwrap_or_else(|_| String::from("sqlite:./aspera.db"));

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
    })
    .bind(("0.0.0.0", port))?
    .run()
    .await
}
