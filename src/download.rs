// Download endpoint (M6).
// Validates the token from a paid order, atomically increments the usage count (capped at 3),
// and streams the binary using actix-files NamedFile.
// Replaces the previous stub in main.rs. No license/activation logic (deferred).

use actix_web::{get, web, Either, HttpResponse};
use serde::Deserialize;
use tracing::error;

use crate::AppState;

#[derive(Deserialize)]
struct DownloadQuery {
    token: String,
}

#[get("/api/download")]
pub async fn download(
    query: web::Query<DownloadQuery>,
    state: web::Data<AppState>,
) -> Either<actix_files::NamedFile, HttpResponse> {
    let token = &query.token;

    // Load the order by its download_token (UNIQUE in the schema).
    let order: Option<crate::orders::Order> =
        match sqlx::query_as("SELECT * FROM orders WHERE download_token = ?")
            .bind(token)
            .fetch_optional(&state.db)
            .await
        {
            Ok(o) => o,
            Err(e) => {
                error!("db error looking up download token: {}", e);
                return Either::Right(HttpResponse::InternalServerError().json(
                    serde_json::json!({
                        "error": "internal_error",
                        "message": "failed to look up token"
                    }),
                ));
            }
        };

    let order = match order {
        Some(o) => o,
        None => {
            return Either::Right(HttpResponse::NotFound().json(serde_json::json!({
                "error": "not_found",
                "message": "unknown download token"
            })));
        }
    };

    let now = chrono::Utc::now().timestamp();

    // Check limits before attempting the atomic increment.
    if order.download_count >= 3 || order.token_expires_at.map_or(true, |exp| now > exp) {
        return Either::Right(HttpResponse::Gone().json(serde_json::json!({
            "error": "token_invalid",
            "message": "token expired or download limit reached"
        })));
    }

    // Atomic increment: the WHERE ensures we only succeed if still under limit.
    // This avoids races where two requests both see count=2 and both increment to 3.
    let update = sqlx::query(
        "UPDATE orders SET download_count = download_count + 1 \
         WHERE id = ? AND download_count < 3 AND token_expires_at > ?",
    )
    .bind(&order.id)
    .bind(now)
    .execute(&state.db)
    .await;

    match update {
        Ok(res) if res.rows_affected() == 1 => {
            // Increment succeeded; now stream the file.
            match actix_files::NamedFile::open_async(&state.binary_path).await {
                Ok(file) => {
                    let disposition = actix_web::http::header::ContentDisposition {
                        disposition: actix_web::http::header::DispositionType::Attachment,
                        parameters: vec![actix_web::http::header::DispositionParam::Filename(
                            "aspera-linux-x64.tar.gz".to_string(),
                        )],
                    };
                    return Either::Left(file.set_content_disposition(disposition));
                }
                Err(e) => {
                    error!("failed to open BINARY_PATH {}: {}", state.binary_path, e);
                    Either::Right(HttpResponse::InternalServerError().json(serde_json::json!({
                        "error": "internal_error",
                        "message": "failed to serve file"
                    })))
                }
            }
        }
        _ => {
            // Update affected 0 rows (race condition took the last slot) or DB error.
            Either::Right(HttpResponse::Gone().json(serde_json::json!({
                "error": "token_invalid",
                "message": "download limit reached"
            })))
        }
    }
}
