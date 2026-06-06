use actix_cors::Cors;
use actix_web::{get, web, App, HttpResponse, HttpServer, Responder};
use tracing::info;

use crate::AppState;

#[get("/health")]
async fn health() -> impl Responder {
    HttpResponse::Ok().json(serde_json::json!({
        "status": "ok",
        "timestamp": chrono::Utc::now().to_rfc3339(),
        "service": "aspera-backend"
    }))
}

pub async fn run(state: AppState, port: u16) -> std::io::Result<()> {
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
            .service(crate::download::download)
            .service(crate::orders::create_order)
            .service(crate::orders::submit_tx)
            .service(crate::orders::get_order)
    })
    .bind(("0.0.0.0", port))?
    .run()
    .await
}