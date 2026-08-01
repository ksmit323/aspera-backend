//! On-chain payment verifier (M4).
//!
//! Talks directly to a Base RPC node (no indexer) using exactly two calls:
//! `eth_getTransactionReceipt` + `eth_blockNumber`.
//!
//! It looks for a USDC `Transfer` log (by topic + contract + recipient) rather than
//! parsing tx input. This works for direct transfers, aggregators, Safe, 4337, etc.
//!
//! Returns `VerifyResult` so callers can decide whether to keep the order in
//! "submitted" (poll again) or move it to paid/failed.
//!
//! Intentionally pure; the only side effects are the two HTTP calls.

#![allow(dead_code)]

use alloy_primitives::Address;
use anyhow::{anyhow, bail, Result};
use ethabi::{decode, ParamType};
use serde::Deserialize;

use crate::chain::TRANSFER_TOPIC;

/// Result of an on-chain verification attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyResult {
    /// Receipt not yet available, or confirmations still below the rail threshold.
    ///
    /// `confirmations` is `None` when the receipt is missing / unmined; otherwise the
    /// current depth (`head - tx_block`). Frontend uses this for progress copy.
    Pending {
        confirmations: Option<u64>,
        required: u64,
    },
    /// Terminal failure with human reason (stored in DB as failure_reason in M5+).
    Failed(String),
    /// Success: the transfer meets all criteria.
    Ok {
        paid_amount: u128,
        block_number: u64,
    },
}

