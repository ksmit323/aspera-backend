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
/// data for every worker. The server binds to 127.0.0.1 on the given port — Caddy
/// on the same host terminates TLS on 443 and reverse-proxies into this listener;
/// port 3001 is not exposed to the public internet.
pub async fn run(state: AppState, port: u16) -> std::io::Result<()> {
    info!(
        "Server running on port {} (loopback only; Caddy terminates public TLS)",
        port
    );

    HttpServer::new(move || {
        // Lock CORS to the configured origins (ALLOWED_ORIGIN_PROD + ALLOWED_ORIGIN_DEV).
        // actix-cors 0.7's .allowed_origin() takes a single literal origin per call;
        // multi-origin support is achieved by calling it once per origin. The
        // configured list is small (typically 1 prod + 1 dev = 2), so this is fine.
        let origins = state.allowed_origins.clone();
        // Expose length + disposition so the browser JS can show download progress
        // and pick the filename (these are not CORS-safelisted response headers).
        let mut cors = Cors::default()
            .allowed_methods(vec!["GET", "POST"])
            .allowed_headers(vec!["Content-Type"])
            .expose_headers(vec!["Content-Length", "Content-Disposition"])
            .max_age(3600);
        for origin in &origins {
            cors = cors.allowed_origin(origin);
        }

        App::new()
            .wrap(cors)
            .app_data(web::Data::new(state.clone()))
            .service(health)
            .service(crate::download::download)
            .service(crate::orders::list_rails)
            .service(crate::orders::create_order)
            .service(crate::orders::submit_tx)
            .service(crate::orders::get_order)
    })
    .bind(("127.0.0.1", port))?
    .run()
    .await
}
