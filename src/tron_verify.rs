//! Tron solidified Transfer-log verifier (U4, KTD6).
//!
//! Talks JSON-RPC `eth_getTransactionReceipt` + `eth_getBlockByNumber("finalized")`
//! (and optional `eth_chainId` on submit). Credit only when `tx_block <= finalized`.
//! Transfer matching reuses the same 20-byte qualify rules as EVM (`TRANSFER_TOPIC`,
//! three topics, contract in accepted set, `to`/`from` match, `value >= 50e6`).
//! Product identity stays `T…`; 20-byte wire form is compared at the RPC boundary (KTD3).
//!
//! Poll `Pending` uses `confirmations=0/1` or `1/1` once solidified — never
//! `eth_blockNumber` head depth. `walletsolidity` HTTP is a separate decoder (same
//! qualify rules) only if JSON-RPC logs cannot identify payer/recipient/USDT.
//! Do not parse HTTP bodies with the JSON-RPC decoder.

#![allow(dead_code)]

use alloy_primitives::Address;
use anyhow::{anyhow, bail, Result};
use ethabi::{decode, ParamType};
use serde::Deserialize;

use crate::chain::{AcceptedToken, TRANSFER_TOPIC};
use crate::verifier::VerifyResult;

/// Verify a Tron transfer tx via JSON-RPC solidified gate (KTD6).
///
/// - `expected_recipient` / `expected_payer` are 20-byte Tron wire bytes (drop `0x41`)
///   derived from the order's verbatim `T…` via `tron_address_to_bytes`.
/// - `accepted_tokens` for Tron is USDT-only (`T…` contract, 6 decimals, KTD3).
/// - `tron_pro_api_key` is sent as `TRON-PRO-API-KEY` when `Some` (KTD5).
/// - `check_chain_id` true adds an `eth_chainId` bind (submit path) — mismatch is `Failed`.
///
/// Returns `Pending { confirmations: Some(0/1), required: 1 }` until solidified,
/// `Failed` on revert or no qualifying log, `Ok` on the first qualifying log.
#[allow(clippy::too_many_arguments)]
pub async fn verify_tron_tx(
    client: &reqwest::Client,
    rpc_url: &str,
    tron_pro_api_key: Option<&str>,
    tx_hash: &str,
    expected_recipient: [u8; 20],
    expected_payer: [u8; 20],
    accepted_tokens: &[AcceptedToken],
    expected_chain_id: u64,
    check_chain_id: bool,
) -> Result<VerifyResult> {
    let tx_hash = if tx_hash.starts_with("0x") || tx_hash.starts_with("0X") {
        tx_hash.to_string()
    } else {
        format!("0x{}", tx_hash)
    };

    if check_chain_id {
        if let Ok(Some(chain_hex)) = tron_rpc_call::<String>(
            client,
            rpc_url,
            tron_pro_api_key,
            "eth_chainId",
            serde_json::json!([]),
        )
        .await
        {
            if let Ok(rpc_chain) = hex_to_u64(&chain_hex) {
                if rpc_chain != expected_chain_id {
                    return Ok(VerifyResult::Failed(format!(
                        "rpc chain_id {} does not match order chain {}",
                        rpc_chain, expected_chain_id
                    )));
                }
            }
        }
    }

    // 1. Receipt
    let receipt: Option<TxReceipt> = tron_rpc_call(
        client,
        rpc_url,
        tron_pro_api_key,
        "eth_getTransactionReceipt",
        serde_json::json!([tx_hash]),
    )
    .await?;

    let receipt = match receipt {
        Some(r) => r,
        None => {
            return Ok(VerifyResult::Pending {
                confirmations: Some(0),
                required: 1,
            });
        }
    };

    let status = receipt.status.as_deref().unwrap_or("0x0");
    if status != "0x1" && status != "0x01" {
        return Ok(VerifyResult::Failed("tx reverted".to_string()));
    }

    let tx_block = match &receipt.block_number {
        Some(bn) => hex_to_u64(bn)?,
        None => {
            return Ok(VerifyResult::Pending {
                confirmations: Some(0),
                required: 1,
            });
        }
    };

    // 2. Finalized block — solidification gate (KTD6). Do not use eth_blockNumber head.
    let finalized: Option<TronBlock> = tron_rpc_call(
        client,
        rpc_url,
        tron_pro_api_key,
        "eth_getBlockByNumber",
        serde_json::json!(["finalized", false]),
    )
    .await?;

    let finalized_num = match finalized.and_then(|b| b.number) {
        Some(n) => hex_to_u64(&n)?,
        None => {
            return Ok(VerifyResult::Pending {
                confirmations: Some(0),
                required: 1,
            });
        }
    };

    if tx_block > finalized_num {
        return Ok(VerifyResult::Pending {
            confirmations: Some(0),
            required: 1,
        });
    }

    // Solidified — 1/1 for poll progress (KTD6). Log matching does not run before this gate.
    let solid_confirmations = Some(1u64);
    let solid_required = 1u64;

    if accepted_tokens.is_empty() {
        return Ok(VerifyResult::Failed(
            "no matching USDC transfer in tx".to_string(),
        ));
    }

    // Pre-decode accepted contracts to 20 bytes once (T… → 20, 0x hex → 20).
    // Tron accepted set is USDT-only T… (KTD3); tolerate both forms for test helpers.
    let mut accepted_decoded: Vec<(&AcceptedToken, [u8; 20])> = Vec::new();
    for tok in accepted_tokens {
        if let Some(b) = token_contract_to_20(&tok.contract) {
            accepted_decoded.push((tok, b));
        }
    }

    for log in &receipt.logs {
        if log.topics.len() != 3 {
            continue;
        }
        if !log.topics[0].eq_ignore_ascii_case(TRANSFER_TOPIC) {
            continue;
        }
        let log_contract_bytes = match hex_to_20(&log.address) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let token = match accepted_decoded
            .iter()
            .find(|(_, b)| b == &log_contract_bytes)
        {
            Some((t, _)) => *t,
            None => continue,
        };
        let to = match topic_to_20(&log.topics[2]) {
            Ok(b) => b,
            Err(_) => continue,
        };
        if to != expected_recipient {
            continue;
        }
        let from = match topic_to_20(&log.topics[1]) {
            Ok(b) => b,
            Err(_) => continue,
        };
        if from != expected_payer {
            continue;
        }
        let Some(paid_amount) = decode_transfer_amount(&log.data) else {
            continue;
        };
        if paid_amount < token.expected_token_raw() {
            continue;
        }
        return Ok(VerifyResult::Ok {
            paid_amount,
            block_number: tx_block,
            paid_symbol: token.symbol.to_string(),
            paid_contract: token.contract.clone(),
        });
    }

    // Still solidified, but no log qualified — terminal Failed (not Pending).
    // Keep confirmations context? Tron poll contract says solidified is 1/1,
    // but Failed does not carry confirmations. For consistency with verifier's
    // pattern, Failed is terminal. Caller poll will have seen 0/1 until solid,
    // then Failed.
    let _ = (solid_confirmations, solid_required);
    Ok(VerifyResult::Failed(
        "no matching USDC transfer in tx".to_string(),
    ))
}

