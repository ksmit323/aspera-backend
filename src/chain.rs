//! Constants for the Aspera USDC payment flow on Base (chain ID 8453).
//!
//! These provide a single source of truth for contract addresses, topics, amounts,
//! and limits used by the verifier, order creation, and download logic.

/// USDC token contract address on Base mainnet (ERC-20).
pub const USDC_BASE: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";

/// Chain ID for Base mainnet.
pub const CHAIN_ID: u64 = 8453;

/// Keccak256("Transfer(address,address,uint256)") topic for ERC-20 Transfer events.
/// Used by the on-chain verifier to identify relevant logs (not tx input).
pub const TRANSFER_TOPIC: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

/// Minimum number of confirmations required before considering a tx final (2 on Base).
pub const MIN_CONFIRMATIONS: u64 = 2;

/// Expected payment amount in micro-USDC (1.00 USD).
/// Used for order creation and verification (strict >= check).
pub const EXPECTED_AMOUNT_MICROS: u64 = 50_000_000;

/// Human-readable display string for the expected amount (used only in responses).
pub const EXPECTED_AMOUNT_DISPLAY: &str = "50.00";

/// Maximum download *starts* allowed before a successful delivery completes.
/// Business rule: one successful download per payment. Extra attempts exist only
/// so buyers can retry when a transfer fails mid-stream (network drop, etc.).
pub const DOWNLOAD_MAX_ATTEMPTS: i64 = 3;

/// Lifetime of a download token in seconds (24 hours).
pub const DOWNLOAD_TOKEN_EXPIRY_SECS: i64 = 86400;
