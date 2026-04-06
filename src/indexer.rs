use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::time::Duration;
use tracing::{info, error, debug};
use anyhow::Result;

/// USDC contract addresses by chain
pub fn usdc_address(chain_id: u64) -> Option<String> {
    match chain_id {
        1 => Some("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48".to_string()), // Ethereum
        137 => Some("0x2791Bca1f2de4661ED88A30C99A7a9449Aa84174".to_string()), // Polygon
        42161 => Some("0xFF970A61A04b1cA14834A43f5dE4533eBDDB5CC8".to_string()), // Arbitrum
        8453 => Some("0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913".to_string()), // Base
        _ => None,
    }
}

/// ERC20 Transfer event topic
pub const TRANSFER_TOPIC: &str = "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

#[derive(Debug, Clone)]
pub struct IndexerConfig {
    pub rpc_url: String,
    pub chain_id: u64,
    pub usdc_address: String,
    pub start_block: u64,
    pub poll_interval_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentEvent {
    pub tx_hash: String,
    pub from: String,
    pub to: String,
    pub amount: String,
    pub block_number: u64,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

pub struct EvmIndexer {
    config: IndexerConfig,
    db: PgPool,
    client: reqwest::Client,
}

#[derive(Debug, Serialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    method: String,
    params: Vec<serde_json::Value>,
    id: u64,
}

#[derive(Debug, Deserialize)]
struct JsonRpcResponse {
    result: Option<serde_json::Value>,
    error: Option<JsonRpcError>,
}

#[derive(Debug, Deserialize)]
struct JsonRpcError {
    code: i64,
    message: String,
}

impl EvmIndexer {
    pub async fn new(config: IndexerConfig, db: PgPool) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()?;
        
        info!("EVM indexer initialized for chain {}", config.chain_id);
        
        Ok(Self {
            config,
            db,
            client,
        })
    }

    /// Start indexing USDC transfers
    pub async fn start_indexing(&self) -> Result<()> {
        let mut current_block = self.config.start_block;
        let poll_interval = Duration::from_secs(self.config.poll_interval_secs);

        info!("Starting indexer from block {}", current_block);

        loop {
            match self.get_latest_block().await {
                Ok(latest_block) => {
                    if latest_block > current_block {
                        let end_block = std::cmp::min(current_block + 1000, latest_block);
                        
                        if let Err(e) = self.scan_blocks(current_block, end_block).await {
                            error!("Error scanning blocks {}-{}: {}", current_block, end_block, e);
                        }
                        
                        current_block = end_block + 1;
                    }
                }
                Err(e) => {
                    error!("Failed to get latest block: {}", e);
                }
            }

            tokio::time::sleep(poll_interval).await;
        }
    }

    /// Get the latest block number
    async fn get_latest_block(&self) -> Result<u64> {
        let request = JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            method: "eth_blockNumber".to_string(),
            params: vec![],
            id: 1,
        };

        let response: JsonRpcResponse = self.client
            .post(&self.config.rpc_url)
            .json(&request)
            .send()
            .await?
            .json()
            .await?;

        if let Some(error) = response.error {
            return Err(anyhow::anyhow!("RPC error: {}", error.message));
        }

        let block_hex = response.result
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .ok_or_else(|| anyhow::anyhow!("Invalid block number response"))?;