/// Verify a USDC Transfer tx on the given rail by talking directly to RPC (no indexer).
///
/// Core path: eth_getTransactionReceipt + eth_blockNumber. Submit may also call eth_chainId.
///
/// Parameter count is intentional: one pure function with explicit rail-bound inputs
/// (avoids a request struct that only has one call site pattern outside tests).
#[allow(clippy::too_many_arguments)]
pub async fn verify_tx(
    client: &reqwest::Client,
    rpc_url: &str,
    tx_hash: &str,
    expected_recipient: Address,
    expected_payer: Address,
    // Token raw amount (not product micro-USD). Callers convert via chain::token_amount_raw.
    expected_token_raw: u128,
    usdc_contract: &str,
    min_confirmations: u64,
    // Expected EVM chain id; when check_chain_id and the RPC answers eth_chainId, mismatch is Failed.
    expected_chain_id: u64,
    // true on submit (extra eth_chainId RPC); false on poll hot path.
    check_chain_id: bool,
) -> Result<VerifyResult> {
    // Normalize hash for RPC (many nodes accept without 0x but we keep it).
    let tx_hash = if tx_hash.starts_with("0x") || tx_hash.starts_with("0X") {
        tx_hash.to_string()
    } else {
        format!("0x{}", tx_hash)
    };

    // Bind RPC to the order rail on submit only (poll skips to keep the hot path at 2 RPCs).
    if check_chain_id {
        if let Ok(Some(chain_hex)) =
            rpc_call::<String>(client, rpc_url, "eth_chainId", serde_json::json!([])).await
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

    // 1. Fetch receipt (the source of truth for logs, status, block).
    let receipt: Option<TxReceipt> = rpc_call(
        client,
        rpc_url,
        "eth_getTransactionReceipt",
        serde_json::json!([tx_hash]),
    )
    .await?;

    let receipt = match receipt {
        Some(r) => r,
        None => {
            return Ok(VerifyResult::Pending {
                confirmations: None,
                required: min_confirmations,
            });
        }
    };

    // Status must be success.
    let status = receipt.status.as_deref().unwrap_or("0x0");
    if status != "0x1" && status != "0x01" {
        return Ok(VerifyResult::Failed("tx reverted".to_string()));
    }

    let tx_block = match &receipt.block_number {
        Some(bn) => hex_to_u64(bn)?,
        None => {
            return Ok(VerifyResult::Pending {
                confirmations: None,
                required: min_confirmations,
            });
        }
    };

    // 2. Fetch head for confirmations.
    let head_hex: Option<String> =
        rpc_call(client, rpc_url, "eth_blockNumber", serde_json::json!([])).await?;
    let head = match head_hex {
        Some(h) => hex_to_u64(&h)?,
        None => {
            return Ok(VerifyResult::Pending {
                confirmations: None,
                required: min_confirmations,
            });
        }
    };

    let confirmations = head.saturating_sub(tx_block);
    if confirmations < min_confirmations {
        return Ok(VerifyResult::Pending {
            confirmations: Some(confirmations),
            required: min_confirmations,
        });
    }

    let usdc_lc = usdc_contract.to_lowercase();

    // Now scan logs for the first matching USDC Transfer *to the recipient*.
    // (We intentionally do not require from here yet — that is the post-filter check.)
    let mut matched: Option<&LogEntry> = None;
    for log in &receipt.logs {
        if log.address.to_lowercase() != usdc_lc {
            continue;
        }
        if log.topics.len() != 3 {
            continue;
        }
        if log.topics[0].to_lowercase() != TRANSFER_TOPIC.to_lowercase() {
            continue;
        }

        // topics[2] is the "to" (indexed).
        let to = match topic_to_address(&log.topics[2]) {
            Ok(a) => a,
            Err(_) => continue,
        };
        if to != expected_recipient {
            continue;
        }

        matched = Some(log);
        break; // first match wins (per plan)
    }

    let log = match matched {
        Some(l) => l,
        None => {
            return Ok(VerifyResult::Failed(
                "no matching USDC transfer in tx".to_string(),
            ))
        }
    };

    // Now the from and value checks on the chosen log.
    let from = topic_to_address(&log.topics[1])?;
    if from != expected_payer {
        return Ok(VerifyResult::Failed("payer mismatch".to_string()));
    }

    let data_bytes = hex::decode(log.data.trim_start_matches("0x").trim_start_matches("0X"))?;
    let decoded = decode(&[ParamType::Uint(256)], &data_bytes)
        .map_err(|e| anyhow!("ethabi decode failed: {}", e))?;
    let value_u256 = decoded
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("no value in Transfer log data"))?
        .into_uint()
        .ok_or_else(|| anyhow!("Transfer value not a uint"))?;
    // Safe: USDC amounts in practice fit in u128 (max supply << 2^128).
    let paid_amount: u128 = value_u256
        .try_into()
        .map_err(|_| anyhow!("value exceeds u128"))?;

    if paid_amount < expected_token_raw {
        return Ok(VerifyResult::Failed(format!(
            "insufficient amount: paid {}, expected {}",
            paid_amount, expected_token_raw
        )));
    }

    // Overpay is accepted (record what was actually paid).
    Ok(VerifyResult::Ok {
        paid_amount,
        block_number: tx_block,
    })
}

/// Minimal JSON-RPC request/response handling (concrete, no extra traits).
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

