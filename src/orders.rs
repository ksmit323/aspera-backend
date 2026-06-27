//! Order lifecycle handlers: create, submit-tx, and status polling.
//!
//! Implements the core payment flow from PAYMENT_PLAN.md §3:
//! - `POST /api/orders` creates a pending order and returns the sign message.
//! - `POST /api/orders/{id}/submit-tx` does the CAS + signature check + on-chain verify.
//! - `GET /api/orders/{id}` is the polling endpoint (re-verifies while submitted).
//!
//! Status is modeled with `OrderStatus` (single source of truth) but stored as
//! string in SQLite for simplicity.

use actix_web::{get, post, web, HttpResponse, Responder};
use alloy_primitives::Address;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tracing::{error, info};

use crate::chain;
use crate::AppState;

/// Request body for `POST /api/orders`.
#[derive(Deserialize)]
pub struct CreateOrderRequest {
    wallet_address: String,
}

/// Successful response for order creation (201).
/// Contains everything the buyer needs to construct and sign the USDC transfer.
#[derive(Serialize)]
pub struct CreateOrderResponse {
    order_id: String,
    recipient: String,
    token_contract: String,
    chain_id: u64,
    amount_micros: i64,
    amount_display: String,
    sign_message: String,
}

#[derive(Deserialize)]
struct SubmitTxRequest {
    tx_hash: String,
    signature: String,
}

/// Database row for an order.
///
/// Most fields are `Option` because they are populated later in the lifecycle
/// (after submit-tx + verification succeeds). `status` is an enum for type safety
/// in Rust code but round-trips through the DB as a lowercase string.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Order {
    pub id: String,
    pub wallet_address: String,
    pub expected_amount: i64,
    #[sqlx(try_from = "String")]
    pub status: OrderStatus,
    pub tx_hash: Option<String>,
    pub paid_amount: Option<i64>,
    pub block_number: Option<i64>,
    pub download_token: Option<String>,
    pub download_count: i64,
    pub download_completed: i64,
    #[allow(dead_code)]
    pub downloaded_at: Option<i64>, // audit timestamp; set when stream completes
    pub token_expires_at: Option<i64>,
    #[allow(dead_code)]
    pub created_at: i64, // present in DB rows and FromRow; not currently read by handlers
    pub paid_at: Option<i64>,
    pub failure_reason: Option<String>,
}

/// Download availability derived from an order row (single source of truth for API + download handler).
pub(crate) struct DownloadInfo {
    pub available: bool,
    pub remaining: i64,
    pub token: Option<String>,
}

pub(crate) fn download_info(order: &Order) -> DownloadInfo {
    let now = chrono::Utc::now().timestamp();
    let expired = order.token_expires_at.map_or(true, |exp| now > exp);
    let available = order.status == OrderStatus::Paid
        && order.download_completed == 0
        && order.download_count < chain::DOWNLOAD_MAX_ATTEMPTS
        && !expired;
    let remaining = if order.download_completed != 0 {
        0
    } else {
        (chain::DOWNLOAD_MAX_ATTEMPTS - order.download_count).max(0)
    };
    let token = if available {
        order.download_token.clone()
    } else {
        None
    };
    DownloadInfo {
        available,
        remaining,
        token,
    }
}

fn order_status_json(order: &Order) -> serde_json::Value {
    let info = download_info(order);
    serde_json::json!({
        "order_id": order.id,
        "status": order.status,
        "download_token": info.token,
        "download_available": info.available,
        "downloads_remaining": info.remaining,
    })
}

/// All possible order statuses in one place (preferred over scattering string literals).
/// Stored as lowercase strings in the DB.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OrderStatus {
    Pending,
    Submitted,
    Paid,
    Failed,
}

impl OrderStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            OrderStatus::Pending => "pending",
            OrderStatus::Submitted => "submitted",
            OrderStatus::Paid => "paid",
            OrderStatus::Failed => "failed",
        }
    }
}