/// Walletsolidity fallback decoder (KTD6) — separate from JSON-RPC decoder.
///
/// Posts to `/walletsolidity/gettransactioninfobyid` (or any `walletsolidity_url`)
/// with `{"value":"<tx_hash_without_0x>"}` and applies the same 20-byte
/// Transfer qualify rules. The HTTP body is **not** parsed with the JSON-RPC
/// receipt decoder — this struct is distinct. Caller should only invoke this
/// when JSON-RPC logs cannot identify payer / recipient / official USDT
/// (stop condition), not as a parallel parse of the same JSON.
pub async fn verify_tron_tx_walletsolidity(
    client: &reqwest::Client,
    walletsolidity_url: &str,
    tron_pro_api_key: Option<&str>,
    tx_hash: &str,
    expected_recipient: [u8; 20],
    expected_payer: [u8; 20],
    accepted_tokens: &[AcceptedToken],
) -> Result<VerifyResult> {
    // walletsolidity expects hex without 0x prefix, lowercase
    let clean = tx_hash
        .trim_start_matches("0x")
        .trim_start_matches("0X")
        .to_lowercase();

    let mut req = client
        .post(walletsolidity_url)
        .json(&serde_json::json!({ "value": clean }));
    if let Some(key) = tron_pro_api_key {
        req = req.header("TRON-PRO-API-KEY", key);
    }

    let resp = req.send().await.map_err(|e| {
        anyhow!(
            "walletsolidity transport error to {}: {}",
            walletsolidity_url,
            e
        )
    })?;

    if !resp.status().is_success() {
        bail!("walletsolidity HTTP error: {}", resp.status());
    }

    let info: WalletsolidityInfo = resp
        .json()
        .await
        .map_err(|e| anyhow!("failed to parse walletsolidity response: {}", e))?;

    // If no logs field, treat as Failed (native TRX or not found). No Pending concept
    // for this transport in the current spec; the outer JSON-RPC path owns Pending.
    let logs = match info.log {
        Some(l) => l,
        None => {
            return Ok(VerifyResult::Failed(
                "no matching USDC transfer in tx".to_string(),
            ));
        }
    };

    // walletsolidity blockNumber is decimal u64 if present; no finalized gate here —
    // caller should already have passed solidification, or this path is used only
    // when JSON-RPC transport itself is unusable and solidification is out-of-scope.
    // For parity, we still require at least one log to qualify.
    let block_number = info.block_number.unwrap_or(0);

    if accepted_tokens.is_empty() {
        return Ok(VerifyResult::Failed(
            "no matching USDC transfer in tx".to_string(),
        ));
    }

    let mut accepted_decoded: Vec<(&AcceptedToken, [u8; 20])> = Vec::new();
    for tok in accepted_tokens {
        if let Some(b) = token_contract_to_20(&tok.contract) {
            accepted_decoded.push((tok, b));
        }
    }

    for log in &logs {
        if log.topics.len() != 3 {
            continue;
        }
        if !log.topics[0].eq_ignore_ascii_case(TRANSFER_TOPIC) {
            continue;
        }
        let log_contract_bytes = match address_maybe_41_to_20(&log.address) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let token = match accepted_decoded
            .iter()
            .find(|(_, b)| b == &log_contract_bytes)
        {
            Some((t, _)) => *t,
            None => continue,
        };
        let to = match topic_to_20(&log.topics[2]) {
            Ok(b) => b,
            Err(_) => continue,
        };
        if to != expected_recipient {
            continue;
        }
        let from = match topic_to_20(&log.topics[1]) {
            Ok(b) => b,
            Err(_) => continue,
        };
        if from != expected_payer {
            continue;
        }
        let Some(paid_amount) = decode_transfer_amount(&log.data) else {
            continue;
        };
        if paid_amount < token.expected_token_raw() {
            continue;
        }
        return Ok(VerifyResult::Ok {
            paid_amount,
            block_number,
            paid_symbol: token.symbol.to_string(),
            paid_contract: token.contract.clone(),
        });
    }

    Ok(VerifyResult::Failed(
        "no matching USDC transfer in tx".to_string(),
    ))
}