async fn rpc_call<T: for<'de> Deserialize<'de>>(
    client: &reqwest::Client,
    url: &str,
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

    let req = RpcRequest {
        jsonrpc: "2.0",
        id: 1,
        method,
        params,
    };

    let resp = client
        .post(url)
        .json(&req)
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

fn topic_to_address(topic: &str) -> Result<Address> {
    let h = topic.trim_start_matches("0x").trim_start_matches("0X");
    if h.len() != 64 {
        bail!("topic is not 32-byte hex");
    }
    // Last 20 bytes of the 32-byte topic are the address (EVM ABI encoding).
    let bytes = hex::decode(h)?;
    if bytes.len() != 32 {
        bail!("topic decode length mismatch");
    }
    let mut addr = [0u8; 20];
    addr.copy_from_slice(&bytes[12..32]);
    Ok(Address::from(addr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::{self, MIN_CONFIRMATIONS, USDC_BASE};
    use wiremock::matchers::{body_string_contains, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn mk_client() -> reqwest::Client {
        reqwest::Client::new()
    }

    fn addr(s: &str) -> Address {
        s.parse().expect("valid test address")
    }

    // Mount helpers using body_string_contains for reliable JSON-RPC method dispatch
    // across the two sequential POST calls that verify_tx makes.
    async fn mount_receipt(server: &MockServer, body: serde_json::Value) {
        Mock::given(method("POST"))
            .and(body_string_contains("eth_getTransactionReceipt"))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    async fn mount_block_number(server: &MockServer, block_hex: &str) {
        let resp = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": block_hex
        });
        Mock::given(method("POST"))
            .and(body_string_contains("eth_blockNumber"))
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
        usdc: &str,
        topic0: &str,
        from: &str,
        to: &str,
        value_hex32: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "address": usdc,
            "topics": [topic0, from, to],
            "data": value_hex32
        })
    }

    #[tokio::test]
    async fn test_receipt_null_is_pending() {
        let server = MockServer::start().await;
        let resp = serde_json::json!({"jsonrpc":"2.0","id":1,"result": null});
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(resp))
            .mount(&server)
            .await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xdeadbeef",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            chain::EXPECTED_AMOUNT_MICROS as u128,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            VerifyResult::Pending {
                confirmations: None,
                required: MIN_CONFIRMATIONS,
            }
        );
    }

    #[tokio::test]
    async fn test_status_0x0_is_reverted() {
        let server = MockServer::start().await;
        let rec = receipt_json("0x0", "0x1234", vec![]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x1235").await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            1,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(res, VerifyResult::Failed("tx reverted".to_string()));
    }

    #[tokio::test]
    async fn test_confirmations_below_threshold_is_pending() {
        let server = MockServer::start().await;
        // tx at block 0x10, head at 0x11 → 1 confirmation < 2
        let rec = receipt_json("0x1", "0x10", vec![]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x11").await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            1,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(
            res,
            VerifyResult::Pending {
                confirmations: Some(1),
                required: MIN_CONFIRMATIONS,
            }
        );
    }

    #[tokio::test]
    async fn test_no_matching_log() {
        let server = MockServer::start().await;
        // A log for wrong token or wrong to
        let wrong_to = format!("0x{:0>64}", "beef"); // not our recipient
        let log = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            "0x000000000000000000000000000000000000000000000000000000000000000a",
            &wrong_to,
            "0x0000000000000000000000000000000000000000000000000000000002faf080",
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x102").await; // 2+ confs

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"), // our expected recipient
            addr("0x000000000000000000000000000000000000000a"),
            chain::EXPECTED_AMOUNT_MICROS as u128,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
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
    async fn test_payer_mismatch() {
        let server = MockServer::start().await;
        let good_to = format!("0x000000000000000000000000{:0>40}", "0001"); // last 20 bytes = recipient
        let wrong_from = format!("0x000000000000000000000000{:0>40}", "dead");
        // log with correct to but wrong from (payer check happens after recipient filter)
        let log = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &wrong_from,
            &good_to,
            "0x0000000000000000000000000000000000000000000000000000000002faf080",
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x102").await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"), // expected payer != log from
            chain::EXPECTED_AMOUNT_MICROS as u128,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert_eq!(res, VerifyResult::Failed("payer mismatch".to_string()));
    }

    #[tokio::test]
    async fn test_insufficient_amount() {
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        // value = 1 USDC < 2 * EXPECTED_AMOUNT_MICROS
        let log = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            "0x00000000000000000000000000000000000000000000000000000000000f4240",
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x102").await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            chain::EXPECTED_AMOUNT_MICROS as u128 * 2,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert!(matches!(res, VerifyResult::Failed(msg) if msg.contains("insufficient amount")));
    }

    #[tokio::test]
    async fn test_overpay_ok() {
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        // value = 100 USDC
        let log = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            "0x0000000000000000000000000000000000000000000000000000000005f5e100",
        );
        let rec = receipt_json("0x1", "0x100", vec![log]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x102").await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            chain::EXPECTED_AMOUNT_MICROS as u128,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        match res {
            VerifyResult::Ok {
                paid_amount,
                block_number,
            } => {
                assert_eq!(paid_amount, 100_000_000);
                assert_eq!(block_number, 0x100);
            }
            other => panic!("expected Ok, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_multi_log_picks_correct_one() {
        let server = MockServer::start().await;
        let good_recipient_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let good_payer_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        let bad_recipient_topic = format!("0x000000000000000000000000{:0>40}", "beef");

        // First log: to wrong recipient (should be skipped)
        let log1 = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &good_payer_topic,
            &bad_recipient_topic,
            "0x00000000000000000000000000000000000000000000000000000000004c4b40", // 5 USDC (different amount, will be skipped)
        );
        // Second log: correct to, sufficient amount (this must be chosen)
        let log2 = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &good_payer_topic,
            &good_recipient_topic,
            "0x0000000000000000000000000000000000000000000000000000000002faf080", // 50 USDC
        );
        let rec = receipt_json("0x1", "0x200", vec![log1, log2]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x202").await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            chain::EXPECTED_AMOUNT_MICROS as u128,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        match res {
            VerifyResult::Ok { paid_amount, .. } => {
                assert_eq!(paid_amount, chain::EXPECTED_AMOUNT_MICROS as u128)
            }
            other => panic!("expected Ok, got {:?}", other),
        }
    }

    // Real integration test against Base mainnet.
    // Requires a real USDC Transfer tx that sent >= expected to the recipient from the payer.
    // Gate with ignore so CI/offline runs don't hit the network.
    // Run: RPC_URL=https://mainnet.base.org cargo test -- --ignored verifier
    // (or your Alchemy URL). Update the constants below with a tx you control or from basescan.
    #[tokio::test]
    #[ignore]
    async fn test_real_base_usdc_transfer_ok_and_insufficient() {
        let rpc_url =
            std::env::var("RPC_URL").unwrap_or_else(|_| "https://mainnet.base.org".to_string());

        // === UPDATE THESE WITH A REAL TX FROM BASESCAN ===
        // The tx must be a USDC Transfer on Base where `from == payer`, `to == recipient`,
        // and the transferred value (in micros) is what you will use for the expected in the Ok case.
        let tx_hash = "0x7a941414db3a024b593e4def9154f0a8697e2e9a9afbcbf9870e03678325f361";
        let payer: Address = "0x87aa73f6ce6d5e0fb9875e609a7227445968bbaf"
            .parse()
            .unwrap();
        let recipient: Address = "0x0d275a5eb4bd2ff72447359263988463b15d37c9"
            .parse()
            .unwrap();

        // Use chain::EXPECTED_AMOUNT_MICROS for the product's expected amount (currently $1).
        // The Ok call must use an expected <= actual transferred amount.
        let expected_ok: u128 = chain::EXPECTED_AMOUNT_MICROS as u128; // adjust comment if you use a different test tx amount

        let client = reqwest::Client::new();

        let res = verify_tx(
            &client,
            &rpc_url,
            tx_hash,
            recipient,
            payer,
            expected_ok,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .expect("RPC call should succeed");
        assert!(
            matches!(res, VerifyResult::Ok { .. }),
            "real tx with sufficient amount must verify as Ok"
        );

        // Insufficient path: asking for more than was transferred must produce the specific failure.
        let res2 = verify_tx(
            &client,
            &rpc_url,
            tx_hash,
            recipient,
            payer,
            u128::MAX,
            USDC_BASE,
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .expect("RPC call should succeed");
        assert!(
            matches!(res2, VerifyResult::Failed(m) if m.contains("insufficient")),
            "asking for u128::MAX must fail with insufficient amount"
        );
    }
}