impl TryFrom<&str> for OrderStatus {
    type Error = anyhow::Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        match value {
            "pending" => Ok(OrderStatus::Pending),
            "submitted" => Ok(OrderStatus::Submitted),
            "paid" => Ok(OrderStatus::Paid),
            "failed" => Ok(OrderStatus::Failed),
            _ => Err(anyhow::anyhow!("unknown order status: {}", value)),
        }
    }
}

impl TryFrom<String> for OrderStatus {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::try_from(value.as_str())
    }
}

/// Basic syntactic validation for an Ethereum address.
///
/// Requires exactly "0x" + 40 hex digits. Does **not** perform checksum validation
/// (EIP-55). All addresses are lowercased before storage and comparison.
pub fn validate_wallet_address(addr: &str) -> bool {
    addr.len() == 42 && addr.starts_with("0x") && addr[2..].chars().all(|c| c.is_ascii_hexdigit())
}

/// `POST /api/orders`
///
/// Creates a new pending order for the given wallet. Returns 201 with the
/// `sign_message` the buyer must sign (EIP-191 personal_sign of "aspera.dev order {id}").
///
/// The amount is currently fixed (see `chain::EXPECTED_AMOUNT_MICROS`).
/// Only basic address syntax is validated here; the real payer check happens
/// later in submit-tx via signature recovery + on-chain Transfer log.
#[post("/api/orders")]
pub async fn create_order(
    body: web::Json<CreateOrderRequest>,
    state: web::Data<AppState>,
) -> impl Responder {
    let wallet = &body.wallet_address;

    if !validate_wallet_address(wallet) {
        return HttpResponse::BadRequest().json(serde_json::json!({
            "error": "invalid_wallet_address",
            "message": "wallet_address must be 0x followed by exactly 40 hex characters"
        }));
    }

    let wallet_address = wallet.to_lowercase();
    let id = uuid::Uuid::new_v4().to_string();
    let expected_amount: i64 = chain::EXPECTED_AMOUNT_MICROS as i64;
    let created_at = chrono::Utc::now().timestamp();
    let sign_message = format!("aspera.dev order {}", id);

    let insert_result = sqlx::query(
        r#"
        INSERT INTO orders (id, wallet_address, expected_amount, status, created_at)
        VALUES (?, ?, ?, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(&wallet_address)
    .bind(expected_amount)
    .bind(OrderStatus::Pending.as_str())
    .bind(created_at)
    .execute(&state.db)
    .await;

    if let Err(e) = insert_result {
        error!("Failed to insert order {}: {}", id, e);
        return HttpResponse::InternalServerError().json(serde_json::json!({
            "error": "internal_error",
            "message": "failed to create order"
        }));
    }

    info!(
        "order created id={} wallet={} amount={}",
        id, wallet_address, expected_amount
    );

    let response = CreateOrderResponse {
        order_id: id,
        recipient: state.recipient.clone(),
        token_contract: chain::USDC_BASE.to_string(),
        chain_id: chain::CHAIN_ID,
        amount_micros: expected_amount,
        amount_display: chain::EXPECTED_AMOUNT_DISPLAY.to_string(),
        sign_message,
    };

    HttpResponse::Created().json(response)
}

/// `POST /api/orders/{id}/submit-tx`
///
/// The heart of the payment flow (exact 7-step sequence from the plan):
/// 1. Load order, must be pending.
/// 2. Recover signer from the provided signature over the canonical message.
/// 3. CAS update to 'submitted' (409 on conflict / already claimed tx_hash).
/// 4. Run on-chain verifier (M4).
/// 5. Pending → 202 (frontend should poll).
/// 6. Failed → 422 + persisted failure_reason.
/// 7. Ok → mint one-time download token (32 random bytes hex), set expiry, return 200.
///
/// A bad `tx_hash` (wrong chain, never-mined, etc.) will cause the order to be
/// transitioned to 'failed' on the next poll (see `get_order`).
#[post("/api/orders/{id}/submit-tx")]
pub async fn submit_tx(
    path: web::Path<String>,
    body: web::Json<SubmitTxRequest>,
    state: web::Data<AppState>,
) -> impl Responder {
    let order_id = path.into_inner();

    let order = match load_order(&state.db, &order_id).await {
        Ok(Some(o)) => o,
        Ok(None) => {
            return HttpResponse::NotFound().json(serde_json::json!({
                "error": "not_found",
                "message": "order not found"
            }));
        }
        Err(e) => {
            error!("failed to load order {}: {}", order_id, e);
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "failed to load order"
            }));
        }
    };

    if order.status != OrderStatus::Pending {
        return HttpResponse::BadRequest().json(serde_json::json!({
            "error": "invalid_status",
            "message": "order must be in pending state"
        }));
    }

    let sign_message = format!("aspera.dev order {}", order.id);
    let recovered = match crate::signature::recover_signer(&sign_message, &body.signature) {
        Ok(addr) => addr,
        Err(_) => {
            return HttpResponse::Unauthorized().json(serde_json::json!({
                "error": "invalid_signature",
                "message": "signature recovery failed"
            }));
        }
    };

    let wallet_addr: Address = match order.wallet_address.parse() {
        Ok(a) => a,
        Err(_) => {
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "corrupt wallet address in order"
            }));
        }
    };

    if recovered != wallet_addr {
        return HttpResponse::Unauthorized().json(serde_json::json!({
            "error": "signature_mismatch",
            "message": "recovered signer does not match order wallet_address"
        }));
    }

    info!("signature verified id={}", order.id);

    let tx_hash = body.tx_hash.to_lowercase();

    info!("submit-tx received id={} tx_hash={}", order_id, tx_hash);

    // 3. CAS to submitted (UNIQUE on tx_hash + status guard gives 409 on replay)
    let cas_result =
        sqlx::query("UPDATE orders SET tx_hash = ?, status = ? WHERE id = ? AND status = ?")
            .bind(&tx_hash)
            .bind(OrderStatus::Submitted.as_str())
            .bind(&order.id)
            .bind(OrderStatus::Pending.as_str())
            .execute(&state.db)
            .await;

    match cas_result {
        Ok(res) if res.rows_affected() == 0 => {
            return HttpResponse::Conflict().json(serde_json::json!({
                "error": "tx_already_claimed",
                "message": "tx_hash has already been claimed by another order or order is no longer pending"
            }));
        }
        Err(e) => {
            // UNIQUE(tx_hash) violation catches cross-order replay of a tx (per plan)
            let is_unique = if let sqlx::Error::Database(db_err) = &e {
                db_err.message().contains("UNIQUE") || db_err.code().map_or(false, |c| c == "2067")
            } else {
                false
            };
            if is_unique {
                return HttpResponse::Conflict().json(serde_json::json!({
                    "error": "tx_already_claimed",
                    "message": "tx_hash has already been claimed by another order"
                }));
            }
            error!("CAS submit failed for order {}: {}", order.id, e);
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "failed to submit order"
            }));
        }
        _ => {}
    }

    // 4. Inline verify — reuse the pooled client and pre-parsed recipient from AppState
    let client = state.http_client.clone();
    let recipient_addr = state.recipient_address;

    let verify_result = match crate::verifier::verify_tx(
        &client,
        &state.rpc_url,
        &tx_hash,
        recipient_addr,
        wallet_addr,
        order.expected_amount as u128,
    )
    .await
    {
        Ok(v) => v,
        Err(e) => {
            // RPC errors must not mark the order failed (retryable via poll)
            error!(
                "verifier error for order {} tx {}: {}",
                order.id, tx_hash, e
            );
            return HttpResponse::ServiceUnavailable().json(serde_json::json!({
                "error": "rpc_error",
                "message": "temporary failure verifying transaction"
            }));
        }
    };

    info!(
        "verifier result id={} variant={:?}",
        order.id, verify_result
    );

    match verify_result {
        crate::verifier::VerifyResult::Pending => {
            // 5. Still pending -> 202, stay submitted for polling
            HttpResponse::Accepted().json(serde_json::json!({
                "status": OrderStatus::Submitted.as_str(),
                "message": "tx not yet mined"
            }))
        }
        crate::verifier::VerifyResult::Failed(reason) => {
            if let Err(resp) = record_order_failed(&state.db, &order.id, reason.clone()).await {
                return resp;
            }
            HttpResponse::UnprocessableEntity().json(serde_json::json!({
                "status": OrderStatus::Failed.as_str(),
                "message": reason
            }))
        }
        crate::verifier::VerifyResult::Ok {
            paid_amount,
            block_number,
        } => {
            let (download_token, expires_at) =
                match record_order_paid(&state.db, &order.id, paid_amount, block_number).await {
                    Ok(v) => v,
                    Err(resp) => return resp,
                };
            info!(
                "order paid id={} paid_amount={} block_number={}",
                order.id, paid_amount, block_number
            );
            HttpResponse::Ok().json(serde_json::json!({
                "status": OrderStatus::Paid.as_str(),
                "download_token": download_token,
                "expires_at": expires_at,
                "download_available": true,
                "downloads_remaining": chain::DOWNLOAD_MAX_ATTEMPTS,
            }))
        }
    }
}

