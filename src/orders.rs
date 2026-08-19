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

use crate::chain::{self, Rail};
use crate::verifier::VerifyResult;
use crate::AppState;

/// Shared rail-bound verify for submit-tx and poll (rail accepted set — KTD3/KTD4).
///
/// Uses the rail's accepted set per KTD3/KTD4 (not `order.token_contract` exclusively),
/// so pending orders created before this ships are payable with USDT.
async fn verify_order_on_rail(
    client: &reqwest::Client,
    rail: &Rail,
    recipient: Address,
    payer: Address,
    tx_hash: &str,
    check_chain_id: bool,
) -> Result<VerifyResult, anyhow::Error> {
    crate::verifier::verify_tx(
        client,
        &rail.rpc_url,
        tx_hash,
        recipient,
        payer,
        &rail.tokens,
        rail.min_confirmations,
        rail.chain_id,
        check_chain_id,
    )
    .await
}

/// `GET /api/rails` — enabled payment rails for the frontend shortlist.
///
/// Each rail advertises `kind` / `address_format` / `signing` so the next
/// frontend can branch on `kind` rather than `chain_id` (KTD2). EVM rails
/// are `kind=evm`, `address_format=evm_hex`, `signing=eip191`; Tron is
/// `kind=tron`, `address_format=t_base58`, `signing=tip191` (KTD2). Tron is
/// appended last when the slot is enabled (EVM preference order is preserved)
/// and its `tokens` is USDT-only as `T…` (KTD3).
#[get("/api/rails")]
pub async fn list_rails(state: web::Data<AppState>) -> impl Responder {
    let mut rails: Vec<serde_json::Value> = state
        .rails
        .values()
        .map(|r| {
            serde_json::json!({
                "chain_id": r.chain_id,
                "name": r.name,
                "tokens": rail_tokens_json(r),
                "kind": "evm",
                "address_format": "evm_hex",
                "signing": "eip191",
            })
        })
        .collect();
    // Stable order: Base, Arbitrum, BNB, Ethereum (product preference-ish for display)
    rails.sort_by_key(|v| {
        let id = v["chain_id"].as_u64().unwrap_or(0);
        chain::RAIL_PREFERENCE_ORDER
            .iter()
            .position(|&c| c == id)
            .unwrap_or(99)
    });
    if let Some(tron) = &state.tron_rail {
        rails.push(serde_json::json!({
            "chain_id": tron.chain_id,
            "name": tron.name,
            "tokens": tron.tokens.iter().map(token_json).collect::<Vec<_>>(),
            "kind": "tron",
            "address_format": "t_base58",
            "signing": "tip191",
        }));
    }
    HttpResponse::Ok().json(serde_json::json!({ "rails": rails }))
}

/// Request body for `POST /api/orders`.
#[derive(Deserialize)]
pub struct CreateOrderRequest {
    wallet_address: String,
    /// EVM chain id for the payment rail (must be an enabled shortlist rail).
    chain_id: u64,
    /// Target platform for the paid file (`linux` | `windows`, case-insensitive; `win`/`lin`/`""` tolerated).
    /// Optional at serde level — missing defaults to `linux` with a warn log (KTD2, rollout safety).
    #[serde(default)]
    platform: Option<String>,
}

/// Successful response for order creation (201).
/// Contains everything the buyer needs to construct and sign the stable transfer (KTD2).
/// `kind` / `address_format` / `signing` let the next frontend branch on Tron vs EVM (KTD2).
#[derive(Serialize)]
pub struct CreateOrderResponse {
    order_id: String,
    recipient: String,
    token_contract: String,
    chain_id: u64,
    /// Product price in micro-USD (always 6-decimal accounting: 50_000_000 = $50).
    amount_micros: i64,
    /// Token raw amount for `transfer` on this rail (string — 18-decimal values exceed JSON/i64 safely).
    amount_raw: String,
    /// ERC-20 decimals for `token_contract` on this rail.
    decimals: u8,
    amount_display: String,
    sign_message: String,
    platform: String,
    tokens: Vec<serde_json::Value>,
    kind: String,
    address_format: String,
    signing: String,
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
    #[allow(dead_code)]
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
    /// Payment rail chain id (Base 8453, etc.).
    pub chain_id: i64,
    /// Official USDC contract for this order's rail (denormalized at create).
    #[allow(dead_code)]
    pub token_contract: Option<String>,
    /// Bound platform for the paid file (`linux` | `windows`, normalized lowercase).
    pub platform: String,
    /// Which official token actually paid (KTD5). Null until paid.
    pub paid_token_symbol: Option<String>,
    pub paid_token_contract: Option<String>,
}

