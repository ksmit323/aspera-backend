use actix_web::{get, post, web, HttpResponse, Responder};
use alloy_primitives::Address;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tracing::error;

use crate::chain;
use crate::AppState;

#[derive(Deserialize)]
pub struct CreateOrderRequest {
    wallet_address: String,
}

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

// Order and OrderStatus are declared per M2 spec (full table mapping + enum for status).
// They are used by later handlers (M5+); allow dead_code for this milestone.
#[allow(dead_code)]
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Order {
    pub id: String,
    pub wallet_address: String,
    pub expected_amount: i64,
    pub status: String,
    pub tx_hash: Option<String>,
    pub paid_amount: Option<i64>,
    pub block_number: Option<i64>,
    pub download_token: Option<String>,
    pub download_count: i64,
    pub token_expires_at: Option<i64>,
    pub created_at: i64,
    pub paid_at: Option<i64>,
    pub failure_reason: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderStatus {
    Pending,
    Submitted,
    Paid,
    Failed,
}

impl OrderStatus {
    #[allow(dead_code)]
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

pub fn validate_wallet_address(addr: &str) -> bool {
    addr.len() == 42 && addr.starts_with("0x") && addr[2..].chars().all(|c| c.is_ascii_hexdigit())
}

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
        VALUES (?, ?, ?, 'pending', ?)
        "#,
    )
    .bind(&id)
    .bind(&wallet_address)
    .bind(expected_amount)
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

    let response = CreateOrderResponse {
        order_id: id,
        recipient: state.recipient.clone(),
        token_contract: chain::USDC_BASE.to_string(),
        chain_id: chain::CHAIN_ID,
        amount_micros: expected_amount,
        amount_display: "50.00".to_string(),
        sign_message,
    };

    HttpResponse::Created().json(response)
}

// --- M5: submit-tx and polling handlers (wiring signature + verifier) ---
// Per PAYMENT_PLAN §3 exactly. Small helpers for token gen + load to avoid repetition
// while keeping logic concrete and focused. No extra modules or traits.