/// `GET /api/orders/{id}` (polling endpoint)
///
/// Returns current status + `download_token` (null unless paid).
///
/// If the order is still 'submitted', this re-runs the on-chain verifier
/// (cheap 2-RPC call) and may transition the state to paid or failed.
/// This is how the frontend learns that the tx finally confirmed.
#[get("/api/orders/{id}")]
pub async fn get_order(path: web::Path<String>, state: web::Data<AppState>) -> impl Responder {
    let order_id = path.into_inner();

    let mut order = match load_order(&state.db, &order_id).await {
        Ok(Some(o)) => o,
        Ok(None) => {
            return HttpResponse::NotFound().json(serde_json::json!({
                "error": "not_found",
                "message": "order not found"
            }));
        }
        Err(e) => {
            error!("failed to load order {}: {}", order_id, e);
            return HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "failed to load order"
            }));
        }
    };

    if order.status == OrderStatus::Submitted {
        // Re-verify on poll (exactly as specified for GET while submitted)
        // Use pooled client + pre-parsed recipient_address from AppState.
        let client = state.http_client.clone();
        let recipient_addr = state.recipient_address;
        if let Ok(payer_addr) = order.wallet_address.parse::<Address>() {
            // Do not swallow verifier errors (previously if let Ok(v) = ...).
            // A garbage tx_hash (invalid, wrong chain, etc.) or persistent null receipt will now
            // mark the order failed, giving the user an escape instead of trapping it in 'submitted'.
            match crate::verifier::verify_tx(
                &client,
                &state.rpc_url,
                order.tx_hash.as_deref().unwrap_or(""),
                recipient_addr,
                payer_addr,
                order.expected_amount as u128,
            )
            .await
            {
                Ok(v) => {
                    match v {
                        crate::verifier::VerifyResult::Pending => {}
                        crate::verifier::VerifyResult::Failed(reason) => {
                            if let Err(resp) =
                                record_order_failed(&state.db, &order.id, reason.clone()).await
                            {
                                return resp;
                            }
                            order.status = OrderStatus::Failed;
                            order.failure_reason = Some(reason);
                        }
                        crate::verifier::VerifyResult::Ok {
                            paid_amount,
                            block_number,
                        } => {
                            let (download_token, expires_at) = match record_order_paid(
                                &state.db,
                                &order.id,
                                paid_amount,
                                block_number,
                            )
                            .await
                            {
                                Ok(v) => v,
                                Err(resp) => return resp,
                            };

                            // Only mutate the in-memory copy (used for the final response) after the write succeeded.
                            // (The heavy lifting was done by the helper.)
                            order.status = OrderStatus::Paid;
                            order.paid_amount = Some(
                                i64::try_from(paid_amount)
                                    .expect("record_order_paid validated this"),
                            );
                            order.block_number = Some(
                                i64::try_from(block_number)
                                    .expect("record_order_paid validated this"),
                            );
                            order.download_token = Some(download_token);
                            order.token_expires_at = Some(expires_at);
                            order.paid_at = Some(chrono::Utc::now().timestamp());
                        }
                    }
                }
                Err(e) => {
                    // Garbage/invalid tx_hash or verifier failure (e.g. receipt null on wrong chain).
                    // Mark failed so the order is not trapped in 'submitted' forever.
                    let reason = format!("tx verification failed: {}", e);
                    if let Err(resp) =
                        record_order_failed(&state.db, &order.id, reason.clone()).await
                    {
                        return resp;
                    }
                    order.status = OrderStatus::Failed;
                    order.failure_reason = Some(reason);
                }
            }
        }
    }

    HttpResponse::Ok().json(order_status_json(&order))
}