/// Download availability derived from an order row (single source of truth for API + download handler).
pub(crate) struct DownloadInfo {
    pub available: bool,
    pub remaining: i64,
    pub token: Option<String>,
}

pub(crate) fn download_info(order: &Order) -> DownloadInfo {
    let now = chrono::Utc::now().timestamp();
    let expired = order.token_expires_at.is_none_or(|exp| now > exp);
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

/// Normalize a raw platform string to canonical `linux` | `windows`.
///
/// Trims + lowercases. Accepts `windows`/`win` → `windows`, `linux`/`lin`/`""` (empty/whitespace) → `linux`.
/// Unknown values → `None`. Shared by `POST /api/orders` and `GET /api/download`.
pub(crate) fn normalize_platform(raw: &str) -> Option<String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "linux" | "lin" => Some("linux".to_string()),
        "windows" | "win" => Some("windows".to_string()),
        _ => None,
    }
}

fn order_status_json(order: &Order) -> serde_json::Value {
    order_status_json_with_progress(order, None)
}

/// Per-token advertised entry (KTD2/KTD6).
fn token_json(t: &chain::AcceptedToken) -> serde_json::Value {
    serde_json::json!({
        "symbol": t.symbol,
        "contract": t.contract,
        "decimals": t.decimals,
        "amount_raw": t.expected_token_raw_str(),
    })
}

fn rail_tokens_json(rail: &Rail) -> Vec<serde_json::Value> {
    rail.tokens.iter().map(token_json).collect()
}

fn paid_micros(rail: &Rail, paid_contract: &str, paid_amount: u128) -> i64 {
    let decimals = rail
        .token_by_contract(paid_contract)
        .map(|t| t.decimals)
        .unwrap_or(rail.decimals);
    chain::token_raw_to_product_micros(paid_amount, decimals)
}

