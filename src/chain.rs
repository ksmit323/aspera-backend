//! Payment rails and shared product constants for Aspera multi-rail USDC checkout.
//!
//! Each enabled rail has a USDC contract, decimals, confirmation depth, and RPC
//! loaded from config at boot. Product price is always tracked as micro-USD
//! (6-decimal accounting); token raw amounts are derived per rail decimals.

/// Keccak256("Transfer(address,address,uint256)") topic for ERC-20 Transfer events.
pub const TRANSFER_TOPIC: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

/// Product price in micro-USD (50.00 USD). Always 6-decimal accounting, independent of token decimals.
pub const EXPECTED_AMOUNT_MICROS: u64 = 50_000_000;

/// Human-readable display string for the expected amount (responses only).
pub const EXPECTED_AMOUNT_DISPLAY: &str = "50.00";

/// Maximum download *starts* allowed before a successful delivery completes.
pub const DOWNLOAD_MAX_ATTEMPTS: i64 = 3;

/// Lifetime of a download token in seconds (24 hours).
pub const DOWNLOAD_TOKEN_EXPIRY_SECS: i64 = 86400;

/// Static definition of a payment rail (enabled at runtime via config/RPC).
#[derive(Debug, Clone, Copy)]
pub struct RailDef {
    pub chain_id: u64,
    pub name: &'static str,
    pub usdc: &'static str,
    /// ERC-20 decimals for this rail's USDC (Circle native = 6; Binance-peg BNB = 18).
    pub decimals: u8,
    pub min_confirmations: u64,
    /// Env var for this rail's RPC (Base also accepts legacy `RPC_URL`).
    pub rpc_env: &'static str,
    /// Env var that can override the default USDC address.
    pub usdc_env: Option<&'static str>,
}

/// Product shortlist: Base, Ethereum, Arbitrum, BNB Chain.
/// Preference order for smart-default is encoded on the frontend (Base → Arbitrum → BNB → Ethereum).
pub const RAIL_DEFS: &[RailDef] = &[
    RailDef {
        chain_id: 8453,
        name: "Base",
        usdc: "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
        decimals: 6,
        min_confirmations: 2,
        rpc_env: "RPC_URL_BASE",
        usdc_env: Some("USDC_BASE"),
    },
    RailDef {
        chain_id: 1,
        name: "Ethereum",
        usdc: "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48",
        decimals: 6,
        // Match L2 rails: $50 digital good prioritizes checkout speed over deep L1 finality.
        // (Deep reorgs past 2 blocks are rare; underpay/wrong-tx still fail the log checks.)
        min_confirmations: 2,
        rpc_env: "RPC_URL_ETHEREUM",
        usdc_env: Some("USDC_ETHEREUM"),
    },
    RailDef {
        chain_id: 42161,
        name: "Arbitrum",
        usdc: "0xaf88d065e77c8cc2239327c5edb3a432268e5831",
        decimals: 6,
        min_confirmations: 2,
        rpc_env: "RPC_URL_ARBITRUM",
        usdc_env: Some("USDC_ARBITRUM"),
    },
    RailDef {
        chain_id: 56,
        name: "BNB Chain",
        // Binance-peg USDC (18 decimals) — what most wallets show as "USDC" on BNB.
        usdc: "0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d",
        decimals: 18,
        min_confirmations: 3,
        rpc_env: "RPC_URL_BNB",
        usdc_env: Some("USDC_BNB"),
    },
];

/// Smart-default preference: Base → Arbitrum → BNB Chain → Ethereum.
pub const RAIL_PREFERENCE_ORDER: &[u64] = &[8453, 42161, 56, 1];

/// Convert product micro-USD (`EXPECTED_AMOUNT_MICROS` style) to token raw units for a rail.
///
/// Example: $50 = 50_000_000 micros → 50e6 raw at 6 decimals, 50e18 raw at 18 decimals.
pub fn token_amount_raw(product_micros: u64, decimals: u8) -> u128 {
    let product = product_micros as u128;
    if decimals >= 6 {
        product * 10u128.pow((decimals - 6) as u32)
    } else {
        // Unlikely for USDC; truncate rather than panic.
        product / 10u128.pow((6 - decimals) as u32)
    }
}

/// Inverse of `token_amount_raw` for SQLite audit storage (micro-USD fits i64 for sane pays).
pub fn token_raw_to_product_micros(paid_raw: u128, decimals: u8) -> i64 {
    let micros = if decimals >= 6 {
        paid_raw / 10u128.pow((decimals - 6) as u32)
    } else {
        paid_raw.saturating_mul(10u128.pow((6 - decimals) as u32))
    };
    i64::try_from(micros.min(i64::MAX as u128)).unwrap_or(i64::MAX)
}

/// Runtime rail after config resolution (RPC + USDC present).
#[derive(Debug, Clone)]
pub struct Rail {
    pub chain_id: u64,
    pub name: String,
    pub usdc: String,
    pub decimals: u8,
    pub min_confirmations: u64,
    pub rpc_url: String,
}

impl Rail {
    /// Raw token amount for the fixed product price on this rail.
    pub fn expected_token_raw(&self) -> u128 {
        token_amount_raw(EXPECTED_AMOUNT_MICROS, self.decimals)
    }

    /// Decimal string of raw amount (safe for JSON; avoids i64 overflow on 18-decimal rails).
    pub fn expected_token_raw_str(&self) -> String {
        self.expected_token_raw().to_string()
    }
}

/// Base rail defaults (derived from `RAIL_DEFS[0]` — keep Base first in that table).
pub const CHAIN_ID: u64 = RAIL_DEFS[0].chain_id;
/// Used by verifier unit tests (and as the default Base USDC identity).
#[allow(dead_code)]
pub const USDC_BASE: &str = RAIL_DEFS[0].usdc;
/// Used by verifier unit tests.
#[allow(dead_code)]
pub const MIN_CONFIRMATIONS: u64 = RAIL_DEFS[0].min_confirmations;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_decimal_raw_is_micros() {
        assert_eq!(token_amount_raw(50_000_000, 6), 50_000_000);
    }

    #[test]
    fn eighteen_decimal_raw_is_50e18() {
        assert_eq!(
            token_amount_raw(50_000_000, 18),
            50_000_000u128 * 10u128.pow(12)
        );
        assert_eq!(token_amount_raw(50_000_000, 18), 50u128 * 10u128.pow(18));
    }
}
