//! Download endpoint (`GET /api/download?token=...`).
//!
//! After a successful payment the buyer receives a one-time token.
//! This handler:
//! - Validates the token (exists, not expired, not already completed, attempts remaining).
//! - Atomically claims one start attempt (the WHERE clause in the UPDATE prevents races).
//! - Streams the binary tarball with the correct Content-Disposition.
//! - Marks `download_completed` only after the full stream finishes successfully.
//!
//! Max 3 start attempts and 24h expiry are defined in `chain` (not magic numbers).
//! Business rule: one successful download per payment.

use std::pin::Pin;
use std::task::{Context, Poll};

use actix_web::http::header::{
    self, ContentDisposition, DispositionParam, DispositionType, HeaderValue,
};
use actix_web::{get, web, HttpResponse};
use futures_util::Stream;
use serde::Deserialize;
use tokio::fs::File;
use tokio_util::io::ReaderStream;
use tracing::{error, info};

use crate::chain;
use crate::orders;
use crate::AppState;

#[derive(Deserialize)]
struct DownloadQuery {
    token: String,
    /// `linux` (default) or `windows` — separate product files on the server.
    #[serde(default = "default_platform")]
    platform: String,
}

fn default_platform() -> String {
    "linux".to_string()
}

fn resolve_product_path(
    state: &AppState,
    platform: &str,
) -> Result<std::path::PathBuf, HttpResponse> {
    match platform.trim().to_ascii_lowercase().as_str() {
        "linux" | "lin" | "" => Ok(state.binary_path_linux.clone()),
        "windows" | "win" => match &state.binary_path_windows {
            Some(p) => Ok(p.clone()),
            None => Err(HttpResponse::ServiceUnavailable().json(serde_json::json!({
                "error": "platform_unavailable",
                "message": "Windows build is not configured on this server"
            }))),
        },
        other => Err(HttpResponse::BadRequest().json(serde_json::json!({
            "error": "invalid_platform",
            "message": format!("unknown platform '{other}'; use linux or windows")
        }))),
    }
}

/// Wraps a byte stream and marks the order complete when the stream ends without error.
struct CompletionStream<S> {
    inner: S,
    db: sqlx::SqlitePool,
    order_id: String,
    marked: bool,
}

impl<S> CompletionStream<S> {
    fn new(inner: S, db: sqlx::SqlitePool, order_id: String) -> Self {
        Self {
            inner,
            db,
            order_id,
            marked: false,
        }
    }
}

impl<S> Stream for CompletionStream<S>
where
    S: Stream + Unpin,
    S::Item: std::fmt::Debug,
{
    type Item = S::Item;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.as_mut().get_mut();
        match Pin::new(&mut this.inner).poll_next(cx) {
            Poll::Ready(None) => {
                if !this.marked {
                    this.marked = true;
                    let db = this.db.clone();
                    let order_id = this.order_id.clone();
                    tokio::spawn(async move {
                        mark_download_completed(&db, &order_id).await;
                    });
                }
                Poll::Ready(None)
            }
            other => other,
        }
    }
}

async fn mark_download_completed(db: &sqlx::SqlitePool, order_id: &str) {
    let now = chrono::Utc::now().timestamp();
    match sqlx::query(
        "UPDATE orders SET download_completed = 1, downloaded_at = ? \
         WHERE id = ? AND download_completed = 0",
    )
    .bind(now)
    .bind(order_id)
    .execute(db)
    .await
    {
        Ok(res) if res.rows_affected() == 1 => {
            info!("download completed id={}", order_id);
        }
        Ok(_) => {}
        Err(e) => error!(
            "failed to mark download completed for order {}: {}",
            order_id, e
        ),
    }
}

