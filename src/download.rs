//! Download endpoint (`GET /api/download?token=...`).
//!
//! After a successful payment the buyer receives a one-time token.
//! This handler:
//! - Validates the token (exists, not expired, attempts remaining).
//! - Atomically claims one use (the WHERE clause in the UPDATE prevents races).
//! - Streams the binary tarball with the correct Content-Disposition.
//!
//! Max 3 attempts and 24h expiry are defined in `chain` (not magic numbers).

use actix_web::{get, web, Either, HttpResponse};
use serde::Deserialize;
use tracing::{error, info};

use crate::chain;
use crate::AppState;

#[derive(Deserialize)]
struct DownloadQuery {
    token: String,
}

/// Serves the paid binary if (and only if) the token is still valid.
/// 
/// Returns:
/// - 200 + file stream on success (increments download_count atomically).
/// - 404 for unknown token.
/// - 410 Gone when expired or all attempts used.
/// - 500 on internal problems (never leaks a token the buyer can't actually use).
///
/// The file name in the Content-Disposition header is derived from `BINARY_PATH`
/// so the same code works for future platform builds.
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

    // Check limits before doing I/O or consuming a slot.
    if order.download_count >= chain::DOWNLOAD_MAX_ATTEMPTS
        || order.token_expires_at.map_or(true, |exp| now > exp)
    {
        return Either::Right(HttpResponse::Gone().json(serde_json::json!({
            "error": "token_invalid",
            "message": "token expired or download limit reached"
        })));
    }

    // Open the file *before* the atomic UPDATE.
    // A server-side failure (missing BINARY_PATH, permissions, disk, etc.) must not
    // consume one of the buyer's 3 allowed downloads.
    let file = match actix_files::NamedFile::open_async(&state.binary_path).await {
        Ok(f) => {
            // Derive filename from BINARY_PATH so macOS/Windows builds don't break the header.
            let filename = std::path::Path::new(&state.binary_path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("download")
                .to_string();
            let disposition = actix_web::http::header::ContentDisposition {
                disposition: actix_web::http::header::DispositionType::Attachment,
                parameters: vec![actix_web::http::header::DispositionParam::Filename(
                    filename,
                )],
            };
            f.set_content_disposition(disposition)
        }
        Err(e) => {
            error!("failed to open BINARY_PATH {}: {}", state.binary_path.display(), e);
            return Either::Right(HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "failed to serve file"
            })));
        }
    };

    // Atomic increment: only claim a slot if we have a usable file handle.
    let update = sqlx::query(
        "UPDATE orders SET download_count = download_count + 1 \
         WHERE id = ? AND download_count < ? AND token_expires_at > ?",
    )
    .bind(&order.id)
    .bind(chain::DOWNLOAD_MAX_ATTEMPTS)
    .bind(now)
    .execute(&state.db)
    .await;

    match update {
        Ok(res) if res.rows_affected() == 1 => {
            // Successfully claimed a slot → return the already-opened file.
            info!("download served id={} count={}", order.id, order.download_count + 1);
            Either::Left(file)
        }
        Ok(_) => {
            // 0 rows affected: race or limit reached between the pre-check and now.
            Either::Right(HttpResponse::Gone().json(serde_json::json!({
                "error": "token_invalid",
                "message": "download limit reached"
            })))
        }
        Err(e) => {
            error!(
                "failed to increment download_count for order {}: {}",
                order.id, e
            );
            Either::Right(HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "failed to record download"
            })))
        }
    }
}