// ==============================================================================
// Private helpers
//
// load_order: thin DB accessor
// generate_download_token: pure token minting (OsRng)
// record_order_* : the deduplicated paid/failed transition logic (with proper
//                  error handling and 500-on-persist guards)
// ==============================================================================

async fn load_order(db: &sqlx::SqlitePool, id: &str) -> Result<Option<Order>, sqlx::Error> {
    sqlx::query_as("SELECT * FROM orders WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

/// Generates a one-time-use 256-bit download token (32 random bytes, hex encoded).
/// Uses OsRng for cryptographic quality (never `thread_rng` or predictable source).
fn generate_download_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

// Small helpers to deduplicate the paid/failure state transitions (used by both
// submit_tx and get_order). Extracted because the logic was repeated nearly
// verbatim; improves maintainability without adding public API.
async fn record_order_failed(
    db: &sqlx::SqlitePool,
    order_id: &str,
    reason: String,
) -> Result<(), HttpResponse> {
    if let Err(e) = sqlx::query("UPDATE orders SET status = ?, failure_reason = ? WHERE id = ?")
        .bind(OrderStatus::Failed.as_str())
        .bind(&reason)
        .bind(order_id)
        .execute(db)
        .await
    {
        error!(
            "failed to persist failed status for order {}: {}",
            order_id, e
        );
        return Err(HttpResponse::InternalServerError().json(serde_json::json!({
            "error": "internal_error",
            "message": "failed to persist order state"
        })));
    }
    Ok(())
}

async fn record_order_paid(
    db: &sqlx::SqlitePool,
    order_id: &str,
    paid_amount: u128,
    block_number: u64,
) -> Result<(String, i64), HttpResponse> {
    let download_token = generate_download_token();
    let now = chrono::Utc::now().timestamp();
    let expires_at = now + chain::DOWNLOAD_TOKEN_EXPIRY_SECS;

    let paid_i = match i64::try_from(paid_amount) {
        Ok(v) => v,
        Err(_) => {
            error!(
                "paid_amount {} overflows i64 for order {}",
                paid_amount, order_id
            );
            return Err(HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "amount overflow"
            })));
        }
    };
    let block_i = match i64::try_from(block_number) {
        Ok(v) => v,
        Err(_) => {
            error!(
                "block_number {} overflows i64 for order {}",
                block_number, order_id
            );
            return Err(HttpResponse::InternalServerError().json(serde_json::json!({
                "error": "internal_error",
                "message": "block number overflow"
            })));
        }
    };

    if let Err(e) = sqlx::query(
        r#"
        UPDATE orders SET
            status = ?,
            paid_amount = ?,
            block_number = ?,
            download_token = ?,
            token_expires_at = ?,
            paid_at = ?
        WHERE id = ?
        "#,
    )
    .bind(OrderStatus::Paid.as_str())
    .bind(paid_i)
    .bind(block_i)
    .bind(&download_token)
    .bind(expires_at)
    .bind(now)
    .bind(order_id)
    .execute(db)
    .await
    {
        error!(
            "failed to persist paid state + token for order {}: {}",
            order_id, e
        );
        return Err(HttpResponse::InternalServerError().json(serde_json::json!({
            "error": "internal_error",
            "message": "failed to persist order state"
        })));
    }

    Ok((download_token, expires_at))
}