/// Serves the paid binary if (and only if) the token is still valid.
///
/// Returns:
/// - 200 + file stream on success (increments download_count atomically).
/// - 404 for unknown token.
/// - 410 Gone when expired, already completed, or all attempts used.
/// - 500 on internal problems (never leaks a token the buyer can't actually use).
///
/// The file name in the Content-Disposition header is derived from the chosen
/// platform path (`BINARY_PATH_LINUX` / `BINARY_PATH` or `BINARY_PATH_WINDOWS`).
///
/// Query: `GET /api/download?token=…&platform=linux|windows` (`platform` defaults to linux).
#[get("/api/download")]
pub async fn download(
    query: web::Query<DownloadQuery>,
    state: web::Data<AppState>,
) -> HttpResponse {
    let token = &query.token;

    let product_path = match resolve_product_path(&state, &query.platform) {
        Ok(p) => p,
        Err(resp) => return resp,
    };

    let order: Option<orders::Order> =
        match sqlx::query_as("SELECT * FROM orders WHERE download_token = ?")
            .bind(token)
            .fetch_optional(&state.db)
            .await
        {
            Ok(o) => o,
            Err(e) => {
                error!("db error looking up download token: {}", e);
                return HttpResponse::InternalServerError().json(serde_json::json!({
                    "error": "internal_error",
                    "message": "failed to look up token"
                }));
            }
        };

    let order = match order {
        Some(o) => o,
        None => {
            return HttpResponse::NotFound().json(serde_json::json!({
                "error": "not_found",
                "message": "unknown download token"
            }));
        }
    };

    let now = chrono::Utc::now().timestamp();
    let info = orders::download_info(&order);

    if !info.available {
        let message = if order.download_completed != 0 {
            "download already completed"
        } else if order.token_expires_at.is_none_or(|exp| now > exp) {
            "token expired"
        } else {
            "download limit reached"
        };
        return HttpResponse::Gone().json(serde_json::json!({
            "error": "token_invalid",
            "message": message
        }));
    }

    let filename = product_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("download")
        .to_string();

    // Open the file *before* the atomic UPDATE.
    // A server-side failure (missing product file, permissions, disk, etc.) must not
    // consume one of the buyer's allowed download starts.
    let file = match File::open(&product_path).await {
        Ok(f) => f,
        Err(e) => {
            error!(
                "failed to open product file {}: {}",
                product_path.display(),
                e
            );
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "failed to serve file"
            }));
        }
    };

    // Advertise exact size so the browser can show determinate download progress.
    // Open-before-claim still holds: metadata failure does not consume an attempt.
    let content_length = match file.metadata().await {
        Ok(meta) => meta.len(),
        Err(e) => {
            error!(
                "failed to read metadata for {}: {}",
                product_path.display(),
                e
            );
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "failed to serve file"
            }));
        }
    };

    let update = sqlx::query(
        "UPDATE orders SET download_count = download_count + 1 \
         WHERE id = ? AND download_completed = 0 AND download_count < ? AND token_expires_at > ?",
    )
    .bind(&order.id)
    .bind(chain::DOWNLOAD_MAX_ATTEMPTS)
    .bind(now)
    .execute(&state.db)
    .await;

    match update {
        Ok(res) if res.rows_affected() == 1 => {
            info!(
                "download started id={} platform={} count={}",
                order.id,
                query.platform,
                order.download_count + 1
            );
        }
        Ok(_) => {
            return HttpResponse::Gone().json(serde_json::json!({
                "error": "token_invalid",
                "message": "download limit reached"
            }));
        }
        Err(e) => {
            error!(
                "failed to increment download_count for order {}: {}",
                order.id, e
            );
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "failed to record download"
            }));
        }
    }

    let base_stream = ReaderStream::new(file);
    let stream = CompletionStream::new(base_stream, state.db.clone(), order.id.clone());

    let disposition = ContentDisposition {
        disposition: DispositionType::Attachment,
        parameters: vec![DispositionParam::Filename(filename)],
    };

    HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, HeaderValue::from_static("no-store")))
        .insert_header((header::PRAGMA, HeaderValue::from_static("no-cache")))
        .insert_header((header::CONTENT_LENGTH, content_length))
        .insert_header(disposition)
        .streaming(stream)
}
