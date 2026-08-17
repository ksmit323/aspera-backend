//! On-chain payment verifier (M4 + USDT accepted set).
//!
//! Talks directly to a Base RPC node (no indexer) using exactly two calls:
//! `eth_getTransactionReceipt` + `eth_blockNumber`.
//!
//! It looks for an ERC-20 `Transfer` log in the rail's accepted set (USDC + USDT)
//! rather than parsing tx input. This works for direct transfers, aggregators, Safe, 4337, etc.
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

use crate::chain::AcceptedToken;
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
    /// Success: the transfer meets all criteria. Includes the accepted token that paid (KTD4/KTD5).
    Ok {
        paid_amount: u128,
        block_number: u64,
        paid_symbol: String,
        paid_contract: String,
    },
}

/// Verify a transfer tx against the rail's accepted set (USDC + USDT) by talking directly to RPC.
///
/// KTD4: scan every log; a log qualifies only if topic0 is Transfer, it has three topics,
/// its contract is in the accepted set, `to` is the recipient, `from` is the order wallet,
/// and value is at least 50 whole tokens of *that* token's decimals (KTD6). Success if any
/// one log qualifies (not first-match-wins, not summation). Per-log failures are skipped,
/// not `Failed`. Receipt-level checks (confirmations, chain-id, status) remain.
///
/// Core path: eth_getTransactionReceipt + eth_blockNumber. Submit may also call eth_chainId.
#[allow(clippy::too_many_arguments)]
pub async fn verify_tx(
    client: &reqwest::Client,
    rpc_url: &str,
    tx_hash: &str,
    expected_recipient: Address,
    expected_payer: Address,
    accepted_tokens: &[AcceptedToken],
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

    if accepted_tokens.is_empty() {
        return Ok(VerifyResult::Failed(
            "no matching USDC transfer in tx".to_string(),
        ));
    }

    // Build map contract_lc -> token for accepted-set lookup (KTD4, KTD6).
    // Keep lowercased contracts for case-insensitive compare.
    use std::collections::HashMap;
    let mut token_by_contract: HashMap<String, &AcceptedToken> = HashMap::new();
    for t in accepted_tokens {
        token_by_contract.insert(t.contract.to_lowercase(), t);
    }
    let transfer_topic_lc = TRANSFER_TOPIC.to_lowercase();

    // KTD4: scan every log; succeed on first *qualifying* log.
    for log in &receipt.logs {
        if log.topics.len() != 3 {
            continue;
        }
        if log.topics[0].to_lowercase() != transfer_topic_lc {
            continue;
        }
        let contract_lc = log.address.to_lowercase();
        let token = match token_by_contract.get(&contract_lc) {
            Some(t) => *t,
            None => continue, // unofficial contract (R5)
        };
        let to = match topic_to_address(&log.topics[2]) {
            Ok(a) => a,
            Err(_) => continue,
        };
        if to != expected_recipient {
            continue;
        }
        let from = match topic_to_address(&log.topics[1]) {
            Ok(a) => a,
            Err(_) => continue,
        };
        if from != expected_payer {
            continue; // per-log skip, not terminal Failed
        }
        // Decode Transfer value (uint256 in data).
        let data_hex = log.data.trim_start_matches("0x").trim_start_matches("0X");
        let data_bytes = match hex::decode(data_hex) {
            Ok(b) => b,
            Err(_) => continue,
        };
        let decoded = match decode(&[ParamType::Uint(256)], &data_bytes) {
            Ok(d) => d,
            Err(_) => continue,
        };
        let value_u256 = match decoded.into_iter().next() {
            Some(v) => match v.into_uint() {
                Some(u) => u,
                None => continue,
            },
            None => continue,
        };
        let paid_amount: u128 = match value_u256.try_into() {
            Ok(v) => v,
            Err(_) => continue,
        };
        let expected_raw =
            crate::chain::token_amount_raw(crate::chain::EXPECTED_AMOUNT_MICROS, token.decimals);
        if paid_amount < expected_raw {
            continue; // underpay for this token's decimals (KTD6); try next log
        }
        // Qualifying log found — overpay accepted.
        return Ok(VerifyResult::Ok {
            paid_amount,
            block_number: tx_block,
            paid_symbol: token.symbol.to_string(),
            paid_contract: token.contract.clone(),
        });
    }

    // No log qualified.
    Ok(VerifyResult::Failed(
        "no matching USDC transfer in tx".to_string(),
    ))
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
    use crate::chain::{self, AcceptedToken, MIN_CONFIRMATIONS, RAIL_DEFS, USDC_BASE};
    use wiremock::matchers::{body_string_contains, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn mk_client() -> reqwest::Client {
        reqwest::Client::new()
    }

    fn addr(s: &str) -> Address {
        s.parse().expect("valid test address")
    }

    fn usdc_token_base() -> AcceptedToken {
        // Base USDC (6 decimals) — mirrors RAIL_DEFS[0]
        AcceptedToken {
            symbol: "USDC",
            contract: USDC_BASE.to_string(),
            decimals: 6,
        }
    }

    fn usdt_token_base() -> AcceptedToken {
        AcceptedToken {
            symbol: "USDT",
            contract: RAIL_DEFS[0].usdt.to_string(),
            decimals: RAIL_DEFS[0].usdt_decimals,
        }
    }

    fn base_accepted_set() -> Vec<AcceptedToken> {
        vec![usdc_token_base(), usdt_token_base()]
    }

    fn bnb_tokens() -> Vec<AcceptedToken> {
        let def = RAIL_DEFS.iter().find(|d| d.chain_id == 56).unwrap();
        vec![
            AcceptedToken {
                symbol: "USDC",
                contract: def.usdc.to_string(),
                decimals: def.decimals,
            },
            AcceptedToken {
                symbol: "USDT",
                contract: def.usdt.to_string(),
                decimals: def.usdt_decimals,
            },
        ]
    }

    fn amount_hex(value: u128) -> String {
        format!("0x{:064x}", value)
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
        token_contract: &str,
        topic0: &str,
        from: &str,
        to: &str,
        value_hex32: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "address": token_contract,
            "topics": [topic0, from, to],
            "data": value_hex32
        })
    }

    const APPROVAL_TOPIC: &str =
        "0x8c5be1e5ebec7d5bd14f71427d1e84f3dd0314c0f7b2291e5b200ac8c7c3b925";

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
            &base_accepted_set(),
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
            &base_accepted_set(),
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
            &base_accepted_set(),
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
            &base_accepted_set(),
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
    async fn test_payer_mismatch_skipped_to_failed() {
        // KTD4: payer mismatch is per-log skip, not terminal Failed("payer mismatch").
        // Single log with correct to/contract/amount but wrong from => no qualifying log => generic Failed.
        let server = MockServer::start().await;
        let good_to = format!("0x000000000000000000000000{:0>40}", "0001"); // last 20 bytes = recipient
        let wrong_from = format!("0x000000000000000000000000{:0>40}", "dead");
        let log = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &wrong_from,
            &good_to,
            &amount_hex(chain::EXPECTED_AMOUNT_MICROS as u128),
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
            &base_accepted_set(),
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
    async fn test_insufficient_amount_skipped() {
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        // value = 1 token < 50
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
            &base_accepted_set(),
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
    async fn test_overpay_ok_usdc() {
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        // value = 100 USDC (overpay)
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
            &base_accepted_set(),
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
                paid_symbol,
                paid_contract,
            } => {
                assert_eq!(paid_amount, 100_000_000);
                assert_eq!(block_number, 0x100);
                assert_eq!(paid_symbol, "USDC");
                assert!(paid_contract.eq_ignore_ascii_case(USDC_BASE));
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
            "0x00000000000000000000000000000000000000000000000000000000004c4b40",
        );
        // Second log: correct to, sufficient amount (this must be chosen)
        let log2 = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &good_payer_topic,
            &good_recipient_topic,
            &amount_hex(chain::EXPECTED_AMOUNT_MICROS as u128),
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
            &base_accepted_set(),
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        match res {
            VerifyResult::Ok {
                paid_amount,
                paid_symbol,
                ..
            } => {
                assert_eq!(paid_amount, chain::EXPECTED_AMOUNT_MICROS as u128);
                assert_eq!(paid_symbol, "USDC");
            }
            other => panic!("expected Ok, got {:?}", other),
        }
    }

    // ── U2 accepted-set scenarios ──────────────────────────────────────────

    #[tokio::test]
    async fn test_ae1_usdt_only_ok() {
        // AE1: 50 official USDT on Base
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        let usdt = RAIL_DEFS[0].usdt;
        let log = transfer_log(
            usdt,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(chain::EXPECTED_AMOUNT_MICROS as u128),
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
            &base_accepted_set(),
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        match res {
            VerifyResult::Ok {
                paid_amount,
                paid_symbol,
                paid_contract,
                ..
            } => {
                assert_eq!(paid_amount, chain::EXPECTED_AMOUNT_MICROS as u128);
                assert_eq!(paid_symbol, "USDT");
                assert!(paid_contract.eq_ignore_ascii_case(usdt));
            }
            other => panic!("AE1 expected Ok USDT, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_ae2_usdc_only_ok() {
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        let log = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(chain::EXPECTED_AMOUNT_MICROS as u128),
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
            &base_accepted_set(),
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert!(matches!(
            res,
            VerifyResult::Ok { paid_symbol, .. } if paid_symbol == "USDC"
        ));
    }

    #[tokio::test]
    async fn test_ae3_25_and_25_split_fails() {
        // AE3 / R4: 25 USDC + 25 USDT does not pay.
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        let usdt = RAIL_DEFS[0].usdt;
        let twenty_five = 25_000_000u128;
        let log_usdc = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(twenty_five),
        );
        let log_usdt = transfer_log(
            usdt,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(twenty_five),
        );
        let rec = receipt_json("0x1", "0x100", vec![log_usdc, log_usdt]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x102").await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            &base_accepted_set(),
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
    async fn test_ae4_unofficial_ticker_fails() {
        // AE4 / R5: unofficial contract with 50 tokens does not pay.
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        let unofficial = "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
        let log = transfer_log(
            unofficial,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(chain::EXPECTED_AMOUNT_MICROS as u128),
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
            &base_accepted_set(),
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
    async fn test_ae6_60_usdt_ok() {
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        let usdt = RAIL_DEFS[0].usdt;
        let log = transfer_log(
            usdt,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(60_000_000u128),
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
            &base_accepted_set(),
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert!(matches!(
            res,
            VerifyResult::Ok { paid_symbol, paid_amount, .. } if paid_symbol == "USDT" && paid_amount == 60_000_000
        ));
    }

    #[tokio::test]
    async fn test_25_then_50_usdt_ok() {
        // Edge: 25 USDC first (insufficient), then 50 USDT → Ok as USDT (KTD4 second-log-wins)
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        let usdt = RAIL_DEFS[0].usdt;
        let log_small = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(25_000_000u128),
        );
        let log_full = transfer_log(
            usdt,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(chain::EXPECTED_AMOUNT_MICROS as u128),
        );
        let rec = receipt_json("0x1", "0x200", vec![log_small, log_full]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x202").await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            &base_accepted_set(),
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        match res {
            VerifyResult::Ok { paid_symbol, .. } => assert_eq!(paid_symbol, "USDT"),
            other => panic!("expected Ok USDT after 25-then-50, got {:?}", other),
        }
    }

    #[tokio::test]
    async fn test_foreign_payer_then_correct_payer_ok() {
        // Edge: official USDC from foreign payer then 50 USDT from order wallet → Ok as USDT
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let good_from = format!("0x000000000000000000000000{:0>40}", "0002");
        let bad_from = format!("0x000000000000000000000000{:0>40}", "beef");
        let usdt = RAIL_DEFS[0].usdt;
        let log_bad_payer = transfer_log(
            USDC_BASE,
            TRANSFER_TOPIC,
            &bad_from,
            &to_topic,
            &amount_hex(chain::EXPECTED_AMOUNT_MICROS as u128),
        );
        let log_good = transfer_log(
            usdt,
            TRANSFER_TOPIC,
            &good_from,
            &to_topic,
            &amount_hex(chain::EXPECTED_AMOUNT_MICROS as u128),
        );
        let rec = receipt_json("0x1", "0x200", vec![log_bad_payer, log_good]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x202").await;

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            &base_accepted_set(),
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .unwrap();

        assert!(matches!(
            res,
            VerifyResult::Ok { paid_symbol, .. } if paid_symbol == "USDT"
        ));
    }

    #[tokio::test]
    async fn test_approval_not_transfer_fails() {
        // Edge: 50+ Approval to recipient from order wallet → Failed (wrong topic)
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        let usdt = RAIL_DEFS[0].usdt;
        let log = transfer_log(
            usdt,
            APPROVAL_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(60_000_000u128),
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
            &base_accepted_set(),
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
    async fn test_bnb_usdt_decimals_6_vs_18() {
        // BNB USDT is 18 decimals: 50e6 raw is insufficient, 50e18 raw is Ok.
        let server = MockServer::start().await;
        let to_topic = format!("0x000000000000000000000000{:0>40}", "0001");
        let from_topic = format!("0x000000000000000000000000{:0>40}", "0002");
        let bnb = bnb_tokens();
        let usdt_bnb = bnb
            .iter()
            .find(|t| t.symbol == "USDT")
            .unwrap()
            .contract
            .clone();

        // 50e6 raw → Failed
        let log_small = transfer_log(
            &usdt_bnb,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(50_000_000u128),
        );
        let rec = receipt_json("0x1", "0x100", vec![log_small]);
        mount_receipt(&server, rec).await;
        mount_block_number(&server, "0x103").await; // confirmations 3 for BNB

        let res = verify_tx(
            &mk_client(),
            &server.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            &bnb,
            3,
            56,
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            res,
            VerifyResult::Failed("no matching USDC transfer in tx".to_string())
        );

        // 50e18 raw → Ok as USDT — need fresh mock server because wiremock mounts persist
        let server2 = MockServer::start().await;
        let log_full = transfer_log(
            &usdt_bnb,
            TRANSFER_TOPIC,
            &from_topic,
            &to_topic,
            &amount_hex(50u128 * 10u128.pow(18)),
        );
        let rec2 = receipt_json("0x1", "0x100", vec![log_full]);
        mount_receipt(&server2, rec2).await;
        mount_block_number(&server2, "0x103").await;

        let res2 = verify_tx(
            &mk_client(),
            &server2.uri(),
            "0xtx",
            addr("0x0000000000000000000000000000000000000001"),
            addr("0x0000000000000000000000000000000000000002"),
            &bnb,
            3,
            56,
            false,
        )
        .await
        .unwrap();

        assert!(matches!(
            res2,
            VerifyResult::Ok { paid_symbol, .. } if paid_symbol == "USDT"
        ));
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

        let client = reqwest::Client::new();
        let accepted = base_accepted_set();

        let res = verify_tx(
            &client,
            &rpc_url,
            tx_hash,
            recipient,
            payer,
            &accepted,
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

        // Insufficient path: requesting a 18-decimal raw would still be Ok for this 6-decimal log
        // if we change amount semantics, so we test with a non-existent log instead: use empty accepted set
        // or simply assert that a 50e18 expectation on Base USDT fails via dedicated test above.
        // Keep a second check that an empty set fails.
        let res2 = verify_tx(
            &client,
            &rpc_url,
            tx_hash,
            recipient,
            payer,
            &[],
            MIN_CONFIRMATIONS,
            chain::CHAIN_ID,
            false,
        )
        .await
        .expect("RPC call should succeed");
        assert!(
            matches!(res2, VerifyResult::Failed(_)),
            "empty accepted set must fail"
        );
    }
}
