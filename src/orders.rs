use actix_web::{post, web, HttpResponse, Responder};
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
    let expected_amount: i64 = 50_000_000;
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