async fn load_order(db: &sqlx::SqlitePool, id: &str) -> Result<Option<Order>, sqlx::Error> {
    sqlx::query_as("SELECT * FROM orders WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

fn generate_download_token() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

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

    if order.status != "pending" {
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

    let tx_hash = body.tx_hash.to_lowercase();

    // 3. CAS to submitted (UNIQUE on tx_hash + status guard gives 409 on replay)
    let cas_result = sqlx::query(
        "UPDATE orders SET tx_hash = ?, status = 'submitted' WHERE id = ? AND status = 'pending'",
    )
    .bind(&tx_hash)
    .bind(&order.id)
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

    // 4. Inline verify (M4) — reuse the pooled client and pre-parsed recipient from AppState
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

    match verify_result {
        crate::verifier::VerifyResult::Pending => {
            // 5. Still pending -> 202, stay submitted for polling
            HttpResponse::Accepted().json(serde_json::json!({
                "status": "submitted",
                "message": "tx not yet mined"
            }))
        }
        crate::verifier::VerifyResult::Failed(reason) => {
            // 6. Terminal fail — persist the failure reason. If this write fails we return 500
            // so the caller does not think the order was successfully marked failed when it wasn't.
            if let Err(e) =
                sqlx::query("UPDATE orders SET status = 'failed', failure_reason = ? WHERE id = ?")
                    .bind(&reason)
                    .bind(&order.id)
                    .execute(&state.db)
                    .await
            {
                error!(
                    "failed to persist failed status for order {}: {}",
                    order.id, e
                );
                return HttpResponse::InternalServerError().json(serde_json::json!({
                    "error": "internal_error",
                    "message": "failed to persist order state"
                }));
            }

            HttpResponse::UnprocessableEntity().json(serde_json::json!({
                "status": "failed",
                "message": reason
            }))
        }
        crate::verifier::VerifyResult::Ok {
            paid_amount,
            block_number,
        } => {
            // 7. Success: mint 32-byte hex token, 24h expiry, mark paid.
            // The token is only returned (and thus usable) after the UPDATE succeeds.
            let download_token = generate_download_token();
            let now = chrono::Utc::now().timestamp();
            let expires_at = now + chain::DOWNLOAD_TOKEN_EXPIRY_SECS;

            let paid_i = match i64::try_from(paid_amount) {
                Ok(v) => v,
                Err(_) => {
                    error!(
                        "paid_amount {} overflows i64 for order {}",
                        paid_amount, order.id
                    );
                    return HttpResponse::InternalServerError().json(serde_json::json!({
                        "error": "internal_error",
                        "message": "amount overflow"
                    }));
                }
            };
            let block_i = match i64::try_from(block_number) {
                Ok(v) => v,
                Err(_) => {
                    error!(
                        "block_number {} overflows i64 for order {}",
                        block_number, order.id
                    );
                    return HttpResponse::InternalServerError().json(serde_json::json!({
                        "error": "internal_error",
                        "message": "block number overflow"
                    }));
                }
            };

            if let Err(e) = sqlx::query(
                r#"
                UPDATE orders SET
                    status = 'paid',
                    paid_amount = ?,
                    block_number = ?,
                    download_token = ?,
                    token_expires_at = ?,
                    paid_at = ?
                WHERE id = ?
                "#,
            )
            .bind(paid_i)
            .bind(block_i)
            .bind(&download_token)
            .bind(expires_at)
            .bind(now)
            .bind(&order.id)
            .execute(&state.db)
            .await
            {
                error!(
                    "failed to persist paid state + token for order {}: {}",
                    order.id, e
                );
                return HttpResponse::InternalServerError().json(serde_json::json!({
                    "error": "internal_error",
                    "message": "failed to persist order state"
                }));
            }

            HttpResponse::Ok().json(serde_json::json!({
                "status": "paid",
                "download_token": download_token,
                "expires_at": expires_at
            }))
        }
    }
}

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

    if order.status == "submitted" {
        // Re-verify on poll (exactly as specified for GET while submitted)
        // Use pooled client + pre-parsed recipient_address from AppState.
        let client = state.http_client.clone();
        let recipient_addr = state.recipient_address;
        if let Ok(payer_addr) = order.wallet_address.parse::<Address>() {
            if let Ok(v) = crate::verifier::verify_tx(
                &client,
                &state.rpc_url,
                order.tx_hash.as_deref().unwrap_or(""),
                recipient_addr,
                payer_addr,
                order.expected_amount as u128,
            )
            .await
            {
                match v {
                    crate::verifier::VerifyResult::Pending => {}
                    crate::verifier::VerifyResult::Failed(reason) => {
                        // Persist the failure. On write failure return 500 (do not claim we marked it failed).
                        if let Err(e) = sqlx::query(
                            "UPDATE orders SET status = 'failed', failure_reason = ? WHERE id = ?",
                        )
                        .bind(&reason)
                        .bind(&order.id)
                        .execute(&state.db)
                        .await
                        {
                            error!(
                                "failed to persist failed status for order {}: {}",
                                order.id, e
                            );
                            return HttpResponse::InternalServerError().json(serde_json::json!({
                                "error": "internal_error",
                                "message": "failed to persist order state"
                            }));
                        }
                        order.status = "failed".to_string();
                        order.failure_reason = Some(reason);
                    }
                    crate::verifier::VerifyResult::Ok {
                        paid_amount,
                        block_number,
                    } => {
                        let download_token = generate_download_token();
                        let now = chrono::Utc::now().timestamp();
                        let expires_at = now + chain::DOWNLOAD_TOKEN_EXPIRY_SECS;

                        let paid_i = match i64::try_from(paid_amount) {
                            Ok(v) => v,
                            Err(_) => {
                                error!(
                                    "paid_amount {} overflows i64 for order {}",
                                    paid_amount, order.id
                                );
                                return HttpResponse::InternalServerError().json(
                                    serde_json::json!({
                                        "error": "internal_error",
                                        "message": "amount overflow"
                                    }),
                                );
                            }
                        };
                        let block_i = match i64::try_from(block_number) {
                            Ok(v) => v,
                            Err(_) => {
                                error!(
                                    "block_number {} overflows i64 for order {}",
                                    block_number, order.id
                                );
                                return HttpResponse::InternalServerError().json(
                                    serde_json::json!({
                                        "error": "internal_error",
                                        "message": "block number overflow"
                                    }),
                                );
                            }
                        };

                        if let Err(e) = sqlx::query(
                            r#"
                            UPDATE orders SET
                                status = 'paid',
                                paid_amount = ?,
                                block_number = ?,
                                download_token = ?,
                                token_expires_at = ?,
                                paid_at = ?
                            WHERE id = ?
                            "#,
                        )
                        .bind(paid_i)
                        .bind(block_i)
                        .bind(&download_token)
                        .bind(expires_at)
                        .bind(now)
                        .bind(&order.id)
                        .execute(&state.db)
                        .await
                        {
                            error!(
                                "failed to persist paid state + token for order {}: {}",
                                order.id, e
                            );
                            return HttpResponse::InternalServerError().json(serde_json::json!({
                                "error": "internal_error",
                                "message": "failed to persist order state"
                            }));
                        }

                        // Only mutate the in-memory copy (used for the final response) after the write succeeded.
                        order.status = "paid".to_string();
                        order.paid_amount = Some(paid_i);
                        order.block_number = Some(block_i);
                        order.download_token = Some(download_token);
                        order.token_expires_at = Some(expires_at);
                        order.paid_at = Some(now);
                    }
                }
            }
        }
    }

    let download_token = if order.status == "paid" {
        order.download_token.clone()
    } else {
        None
    };

    HttpResponse::Ok().json(serde_json::json!({
        "order_id": order.id,
        "status": order.status,
        "download_token": download_token
    }))
}