// ——— JSON-RPC helpers (header-aware) ———

#[derive(Deserialize)]
struct JsonRpcResponse<T> {
    result: Option<T>,
    #[allow(dead_code)]
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TxReceipt {
    status: Option<String>,
    block_number: Option<String>,
    logs: Vec<LogEntry>,
}

#[derive(Deserialize)]
struct LogEntry {
    address: String,
    topics: Vec<String>,
    data: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TronBlock {
    number: Option<String>,
}

#[derive(Deserialize)]
struct WalletsolidityInfo {
    #[allow(dead_code)]
    id: Option<String>,
    #[serde(rename = "blockNumber")]
    block_number: Option<u64>,
    log: Option<Vec<WLogEntry>>,
}

#[derive(Deserialize)]
struct WLogEntry {
    address: String,
    topics: Vec<String>,
    data: String,
}

async fn tron_rpc_call<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    url: &str,
    api_key: Option<&str>,
    method: &str,
    params: serde_json::Value,
) -> Result<Option<T>> {
    #[derive(serde::Serialize)]
    struct RpcRequest<'a> {
        jsonrpc: &'static str,
        id: u64,
        method: &'a str,
        params: serde_json::Value,
    }

    let req_body = RpcRequest {
        jsonrpc: "2.0",
        id: 1,
        method,
        params,
    };