        let block_num = u64::from_str_radix(&block_hex.trim_start_matches("0x"), 16)?;
        Ok(block_num)
    }

    /// Scan a range of blocks for USDC transfers
    async fn scan_blocks(&self, from_block: u64, to_block: u64) -> Result<()> {
        let filter = serde_json::json!({
            "fromBlock": format!("0x{:x}", from_block),
            "toBlock": format!("0x{:x}", to_block),
            "address": self.config.usdc_address,
            "topics": [TRANSFER_TOPIC]
        });

        let request = JsonRpcRequest {
            jsonrpc: "2.0".to_string(),
            method: "eth_getLogs".to_string(),
            params: vec![filter],
            id: 2,
        };

        let response: JsonRpcResponse = self.client
            .post(&self.config.rpc_url)
            .json(&request)
            .send()
            .await?
            .json()
            .await?;

        if let Some(error) = response.error {
            return Err(anyhow::anyhow!("RPC error: {}", error.message));
        }

        let logs = response.result
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();

        let log_count = logs.len();
        
        for log in logs {
            if let Err(e) = self.process_log(&log).await {
                error!("Error processing log: {}", e);
            }
        }

        if log_count > 0 {
            info!("Scanned blocks {}-{}, found {} USDC transfers", from_block, to_block, log_count);
        }

        Ok(())
    }

    /// Process a single transfer event
    async fn process_log(&self, log: &serde_json::Value) -> Result<()> {
        let tx_hash = log["transactionHash"]
            .as_str()
            .unwrap_or("0x0")
            .to_string();

        let block_number_hex = log["blockNumber"]
            .as_str()
            .unwrap_or("0x0");
        let block_number = u64::from_str_radix(&block_number_hex.trim_start_matches("0x"), 16)?;

        let topics = log["topics"]
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Missing topics"))?;

        if topics.len() < 3 {
            return Ok(()); // Not a valid Transfer event
        }

        // Parse from address (topic[1])
        let from = format!("0x{}", &topics[1].as_str().unwrap_or("0x")[26..]);
        
        // Parse to address (topic[2])
        let to = format!("0x{}", &topics[2].as_str().unwrap_or("0x")[26..]);

        // Parse amount from data field (USDC has 6 decimals)
        let data = log["data"]
            .as_str()
            .unwrap_or("0x0");
        let amount_raw = u128::from_str_radix(&data.trim_start_matches("0x"), 16)?;
        let amount = amount_raw as f64 / 1_000_000.0;

        let event = PaymentEvent {
            tx_hash: tx_hash.clone(),
            from,
            to,
            amount: format!("{:.6}", amount),
            block_number,
            timestamp: chrono::Utc::now(),
        };

        debug!("Detected USDC transfer: tx={}, amount={}", tx_hash, event.amount);

        self.store_event(&event).await?;

        Ok(())
    }

    /// Store event in database
    async fn store_event(&self, event: &PaymentEvent) -> Result<()> {
        sqlx::query(
            r#"
            INSERT INTO payments (tx_hash, from_address, to_address, amount, block_number, timestamp, status)
            VALUES ($1, $2, $3, $4, $5, $6, 'detected')
            ON CONFLICT (tx_hash) DO NOTHING
            "#
        )
        .bind(&event.tx_hash)
        .bind(&event.from)
        .bind(&event.to)
        .bind(&event.amount)
        .bind(event.block_number as i64)
        .bind(event.timestamp)
        .execute(&self.db)
        .await?;

        Ok(())
    }

    /// Verify if a payment matches expected criteria
    pub async fn verify_payment(
        &self,
        tx_hash: &str,
        expected_amount: f64,
        recipient_address: &str,
    ) -> Result<bool> {
        let normalized_recipient = recipient_address.to_lowercase();

        let result: Option<(String, String)> = sqlx::query_as(
            r#"
            SELECT amount, to_address FROM payments
            WHERE tx_hash = $1 AND status = 'detected'
            "#
        )
        .bind(tx_hash)
        .fetch_optional(&self.db)
        .await?;

        if let Some((amount_str, to_address)) = result {
            let amount: f64 = amount_str.parse()?;
            let to_lower = to_address.to_lowercase();

            let amount_matches = (amount - expected_amount).abs() < 0.000001;
            let recipient_matches = to_lower == normalized_recipient;

            let verified = amount_matches && recipient_matches;

            if verified {
                sqlx::query(
                    "UPDATE payments SET status = 'verified' WHERE tx_hash = $1"
                )
                .bind(tx_hash)
                .execute(&self.db)
                .await?;

                info!("Payment verified: tx={}", tx_hash);
            }

            Ok(verified)
        } else {
            Ok(false)
        }
    }
}
