use ethers::{
    prelude::*,
    providers::{Provider, Ws, StreamExt},
    types::{Address, Filter, U256, H256},
};
use sqlx::PgPool;
use std::sync::Arc;
use tracing::{info, error, debug};
use anyhow::Result;

/// USDC contract addresses by chain
pub const USDC_CONTRACTS: &[(&str, &str)] = &[
    ("ethereum", "0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48"),
    ("polygon", "0x2791Bca1f2de4661ED88A30C99A7a9449Aa84174"),
    ("arbitrum", "0xFF970A61A04b1cA14834A43f5dE4533eBDDB5CC8"),
    ("base", "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"),
];

/// ERC20 Transfer event signature
const TRANSFER_EVENT_SIG: &str = "Transfer(address,address,uint256)";

#[derive(Debug, Clone)]
pub struct IndexerConfig {
    pub rpc_url: String,
    pub chain_id: u64,
    pub usdc_address: Address,
    pub start_block: u64,
}

#[derive(Debug, Clone)]
pub struct PaymentEvent {
    pub tx_hash: String,
    pub from: String,
    pub to: String,
    pub amount: String,
    pub block_number: u64,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

pub struct EvmIndexer {
    provider: Arc<Provider<Ws>>,
    config: IndexerConfig,
    db: PgPool,
}

impl EvmIndexer {
    pub async fn new(config: IndexerConfig, db: PgPool) -> Result<Self> {
        let provider = Provider::<Ws>::connect(&config.rpc_url).await?;
        
        info!("Connected to EVM node at {}", config.rpc_url);
        
        Ok(Self {
            provider: Arc::new(provider),
            config,
            db,
        })
    }

    /// Start indexing USDC transfers
    pub async fn start_indexing(&self) -> Result<()> {
        let usdc_address = self.config.usdc_address;
        
        // Create filter for USDC Transfer events
        let filter = Filter::new()
            .address(usdc_address)
            .event(TRANSFER_EVENT_SIG)
            .from_block(self.config.start_block);

        info!("Starting indexer for USDC at {:?}", usdc_address);

        // Subscribe to new events
        let mut stream = self.provider.subscribe_logs(&filter).await?;

        while let Some(log) = stream.next().await {
            if let Err(e) = self.process_log(&log).await {
                error!("Error processing log: {}", e);
            }
        }

        Ok(())
    }

    /// Process a single transfer event
    async fn process_log(&self, log: &ethers::types::Log) -> Result<()> {
        // Parse the log data
        let tx_hash = format!("{:?}", log.transaction_hash.unwrap_or_default());
        let from = format!("0x{}", hex::encode(&log.topics[1].as_bytes()[12..]));
        let to = format!("0x{}", hex::encode(&log.topics[2].as_bytes()[12..]));
        
        // Parse amount from data field
        let amount = if log.data.len() >= 32 {
            let amount_u256 = U256::from_big_endian(&log.data[0..32]);
            // USDC has 6 decimals, so divide by 10^6
            let amount_decimal = amount_u256.as_u128() as f64 / 1_000_000.0;
            format!("{:.6}", amount_decimal)
        } else {
            "0".to_string()
        };

        let block_number = log.block_number.unwrap_or_default().as_u64();

        // Get block timestamp
        let timestamp = if let Some(block_num) = log.block_number {
            match self.provider.get_block(block_num).await? {
                Some(block) => block.timestamp.as_u64() as i64,
                None => chrono::Utc::now().timestamp(),
            }
        } else {
            chrono::Utc::now().timestamp()
        };

        let event = PaymentEvent {
            tx_hash: tx_hash.clone(),
            from,
            to,
            amount,
            block_number,
            timestamp: chrono::DateTime::from_timestamp(timestamp, 0)
                .unwrap_or_else(|| chrono::Utc::now()),
        };

        debug!("Detected USDC transfer: {:?}", event);

        // Store in database
        self.store_event(&event).await?;

        info!("Stored payment event: tx={}, amount={}", tx_hash, event.amount);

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

            // Check if amount matches (with small tolerance for floating point)
            let amount_matches = (amount - expected_amount).abs() < 0.000001;
            let recipient_matches = to_lower == normalized_recipient;

            let verified = amount_matches && recipient_matches;

            if verified {
                // Update status to verified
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
