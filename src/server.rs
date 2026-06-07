//! HTTP server bootstrap and route registration.
//!
//! Owns construction of the `actix_web::HttpServer`. Feature modules (orders, download)
//! register their handlers via `crate::xxx::yyy`. CORS is currently permissive
//! (locked down in the M8 production hardening step).

use actix_cors::Cors;
use actix_web::{get, web, App, HttpResponse, HttpServer, Responder};
use tracing::info;

use crate::AppState;

/// Simple liveness/health endpoint.
/// Returns basic JSON with timestamp. Used by load balancers, k8s probes, etc.
#[get("/health")]
async fn health() -> impl Responder {
    HttpResponse::Ok().json(serde_json::json!({
        "status": "ok",
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "service": "aspera-backend"
    }))
}

/// Starts the actix-web HTTP server and blocks until shutdown.
///
/// The `state` (containing DB pool, RPC client, etc.) is cloned into the request
/// data for every worker. The server binds to 0.0.0.0 on the given port.
pub async fn run(state: AppState, port: u16) -> std::io::Result<()> {
    info!("Server running on port {}", port);

    HttpServer::new(move || {
        // Lock CORS to ALLOWED_ORIGIN (from env). Restrict to GET/POST + Content-Type only.
        let origin = state.allowed_origin.clone();
        let cors = Cors::default()
            .allowed_origin(&origin)
            .allowed_methods(vec!["GET", "POST"])
            .allowed_headers(vec!["Content-Type"])
            .max_age(3600);

        App::new()
            .wrap(cors)
            .app_data(web::Data::new(state.clone()))
            .service(health)
            .service(crate::download::download)
            .service(crate::orders::create_order)
            .service(crate::orders::submit_tx)
            .service(crate::orders::get_order)
    })
    .bind(("0.0.0.0", port))?
    .run()
    .await
}