    let mut builder = client.post(url).json(&req_body);
    if let Some(k) = api_key {
        if !k.trim().is_empty() {
            builder = builder.header("TRON-PRO-API-KEY", k);
        }
    }

    let resp = builder
        .send()
        .await
        .map_err(|e| anyhow!("RPC transport error to {}: {}", url, e))?;

    if !resp.status().is_success() {
        bail!("RPC HTTP error: {}", resp.status());
    }

    let body: JsonRpcResponse<T> = resp
        .json()
        .await
        .map_err(|e| anyhow!("failed to parse RPC response: {}", e))?;

    if let Some(err) = body.error {
        bail!("RPC error response: {:?}", err);
    }

    Ok(body.result)
}

fn hex_to_u64(hex: &str) -> Result<u64> {
    let h = hex.trim_start_matches("0x").trim_start_matches("0X");
    u64::from_str_radix(h, 16).map_err(|e| anyhow!("invalid block hex {}: {}", hex, e))
}

fn hex_to_20(hex_str: &str) -> Result<[u8; 20], String> {
    let h = hex_str.trim_start_matches("0x").trim_start_matches("0X");
    let bytes = hex::decode(h).map_err(|e| format!("hex decode failed: {e}"))?;
    if bytes.len() != 20 {
        return Err(format!("expected 20 bytes, got {}", bytes.len()));
    }
    let mut out = [0u8; 20];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// Decode a token contract string (T… or 0x hex) to 20 bytes for compare.
/// Returns None on invalid form — caller will skip that token (should not happen for pinned USDT).
fn token_contract_to_20(contract: &str) -> Option<[u8; 20]> {
    if contract.starts_with('T') {
        crate::tron::tron_address_to_bytes(contract).ok()
    } else if contract.starts_with("0x") || contract.starts_with("0X") {
        hex_to_20(contract).ok()
    } else {
        None
    }
}

/// Topics are 32-byte hex padded addresses; last 20 bytes are the address.
fn topic_to_20(topic: &str) -> Result<[u8; 20]> {
    let h = topic.trim_start_matches("0x").trim_start_matches("0X");
    if h.len() != 64 {
        bail!("topic is not 32-byte hex");
    }
    let bytes = hex::decode(h).map_err(|e| anyhow!("topic hex decode failed: {}", e))?;
    if bytes.len() != 32 {
        bail!("topic decode length mismatch");
    }
    let mut out = [0u8; 20];
    out.copy_from_slice(&bytes[12..32]);
    Ok(out)
}

/// Same as topic_to_address but returning raw bytes for Tron wire compare.
fn _topic_to_address_as_bytes(topic: &str) -> Result<Address> {
    let b = topic_to_20(topic)?;
    Ok(Address::from(b))
}

fn decode_transfer_amount(data: &str) -> Option<u128> {
    let hex = data.trim_start_matches("0x").trim_start_matches("0X");
    let bytes = hex::decode(hex).ok()?;
    let decoded = decode(&[ParamType::Uint(256)], &bytes).ok()?;
    let value = decoded.into_iter().next()?.into_uint()?;
    value.try_into().ok()
}

/// walletsolidity sometimes returns `41` + 20 bytes hex (with or without 0x).
/// Normalize to 20 bytes by dropping leading 0x41 if 21-byte.
fn address_maybe_41_to_20(addr: &str) -> Result<[u8; 20], String> {
    let h = addr.trim_start_matches("0x").trim_start_matches("0X");
    let bytes = hex::decode(h).map_err(|e| format!("hex decode failed: {e}"))?;
    match bytes.len() {
        20 => {
            let mut out = [0u8; 20];
            out.copy_from_slice(&bytes);
            Ok(out)
        }
        21 if bytes[0] == 0x41 => {
            let mut out = [0u8; 20];
            out.copy_from_slice(&bytes[1..]);
            Ok(out)
        }
        n => Err(format!("expected 20 or 21 (0x41+20) bytes, got {}", n)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::AcceptedToken;
    use crate::tron::{
        tron_address_to_bytes, tron_bytes_to_address, TRON_USDT_HEX, TRON_USDT_T_ADDR,
    };
    use wiremock::matchers::{body_string_contains, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn mk_client() -> reqwest::Client {
        reqwest::Client::new()
    }

    fn tron_usdt_token() -> AcceptedToken {
        AcceptedToken {
            symbol: "USDT",
            contract: TRON_USDT_T_ADDR.to_string(),
            decimals: 6,
        }
    }

    fn tron_accepted_set() -> Vec<AcceptedToken> {
        vec![tron_usdt_token()]
    }

    fn amount_hex(value: u128) -> String {
        format!("0x{:064x}", value)
    }

    fn topic_from_20(bytes: &[u8; 20]) -> String {
        format!("0x000000000000000000000000{}", hex::encode(bytes))
    }

    fn setup_tron_addrs() -> ([u8; 20], [u8; 20], String, String) {
        // Use deterministic Tron addresses for tests.
        // payer = bytes [0x11;20], recipient = official USDT address's bytes? reuse official as recipient for realism
        let payer_bytes = [0x11u8; 20];
        let recipient_bytes = tron_address_to_bytes(TRON_USDT_T_ADDR).unwrap();
        // also create random other addresses for negative cases
        let payer_t = tron_bytes_to_address(&payer_bytes);
        let recipient_t = tron_bytes_to_address(&recipient_bytes);
        // ensure they are valid T… (we already have bytes)
        assert!(payer_t.starts_with('T'));
        assert!(recipient_t.starts_with('T'));
        (payer_bytes, recipient_bytes, payer_t, recipient_t)
    }

    async fn mount_receipt(server: &MockServer, body: serde_json::Value) {
        Mock::given(method("POST"))
            .and(body_string_contains("eth_getTransactionReceipt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    async fn mount_finalized(server: &MockServer, block_hex: &str) {
        let resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "number": block_hex,
                "hash": "0xabc"
            }
        });
        Mock::given(method("POST"))
            .and(body_string_contains("eth_getBlockByNumber"))
            .respond_with(ResponseTemplate::new(200).set_body_json(resp))
            .mount(server)
            .await;
    }

    async fn mount_finalized_null(server: &MockServer) {
        let resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": null
        });
        Mock::given(method("POST"))
            .and(body_string_contains("eth_getBlockByNumber"))
            .respond_with(ResponseTemplate::new(200).set_body_json(resp))
            .mount(server)
            .await;
    }

    fn receipt_json(status: &str, block: &str, logs: Vec<serde_json::Value>) -> serde_json::Value {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": {
                "status": status,
                "blockNumber": block,
                "logs": logs
            }
        })
    }

    fn transfer_log(
        token_contract_hex: &str,
        topic0: &str,
        from_topic: &str,
        to_topic: &str,
        value_hex32: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "address": token_contract_hex,
            "topics": [topic0, from_topic, to_topic],
            "data": value_hex32
        })
    }

    #[tokio::test]
    async fn ae1_solid_50_official_usdt_ok() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        let payer_topic = topic_from_20(&payer_bytes);
        let recipient_topic = topic_from_20(&recipient_bytes);

        let log = transfer_log(
            TRON_USDT_HEX,
            TRANSFER_TOPIC,
            &payer_topic,
            &recipient_topic,
            &amount_hex(50_000_000),
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        match res {
            VerifyResult::Ok {
                paid_amount,
                paid_symbol,
                paid_contract,
                block_number,
            } => {
                assert_eq!(paid_amount, 50_000_000);
                assert_eq!(paid_symbol, "USDT");
                assert_eq!(paid_contract, TRON_USDT_T_ADDR);
                assert_eq!(block_number, 0x100);
            }
            other => panic!("AE1 expected Ok, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn ae2_solid_60_overpay_ok() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        let payer_topic = topic_from_20(&payer_bytes);
        let recipient_topic = topic_from_20(&recipient_bytes);

        let log = transfer_log(
            TRON_USDT_HEX,
            TRANSFER_TOPIC,
            &payer_topic,
            &recipient_topic,
            &amount_hex(60_000_000),
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert!(matches!(
            res,
            VerifyResult::Ok {
                paid_amount: 60_000_000,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn ae3_unofficial_ticker_fails_even_when_solid() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        let payer_topic = topic_from_20(&payer_bytes);
        let recipient_topic = topic_from_20(&recipient_bytes);
        let unofficial_hex = "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";

        let log = transfer_log(
            unofficial_hex,
            TRANSFER_TOPIC,
            &payer_topic,
            &recipient_topic,
            &amount_hex(50_000_000),
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            VerifyResult::Failed("no matching USDC transfer in tx".to_string())
        );
    }

    #[tokio::test]
    async fn ae4_underpay_49_fails() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        let payer_topic = topic_from_20(&payer_bytes);
        let recipient_topic = topic_from_20(&recipient_bytes);

        let log = transfer_log(
            TRON_USDT_HEX,
            TRANSFER_TOPIC,
            &payer_topic,
            &recipient_topic,
            &amount_hex(49_000_000),
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            VerifyResult::Failed("no matching USDC transfer in tx".to_string())
        );
    }

    #[tokio::test]
    async fn edge_not_yet_solid_pending() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        let payer_topic = topic_from_20(&payer_bytes);
        let recipient_topic = topic_from_20(&recipient_bytes);

        let log = transfer_log(
            TRON_USDT_HEX,
            TRANSFER_TOPIC,
            &payer_topic,
            &recipient_topic,
            &amount_hex(50_000_000),
        );
        // tx at 0x200, finalized at 0x1FF -> pending
        let rec = receipt_json("0x1", "0x200", vec![log]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x1FF").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            VerifyResult::Pending {
                confirmations: Some(0),
                required: 1
            }
        );
    }

    #[tokio::test]
    async fn edge_missing_receipt_pending() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();

        let resp = serde_json::json!({"jsonrpc":"2.0","id":1,"result": null});
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(resp))
            .mount(&server)
            .await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            VerifyResult::Pending {
                confirmations: Some(0),
                required: 1
            }
        );
    }

    #[tokio::test]
    async fn edge_status_reverted_failed() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();

        let rec = receipt_json("0x0", "0x100", vec![]);
        mount_receipt(&server, rec).await;
        // no need to mount finalized — reverted short-circuits before finalized fetch,
        // but we mount anyway to be safe
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(res, VerifyResult::Failed("tx reverted".to_string()));
    }

    #[tokio::test]
    async fn edge_25_unofficial_then_50_official_ok() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        let payer_topic = topic_from_20(&payer_bytes);
        let recipient_topic = topic_from_20(&recipient_bytes);
        let unofficial_hex = "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";

        let log_small_unofficial = transfer_log(
            unofficial_hex,
            TRANSFER_TOPIC,
            &payer_topic,
            &recipient_topic,
            &amount_hex(25_000_000),
        );
        let log_full = transfer_log(
            TRON_USDT_HEX,
            TRANSFER_TOPIC,
            &payer_topic,
            &recipient_topic,
            &amount_hex(50_000_000),
        );
        let rec = receipt_json("0x1", "0x100", vec![log_small_unofficial, log_full]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert!(matches!(res, VerifyResult::Ok { paid_symbol, .. } if paid_symbol == "USDT"));
    }

    #[tokio::test]
    async fn error_foreign_from_fails() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        let foreign_bytes = [0x99u8; 20];
        let foreign_topic = topic_from_20(&foreign_bytes);
        let recipient_topic = topic_from_20(&recipient_bytes);

        let log = transfer_log(
            TRON_USDT_HEX,
            TRANSFER_TOPIC,
            &foreign_topic, // not the payer
            &recipient_topic,
            &amount_hex(50_000_000),
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            VerifyResult::Failed("no matching USDC transfer in tx".to_string())
        );
    }

    #[tokio::test]
    async fn error_native_trx_no_log_fails() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        // success receipt but empty logs (native TRX transfer has no ERC20 log)
        let rec = receipt_json("0x1", "0x100", vec![]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            VerifyResult::Failed("no matching USDC transfer in tx".to_string())
        );
    }

    #[tokio::test]
    async fn finalized_null_is_pending() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        let payer_topic = topic_from_20(&payer_bytes);
        let recipient_topic = topic_from_20(&recipient_bytes);
        let log = transfer_log(
            TRON_USDT_HEX,
            TRANSFER_TOPIC,
            &payer_topic,
            &recipient_topic,
            &amount_hex(50_000_000),
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_finalized_null(&server).await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            VerifyResult::Pending {
                confirmations: Some(0),
                required: 1
            }
        );
    }

    #[tokio::test]
    async fn chain_id_mismatch_on_submit_is_failed() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();

        // Mock eth_chainId to return Ethereum (0x1) while we expect Tron
        let chain_resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": "0x1"
        });
        Mock::given(method("POST"))
            .and(body_string_contains("eth_chainId"))
            .respond_with(ResponseTemplate::new(200).set_body_json(chain_resp))
            .mount(&server)
            .await;

        // Also mount receipt/finalized to ensure we don't hit them — mismatch should short-circuit
        let rec = receipt_json("0x1", "0x100", vec![]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            true,
        )
        .await
        .unwrap();

        assert!(matches!(res, VerifyResult::Failed(msg) if msg.contains("rpc chain_id")));
    }

    #[tokio::test]
    async fn chain_id_match_allows_ok_when_solid() {
        let server = MockServer::start().await;
        let (payer_bytes, recipient_bytes, _, _) = setup_tron_addrs();
        let payer_topic = topic_from_20(&payer_bytes);
        let recipient_topic = topic_from_20(&recipient_bytes);

        let chain_resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": "0x2b6653dc" // 728126428
        });
        Mock::given(method("POST"))
            .and(body_string_contains("eth_chainId"))
            .respond_with(ResponseTemplate::new(200).set_body_json(chain_resp))
            .mount(&server)
            .await;

        let log = transfer_log(
            TRON_USDT_HEX,
            TRANSFER_TOPIC,
            &payer_topic,
            &recipient_topic,
            &amount_hex(50_000_000),
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_finalized(&server, "0x100").await;

        let res = verify_tron_tx(
            &mk_client(),
            &server.uri(),
            None,
            "0xtx",
            recipient_bytes,
            payer_bytes,
            &tron_accepted_set(),
            crate::tron::TRON_CHAIN_ID,
            true,
        )
        .await
        .unwrap();

        assert!(matches!(res, VerifyResult::Ok { .. }));
    }
}
