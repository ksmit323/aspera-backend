// Constants for the payment flow (Base USDC).
// Central source of truth for amounts, limits, and expiry (used across orders, download, verifier).
// The module allow is kept only for any truly unused consts in current wiring.

#![allow(dead_code)]

pub const USDC_BASE: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
pub const CHAIN_ID: u64 = 8453;
pub const TRANSFER_TOPIC: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
pub const MIN_CONFIRMATIONS: u64 = 2;

// Payment and download constants (replaces previous magic literals).
pub const EXPECTED_AMOUNT_MICROS: u64 = 50_000_000;
pub const DOWNLOAD_MAX_ATTEMPTS: i64 = 3;
pub const DOWNLOAD_TOKEN_EXPIRY_SECS: i64 = 86400;