/// Optional confirmation progress while status is still `submitted` (poll path).
fn order_status_json_with_progress(
    order: &Order,
    progress: Option<(Option<u64>, u64)>,
) -> serde_json::Value {
    let info = download_info(order);
    let mut v = serde_json::json!({
        "order_id": order.id,
        "status": order.status,
        "download_token": info.token,
        "download_available": info.available,
        "downloads_remaining": info.remaining,
        "chain_id": order.chain_id,
        "platform": order.platform,
        "paid_token_symbol": order.paid_token_symbol,
        "paid_token_contract": order.paid_token_contract,
    });
    if let Some((confirmations, required)) = progress {
        if let Some(obj) = v.as_object_mut() {
            obj.insert(
                "confirmations".into(),
                match confirmations {
                    Some(c) => serde_json::json!(c),
                    None => serde_json::Value::Null,
                },
            );
            obj.insert("confirmations_required".into(), serde_json::json!(required));
        }
    }
    v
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
/// Product amount is fixed micro-USD (`EXPECTED_AMOUNT_MICROS`); token raw amount
/// depends on the rail's USDC decimals (6 on Circle rails, 18 on BNB peg).
#[post("/api/orders")]
pub async fn create_order(
    body: web::Json<CreateOrderRequest>,
    state: web::Data<AppState>,
) -> impl Responder {
    let is_tron_create = crate::tron::is_tron_chain_id(body.chain_id);
    // Tron path validates T… checksum (never lowercases); EVM path validates 0x hex.
    if is_tron_create {
        if !crate::tron::validate_tron_address(&body.wallet_address) {
            return HttpResponse::BadRequest().json(serde_json::json!({
                "error": "invalid_wallet_address",
                "message": "wallet_address must be a valid Tron Base58Check T address"
            }));
        }
        if state.tron_rail_for_chain(body.chain_id).is_none() {
            return HttpResponse::BadRequest().json(serde_json::json!({
                "error": "unsupported_chain",
                "message": "chain_id is not an enabled payment rail"
            }));
        }
    } else {
        if !validate_wallet_address(&body.wallet_address) {
            return HttpResponse::BadRequest().json(serde_json::json!({
                "error": "invalid_wallet_address",
                "message": "wallet_address must be 0x followed by exactly 40 hex characters"
            }));
        }
        let Some(_rail) = state.rail(body.chain_id) else {
            return HttpResponse::BadRequest().json(serde_json::json!({
                "error": "unsupported_chain",
                "message": "chain_id is not an enabled payment rail"
            }));
        };
    }

    // For Tron keep verbatim T… (case-sensitive, never lowercased — KTD3); for EVM lowercase 0x.
    let is_tron_wallet = crate::tron::is_tron_chain_id(body.chain_id);
    let wallet_address = if is_tron_wallet {
        body.wallet_address.clone()
    } else {
        body.wallet_address.to_lowercase()
    };
    let id = uuid::Uuid::new_v4().to_string();
    let expected_amount: i64 = chain::EXPECTED_AMOUNT_MICROS as i64;

    // Platform normalization — missing defaults to linux with warn (KTD2); win/lin/"" tolerated (KTD5).
    let raw_platform = body.platform.as_deref().unwrap_or("");
    let is_missing = body.platform.is_none();
    let platform = match normalize_platform(raw_platform) {
        Some(p) => {
            if is_missing {
                tracing::warn!(
                    "create_order missing platform, defaulting to linux id={}",
                    id
                );
            }
            p
        }
        None => {
            return HttpResponse::BadRequest().json(serde_json::json!({
                "error": "invalid_platform",
                "message": format!("unknown platform '{}'; use linux or windows", raw_platform)
            }));
        }
    };

    // Gate windows orders when windows binary is not configured — fail fast before payment (KTD4, product-lens #4).
    if platform == "windows" && state.binary_path_windows.is_none() {
        return HttpResponse::ServiceUnavailable().json(serde_json::json!({
            "error": "platform_unavailable",
            "message": "Windows build is not configured on this server"
        }));
    }
    let is_tron = crate::tron::is_tron_chain_id(body.chain_id);
    let (
        token_contract,
        chain_id_persist,
        recipient,
        kind,
        address_format,
        signing,
        tokens_for_response,
        decimals,
        amount_raw,
    ) = if is_tron {
        let tron = state
            .tron_rail_for_chain(body.chain_id)
            .expect("tron existence checked above");
        (
            tron.usdt_contract.clone(),
            tron.chain_id as i64,
            tron.recipient.clone(),
            "tron".to_string(),
            "t_base58".to_string(),
            "tip191".to_string(),
            tron.tokens.iter().map(token_json).collect::<Vec<_>>(),
            tron.decimals,
            tron.tokens[0].expected_token_raw_str(),
        )
    } else {
        let rail = state
            .rail(body.chain_id)
            .expect("rail existence checked above");
        (
            rail.usdc.clone(),
            rail.chain_id as i64,
            state.recipient.clone(),
            "evm".to_string(),
            "evm_hex".to_string(),
            "eip191".to_string(),
            rail_tokens_json(rail),
            rail.decimals,
            rail.expected_token_raw_str(),
        )
    };
    let created_at = chrono::Utc::now().timestamp();
    let sign_message = format!("aspera order {}", id);
    let chain_id = chain_id_persist;

    let insert_result = sqlx::query(
        r#"
        INSERT INTO orders (id, wallet_address, expected_amount, status, created_at, chain_id, token_contract, platform)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?)
        "#,
    )
    .bind(&id)
    .bind(&wallet_address)
    .bind(expected_amount)
    .bind(OrderStatus::Pending.as_str())
    .bind(created_at)
    .bind(chain_id)
    .bind(&token_contract)
    .bind(&platform)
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
        "order created id={} wallet={} amount={} chain_id={} platform={}",
        id, wallet_address, expected_amount, chain_id, platform
    );

    let response = CreateOrderResponse {
        order_id: id,
        recipient,
        token_contract,
        chain_id: body.chain_id,
        amount_micros: expected_amount,
        amount_raw,
        decimals,
        amount_display: chain::EXPECTED_AMOUNT_DISPLAY.to_string(),
        sign_message,
        platform,
        tokens: tokens_for_response,
        kind,
        address_format,
        signing,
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

    let sign_message = format!("aspera order {}", order.id);
    let is_tron_order = crate::tron::is_tron_chain_id(order.chain_id as u64);
    if is_tron_order {
        let recovered = match crate::signature::recover_tron_signer(&sign_message, &body.signature)
        {
            Ok(addr) => addr,
            Err(_) => {
                return HttpResponse::Unauthorized().json(serde_json::json!({
                    "error": "invalid_signature",
                    "message": "signature recovery failed"
                }));
            }
        };
        // Tron product identity is verbatim T… (case-sensitive checksum) — never lowercased (KTD3)
        if recovered != order.wallet_address {
            return HttpResponse::Unauthorized().json(serde_json::json!({
                "error": "signature_mismatch",
                "message": "recovered signer does not match order wallet_address"
            }));
        }
    } else {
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
    }

    info!("signature verified id={}", order.id);

    let tx_hash = body.tx_hash.to_lowercase();

    info!("submit-tx received id={} tx_hash={}", order_id, tx_hash);

    // 3. Resolve rail *before* CAS so a disabled rail never burns a tx_hash.
    // Tron uses its own slot and verify path (KTD1, KTD6); EVM uses the rails map.
    if is_tron_order {
        if state.tron_rail_for_chain(order.chain_id as u64).is_none() {
            return HttpResponse::ServiceUnavailable().json(serde_json::json!({
                "error": "rail_unavailable",
                "message": "payment network for this order is not enabled; contact support if you already paid"
            }));
        }
    } else {
        let Some(_rail_check) = state.rail(order.chain_id as u64) else {
            return HttpResponse::ServiceUnavailable().json(serde_json::json!({
                "error": "rail_unavailable",
                "message": "payment network for this order is not enabled; contact support if you already paid"
            }));
        };
    }

    // 4. CAS to submitted (UNIQUE on tx_hash + status guard gives 409 on replay)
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
                db_err.message().contains("UNIQUE") || db_err.code().is_some_and(|c| c == "2067")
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

    // 5. Inline verify on the order's rail (check_chain_id on submit only).
    // Tron: solidified Transfer-log via Tron JSON-RPC (KTD6); EVM: head confirmations.
    let verify_result = if is_tron_order {
        let tron = state
            .tron_rail_for_chain(order.chain_id as u64)
            .expect("tron existence checked before CAS");
        let payer_bytes = match crate::tron::tron_address_to_bytes(&order.wallet_address) {
            Ok(b) => b,
            Err(_) => {
                return HttpResponse::InternalServerError().json(serde_json::json!({
                    "error": "internal_error",
                    "message": "corrupt wallet address in order"
                }));
            }
        };
        let client = state.http_client.clone();
        match crate::tron_verify::verify_tron_tx(
            &client,
            &tron.rpc_url,
            tron.tron_pro_api_key.as_deref(),
            &tx_hash,
            tron.recipient_bytes,
            payer_bytes,
            &tron.tokens,
            tron.chain_id,
            true,
        )
        .await
        {
            Ok(v) => v,
            Err(e) => {
                error!(
                    "verifier error for order {} tx {}: {}",
                    order.id, tx_hash, e
                );
                return HttpResponse::ServiceUnavailable().json(serde_json::json!({
                    "error": "rpc_error",
                    "message": "temporary failure verifying transaction"
                }));
            }
        }
    } else {
        let rail = state
            .rail(order.chain_id as u64)
            .expect("rail existence checked before CAS");
        let recipient_addr = state.recipient_address;
        let wallet_addr: Address = match order.wallet_address.parse() {
            Ok(a) => a,
            Err(_) => {
                return HttpResponse::InternalServerError().json(serde_json::json!({
                    "error": "internal_error",
                    "message": "corrupt wallet address in order"
                }));
            }
        };
        let client = state.http_client.clone();
        match verify_order_on_rail(&client, rail, recipient_addr, wallet_addr, &tx_hash, true).await
        {
            Ok(v) => v,
            Err(e) => {
                error!(
                    "verifier error for order {} tx {}: {}",
                    order.id, tx_hash, e
                );
                return HttpResponse::ServiceUnavailable().json(serde_json::json!({
                    "error": "rpc_error",
                    "message": "temporary failure verifying transaction"
                }));
            }
        }
    };

    info!(
        "verifier result id={} variant={:?}",
        order.id, verify_result
    );

    match verify_result {
        crate::verifier::VerifyResult::Pending {
            confirmations,
            required,
        } => {
            // 5. Still pending -> 202, stay submitted for polling
            HttpResponse::Accepted().json(serde_json::json!({
                "status": OrderStatus::Submitted.as_str(),
                "message": "tx not yet confirmed",
                "confirmations": confirmations,
                "confirmations_required": required,
                "chain_id": order.chain_id,
                "platform": order.platform,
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
            paid_symbol,
            paid_contract,
        } => {
            let paid_audit = if is_tron_order {
                let tron = state
                    .tron_rail_for_chain(order.chain_id as u64)
                    .expect("tron existence checked");
                let decimals = tron
                    .tokens
                    .iter()
                    .find(|t| t.contract == paid_contract)
                    .map(|t| t.decimals)
                    .unwrap_or(tron.decimals);
                chain::token_raw_to_product_micros(paid_amount, decimals)
            } else {
                let rail = state
                    .rail(order.chain_id as u64)
                    .expect("rail existence checked");
                paid_micros(rail, &paid_contract, paid_amount)
            };
            let (download_token, expires_at) = match record_order_paid(
                &state.db,
                &order.id,
                paid_audit,
                block_number,
                &paid_symbol,
                &paid_contract,
            )
            .await
            {
                Ok(v) => v,
                Err(resp) => return resp,
            };
            info!(
                "order paid id={} paid_token={} paid_token_raw={} paid_micros={} block_number={}",
                order.id, paid_symbol, paid_amount, paid_audit, block_number
            );
            HttpResponse::Ok().json(serde_json::json!({
                "status": OrderStatus::Paid.as_str(),
                "download_token": download_token,
                "expires_at": expires_at,
                "download_available": true,
                "downloads_remaining": chain::DOWNLOAD_MAX_ATTEMPTS,
                "platform": order.platform,
                "paid_token_symbol": paid_symbol,
                "paid_token_contract": paid_contract,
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
        let is_tron_poll = crate::tron::is_tron_chain_id(order.chain_id as u64);
        if is_tron_poll {
            // Tron poll: solidified verify via Tron JSON-RPC (KTD6), same Transfer matcher (R3).
            let tron_opt = state.tron_rail_for_chain(order.chain_id as u64);
            let Some(tron) = tron_opt else {
                let reason = format!(
                    "payment network chain_id={} is not enabled; contact support with order id",
                    order.chain_id
                );
                if let Err(resp) = record_order_failed(&state.db, &order.id, reason.clone()).await {
                    return resp;
                }
                order.status = OrderStatus::Failed;
                order.failure_reason = Some(reason);
                return HttpResponse::Ok().json(order_status_json(&order));
            };
            let payer_bytes = match crate::tron::tron_address_to_bytes(&order.wallet_address) {
                Ok(b) => b,
                Err(_) => {
                    return HttpResponse::InternalServerError().json(serde_json::json!({
                        "error": "internal_error",
                        "message": "corrupt wallet address in order"
                    }));
                }
            };
            let client = state.http_client.clone();
            let mut progress: Option<(Option<u64>, u64)> = None;
            match crate::tron_verify::verify_tron_tx(
                &client,
                &tron.rpc_url,
                tron.tron_pro_api_key.as_deref(),
                order.tx_hash.as_deref().unwrap_or(""),
                tron.recipient_bytes,
                payer_bytes,
                &tron.tokens,
                tron.chain_id,
                false,
            )
            .await
            {
                Ok(v) => match v {
                    VerifyResult::Pending {
                        confirmations,
                        required,
                    } => {
                        progress = Some((confirmations, required));
                    }
                    VerifyResult::Failed(reason) => {
                        if let Err(resp) =
                            record_order_failed(&state.db, &order.id, reason.clone()).await
                        {
                            return resp;
                        }
                        order.status = OrderStatus::Failed;
                        order.failure_reason = Some(reason);
                    }
                    VerifyResult::Ok {
                        paid_amount,
                        block_number,
                        paid_symbol,
                        paid_contract,
                    } => {
                        let decimals = tron
                            .tokens
                            .iter()
                            .find(|t| t.contract == paid_contract)
                            .map(|t| t.decimals)
                            .unwrap_or(tron.decimals);
                        let paid_audit = chain::token_raw_to_product_micros(paid_amount, decimals);
                        let (download_token, expires_at) = match record_order_paid(
                            &state.db,
                            &order.id,
                            paid_audit,
                            block_number,
                            &paid_symbol,
                            &paid_contract,
                        )
                        .await
                        {
                            Ok(v) => v,
                            Err(resp) => return resp,
                        };

                        order.status = OrderStatus::Paid;
                        order.paid_amount = Some(paid_audit);
                        order.block_number = Some(
                            i64::try_from(block_number).expect("record_order_paid validated this"),
                        );
                        order.download_token = Some(download_token);
                        order.token_expires_at = Some(expires_at);
                        order.paid_at = Some(chrono::Utc::now().timestamp());
                        order.paid_token_symbol = Some(paid_symbol.clone());
                        order.paid_token_contract = Some(paid_contract.clone());
                        info!(
                            "order paid (poll) id={} paid_token={} paid_token_raw={} paid_micros={} block_number={}",
                            order.id, paid_symbol, paid_amount, paid_audit, block_number
                        );
                    }
                },
                Err(e) => {
                    error!(
                        "verifier transport error on poll id={} tx={:?}: {}",
                        order.id, order.tx_hash, e
                    );
                }
            }

            return HttpResponse::Ok().json(order_status_json_with_progress(&order, progress));
        } else {
            // EVM poll: existing head-confirmation path, unchanged (R12, R13).
            let client = state.http_client.clone();
            let recipient_addr = state.recipient_address;
            let payer_addr = match order.wallet_address.parse::<Address>() {
                Ok(a) => a,
                Err(_) => {
                    return HttpResponse::InternalServerError().json(serde_json::json!({
                        "error": "internal_error",
                        "message": "corrupt wallet address in order"
                    }));
                }
            };

            let Some(rail) = state.rail(order.chain_id as u64) else {
                // Rail disabled after payment: do not leave forever-submitted with no path.
                // Permanent operational failure (not a transient RPC blip).
                let reason = format!(
                    "payment network chain_id={} is not enabled; contact support with order id",
                    order.chain_id
                );
                if let Err(resp) = record_order_failed(&state.db, &order.id, reason.clone()).await {
                    return resp;
                }
                order.status = OrderStatus::Failed;
                order.failure_reason = Some(reason);
                return HttpResponse::Ok().json(order_status_json(&order));
            };

            let mut progress: Option<(Option<u64>, u64)> = None;
            match verify_order_on_rail(
                &client,
                rail,
                recipient_addr,
                payer_addr,
                order.tx_hash.as_deref().unwrap_or(""),
                false,
            )
            .await
            {
                Ok(v) => match v {
                    VerifyResult::Pending {
                        confirmations,
                        required,
                    } => {
                        progress = Some((confirmations, required));
                    }
                    VerifyResult::Failed(reason) => {
                        // Business failure only (reverted, underpay, wrong payer, etc.).
                        if let Err(resp) =
                            record_order_failed(&state.db, &order.id, reason.clone()).await
                        {
                            return resp;
                        }
                        order.status = OrderStatus::Failed;
                        order.failure_reason = Some(reason);
                    }
                    VerifyResult::Ok {
                        paid_amount,
                        block_number,
                        paid_symbol,
                        paid_contract,
                    } => {
                        let paid_audit = paid_micros(rail, &paid_contract, paid_amount);
                        let (download_token, expires_at) = match record_order_paid(
                            &state.db,
                            &order.id,
                            paid_audit,
                            block_number,
                            &paid_symbol,
                            &paid_contract,
                        )
                        .await
                        {
                            Ok(v) => v,
                            Err(resp) => return resp,
                        };

                        order.status = OrderStatus::Paid;
                        order.paid_amount = Some(paid_audit);
                        order.block_number = Some(
                            i64::try_from(block_number).expect("record_order_paid validated this"),
                        );
                        order.download_token = Some(download_token);
                        order.token_expires_at = Some(expires_at);
                        order.paid_at = Some(chrono::Utc::now().timestamp());
                        order.paid_token_symbol = Some(paid_symbol.clone());
                        order.paid_token_contract = Some(paid_contract.clone());
                        info!(
                            "order paid (poll) id={} paid_token={} paid_token_raw={} paid_micros={} block_number={}",
                            order.id, paid_symbol, paid_amount, paid_audit, block_number
                        );
                    }
                },
                Err(e) => {
                    // Transient RPC / transport errors: stay submitted so the next poll can retry.
                    // Never burn a paid tx as Failed here (submit path already treats RPC as retryable).
                    error!(
                        "verifier transport error on poll id={} tx={:?}: {}",
                        order.id, order.tx_hash, e
                    );
                }
            }

            return HttpResponse::Ok().json(order_status_json_with_progress(&order, progress));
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
    paid_amount_micros: i64,
    block_number: u64,
    paid_token_symbol: &str,
    paid_token_contract: &str,
) -> Result<(String, i64), HttpResponse> {
    let download_token = generate_download_token();
    let now = chrono::Utc::now().timestamp();
    let expires_at = now + chain::DOWNLOAD_TOKEN_EXPIRY_SECS;

    let paid_i = paid_amount_micros;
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
            paid_at = ?,
            paid_token_symbol = ?,
            paid_token_contract = ?
        WHERE id = ?
        "#,
    )
    .bind(OrderStatus::Paid.as_str())
    .bind(paid_i)
    .bind(block_i)
    .bind(&download_token)
    .bind(expires_at)
    .bind(now)
    .bind(paid_token_symbol)
    .bind(paid_token_contract)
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

#[cfg(test)]
mod tests {
    use super::normalize_platform;

    #[test]
    fn normalize_platform_empty_and_whitespace_is_linux() {
        assert_eq!(normalize_platform(""), Some("linux".to_string()));
        assert_eq!(normalize_platform("  "), Some("linux".to_string()));
        assert_eq!(normalize_platform("\t\n"), Some("linux".to_string()));
    }

    #[test]
    fn normalize_platform_linux_aliases() {
        assert_eq!(normalize_platform("linux"), Some("linux".to_string()));
        assert_eq!(normalize_platform("lin"), Some("linux".to_string()));
        assert_eq!(normalize_platform("LIN"), Some("linux".to_string()));
        assert_eq!(normalize_platform("  Linux  "), Some("linux".to_string()));
        assert_eq!(normalize_platform("LiN"), Some("linux".to_string()));
    }

    #[test]
    fn normalize_platform_windows_aliases() {
        assert_eq!(normalize_platform("windows"), Some("windows".to_string()));
        assert_eq!(normalize_platform("win"), Some("windows".to_string()));
        assert_eq!(normalize_platform("WIN"), Some("windows".to_string()));
        assert_eq!(
            normalize_platform("  Windows  "),
            Some("windows".to_string())
        );
        assert_eq!(normalize_platform("Win"), Some("windows".to_string()));
    }

    #[test]
    fn normalize_platform_invalid() {
        assert_eq!(normalize_platform("macos"), None);
        assert_eq!(normalize_platform("ubuntu"), None);
        assert_eq!(normalize_platform("windows "), Some("windows".to_string())); // trim handles trailing
        assert_eq!(normalize_platform(" windows x"), None);
    }

    #[test]
    fn normalize_platform_trim_handling() {
        assert_eq!(
            normalize_platform("  windows  "),
            Some("windows".to_string())
        );
        assert_eq!(normalize_platform("  linux  "), Some("linux".to_string()));
        assert_eq!(normalize_platform("  lin  "), Some("linux".to_string()));
        assert_eq!(normalize_platform("  win  "), Some("windows".to_string()));
    }

    #[tokio::test]
    async fn paid_token_columns_migrated_and_old_rows_load() {
        let pool = crate::db::init_db("sqlite::memory:")
            .await
            .expect("init memory db");
        let row: (String,) =
            sqlx::query_as("SELECT sql FROM sqlite_master WHERE type='table' AND name='orders'")
                .fetch_one(&pool)
                .await
                .expect("fetch sql");
        let sql = row.0;
        assert!(
            sql.contains("paid_token_symbol"),
            "paid_token_symbol missing: {sql}"
        );
        assert!(
            sql.contains("paid_token_contract"),
            "paid_token_contract missing: {sql}"
        );
        // Old INSERT without paid_token_* still works (nullable) and SELECT * maps to None.
        sqlx::query(
            "INSERT INTO orders (id, wallet_address, expected_amount, status, created_at, chain_id, token_contract, platform) VALUES ('old-row', '0x1111111111111111111111111111111111111111', 50000000, 'pending', 0, 8453, '0x833589fcd6edb6e08f4c7c32d4f71b54bda02913', 'linux')"
        )
        .execute(&pool)
        .await
        .expect("insert old row");
        let order: super::Order = sqlx::query_as("SELECT * FROM orders WHERE id = 'old-row'")
            .fetch_one(&pool)
            .await
            .expect("select old row");
        assert_eq!(order.paid_token_symbol, None);
        assert_eq!(order.paid_token_contract, None);
        // Writing paid identity works and round-trips.
        super::record_order_paid(&pool, "old-row", 50_000_000, 42, "USDT", "0xfde4c96c8593536e31f229ea8f37b2ada2699bb2")
            .await
            .expect("record paid should succeed (test helper returns HttpResponse on err, unwrap ok variant)");
        let paid: super::Order = sqlx::query_as("SELECT * FROM orders WHERE id = 'old-row'")
            .fetch_one(&pool)
            .await
            .expect("select paid row");
        assert_eq!(paid.status, super::OrderStatus::Paid);
        assert_eq!(paid.paid_token_symbol.as_deref(), Some("USDT"));
        assert_eq!(
            paid.paid_token_contract.as_deref(),
            Some("0xfde4c96c8593536e31f229ea8f37b2ada2699bb2")
        );
        assert!(paid.download_token.is_some());
        // Status JSON exposes paid identity when paid.
        let v = super::order_status_json(&paid);
        assert_eq!(v["paid_token_symbol"], serde_json::json!("USDT"));
        assert_eq!(
            v["paid_token_contract"],
            serde_json::json!("0xfde4c96c8593536e31f229ea8f37b2ada2699bb2")
        );
        // Pending still has nulls.
        sqlx::query(
            "INSERT INTO orders (id, wallet_address, expected_amount, status, created_at, chain_id, token_contract, platform) VALUES ('pending-row', '0x2222222222222222222222222222222222222222', 50000000, 'pending', 1, 8453, '0x833589fcd6edb6e08f4c7c32d4f71b54bda02913', 'linux')"
        )
        .execute(&pool)
        .await
        .expect("insert pending");
        let pending: super::Order = sqlx::query_as("SELECT * FROM orders WHERE id = 'pending-row'")
            .fetch_one(&pool)
            .await
            .expect("select pending");
        let pv = super::order_status_json(&pending);
        assert!(pv["paid_token_symbol"].is_null());
        assert!(pv["paid_token_contract"].is_null());
    }

    #[tokio::test]
    async fn migration_platform_column_exists_and_check_enforced() {
        // In-memory DB via db::init_db runs all migrations including 0004_platform.
        let pool = crate::db::init_db("sqlite::memory:")
            .await
            .expect("init memory db");
        // PRAGMA check: column exists with correct definition
        let row: (String,) =
            sqlx::query_as("SELECT sql FROM sqlite_master WHERE type='table' AND name='orders'")
                .fetch_one(&pool)
                .await
                .expect("fetch sql");
        let sql = row.0;
        assert!(
            sql.contains("platform TEXT NOT NULL DEFAULT 'linux'"),
            "platform column missing or wrong: {sql}"
        );
        assert!(
            sql.contains("CHECK(platform IN"),
            "CHECK constraint missing: {sql}"
        );

        // DEFAULT backfill: insert without platform → linux
        sqlx::query(
            "INSERT INTO orders (id, wallet_address, expected_amount, status, created_at, chain_id) VALUES ('test-default', '0x1111111111111111111111111111111111111111', 50000000, 'pending', 0, 8453)"
        )
        .execute(&pool)
        .await
        .expect("insert without platform");
        let platform: (String,) =
            sqlx::query_as("SELECT platform FROM orders WHERE id='test-default'")
                .fetch_one(&pool)
                .await
                .expect("fetch platform");
        assert_eq!(platform.0, "linux");

        // CHECK rejects invalid platform
        let err = sqlx::query(
            "INSERT INTO orders (id, wallet_address, expected_amount, status, created_at, chain_id, platform) VALUES ('test-bad', '0x2222222222222222222222222222222222222222', 50000000, 'pending', 0, 8453, 'macos')"
        )
        .execute(&pool)
        .await
        .expect_err("should reject macos");
        let msg = format!("{err}");
        assert!(
            msg.contains("CHECK") || msg.contains("constraint"),
            "wrong error for CHECK violation: {msg}"
        );
    }
}
