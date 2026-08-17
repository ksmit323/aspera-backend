//! Payment rails and shared product constants for Aspera multi-rail USDC/USDT checkout.
//!
//! Each enabled rail has an accepted set of official stable contracts (USDC + USDT),
//! per-token decimals, confirmation depth, and RPC loaded from config at boot.
//! Product price is always tracked as micro-USD (6-decimal accounting); token raw
//! amounts are derived per token decimals (KTD6).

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

/// An accepted token on a rail (official stable with per-token decimals — KTD6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedToken {
    pub symbol: &'static str,
    pub contract: String,
    pub decimals: u8,
}

impl AcceptedToken {
    /// Raw token amount for the fixed product price for this token's decimals.
    #[allow(dead_code)]
    pub fn expected_token_raw(&self) -> u128 {
        token_amount_raw(EXPECTED_AMOUNT_MICROS, self.decimals)
    }

    /// Decimal string of raw amount (safe for JSON; avoids i64 overflow on 18-decimal rails).
    #[allow(dead_code)]
    pub fn expected_token_raw_str(&self) -> String {
        self.expected_token_raw().to_string()
    }
}

/// Static definition of a payment rail (enabled at runtime via config/RPC).
#[derive(Debug, Clone, Copy)]
pub struct RailDef {
    pub chain_id: u64,
    pub name: &'static str,
    pub usdc: &'static str,
    /// ERC-20 decimals for this rail's USDC (Circle native = 6; Binance-peg BNB = 18).
    pub decimals: u8,
    /// Official Tether USDT contract for this rail (KTD1 pin; wallet-canonical where Tether.to lists only Ethereum).
    pub usdt: &'static str,
    /// ERC-20 decimals for this rail's USDT (KTD6 — per-token, not rail).
    pub usdt_decimals: u8,
    pub min_confirmations: u64,
    /// Env var for this rail's RPC (Base also accepts legacy `RPC_URL`).
    pub rpc_env: &'static str,
    /// Env var that can override the default USDC address.
    pub usdc_env: Option<&'static str>,
    /// Env var that can override the default USDT address (decimals stay the KTD1 pin).
    pub usdt_env: Option<&'static str>,
}

/// Product shortlist: Base, Ethereum, Arbitrum, BNB Chain.
/// Preference order for smart-default is encoded on the frontend (Base → Arbitrum → BNB → Ethereum).
pub const RAIL_DEFS: &[RailDef] = &[
    RailDef {
        chain_id: 8453,
        name: "Base",
        usdc: "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
        decimals: 6,
        // Wallet-canonical USDT on Base (explorer/wallet-canonical; same peg convention as BNB USDC).
        usdt: "0xfde4c96c8593536e31f229ea8f37b2ada2699bb2",
        usdt_decimals: 6,
        min_confirmations: 2,
        rpc_env: "RPC_URL_BASE",
        usdc_env: Some("USDC_BASE"),
        usdt_env: Some("USDT_BASE"),
    },
    RailDef {
        chain_id: 1,
        name: "Ethereum",
        usdc: "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48",
        decimals: 6,
        // Tether official Ethereum USDT (tether.to supported protocols).
        usdt: "0xdac17f958d2ee523a2206206994597c13d831ec7",
        usdt_decimals: 6,
        // Match L2 rails: $50 digital good prioritizes checkout speed over deep L1 finality.
        // (Deep reorgs past 2 blocks are rare; underpay/wrong-tx still fail the log checks.)
        min_confirmations: 2,
        rpc_env: "RPC_URL_ETHEREUM",
        usdc_env: Some("USDC_ETHEREUM"),
        usdt_env: Some("USDT_ETHEREUM"),
    },
    RailDef {
        chain_id: 42161,
        name: "Arbitrum",
        usdc: "0xaf88d065e77c8cc2239327c5edb3a432268e5831",
        decimals: 6,
        min_confirmations: 2,
        rpc_env: "RPC_URL_ARBITRUM",
        usdc_env: Some("USDC_ARBITRUM"),
        // Wallet-canonical USDT on Arbitrum.
        usdt: "0xfd086bc7cd5c481dcc9c85ebe478a1c0b69fcbb9",
        usdt_decimals: 6,
        usdt_env: Some("USDT_ARBITRUM"),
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
        // Wallet-canonical USDT on BNB (18 decimals; 50e18 raw for $50).
        usdt: "0x55d398326f99059ff775485246999027b3197955",
        usdt_decimals: 18,
        usdt_env: Some("USDT_BNB"),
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

/// Runtime rail after config resolution (RPC + accepted-set present).
#[derive(Debug, Clone)]
pub struct Rail {
    pub chain_id: u64,
    pub name: String,
    pub usdc: String,
    pub decimals: u8,
    pub min_confirmations: u64,
    pub rpc_url: String,
    /// Accepted official tokens on this rail (USDC first, USDT second — KTD1/KTD6).
    pub tokens: Vec<AcceptedToken>,
}

impl Rail {
    /// Raw token amount for the fixed product price on this rail (USDC projection — KTD2 backward compat).
    pub fn expected_token_raw(&self) -> u128 {
        token_amount_raw(EXPECTED_AMOUNT_MICROS, self.decimals)
    }

    /// Decimal string of raw amount (safe for JSON; avoids i64 overflow on 18-decimal rails).
    pub fn expected_token_raw_str(&self) -> String {
        self.expected_token_raw().to_string()
    }

    /// Whether the given contract (any case) is in this rail's accepted set.
    #[allow(dead_code)]
    pub fn contains_contract(&self, contract: &str) -> bool {
        let lc = contract.to_lowercase();
        self.tokens.iter().any(|t| t.contract == lc)
    }

    /// Lookup accepted token by contract (case-insensitive).
    #[allow(dead_code)]
    pub fn token_by_contract(&self, contract: &str) -> Option<&AcceptedToken> {
        let lc = contract.to_lowercase();
        self.tokens.iter().find(|t| t.contract == lc)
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

    #[test]
    fn rail_defs_have_four_rails_with_usdc_and_usdt_ktd1_pins() {
        assert_eq!(RAIL_DEFS.len(), 4);
        let cases: &[(u64, &str, &str, u8, &str, u8)] = &[
            (
                8453,
                "Base",
                "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913",
                6,
                "0xfde4c96c8593536e31f229ea8f37b2ada2699bb2",
                6,
            ),
            (
                1,
                "Ethereum",
                "0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48",
                6,
                "0xdac17f958d2ee523a2206206994597c13d831ec7",
                6,
            ),
            (
                42161,
                "Arbitrum",
                "0xaf88d065e77c8cc2239327c5edb3a432268e5831",
                6,
                "0xfd086bc7cd5c481dcc9c85ebe478a1c0b69fcbb9",
                6,
            ),
            (
                56,
                "BNB Chain",
                "0x8ac76a51cc950d9822d68b83fe1ad97b32cd580d",
                18,
                "0x55d398326f99059ff775485246999027b3197955",
                18,
            ),
        ];
        for (chain_id, name, usdc, dec, usdt, usdt_dec) in cases {
            let def = RAIL_DEFS
                .iter()
                .find(|d| d.chain_id == *chain_id)
                .unwrap_or_else(|| panic!("missing RailDef for chain {chain_id}"));
            assert_eq!(def.name, *name, "name mismatch for chain {chain_id}");
            assert_eq!(
                def.usdc.to_lowercase(),
                usdc.to_lowercase(),
                "USDC pin mismatch for chain {chain_id}"
            );
            assert_eq!(
                def.decimals, *dec,
                "USDC decimals mismatch for chain {chain_id}"
            );
            assert_eq!(
                def.usdt.to_lowercase(),
                usdt.to_lowercase(),
                "USDT pin mismatch for chain {chain_id}"
            );
            assert_eq!(
                def.usdt_decimals, *usdt_dec,
                "USDT decimals mismatch for chain {chain_id}"
            );
            assert!(
                def.usdc_env.is_some(),
                "usdc_env missing for chain {chain_id}"
            );
            assert!(
                def.usdt_env.is_some(),
                "usdt_env missing for chain {chain_id}"
            );
        }
    }

    #[test]
    fn usdc_projection_matches_rail_def() {
        // Each RailDef's USDC projection fields are the historical USDC values — KTD2.
        for def in RAIL_DEFS {
            // decimals field is the USDC projection; usdc field is the USDC contract.
            assert!(
                !def.usdc.is_empty(),
                "usdc empty for chain {}",
                def.chain_id
            );
            // Ensure the USDC projection raw amount matches per-token math (KTD6).
            let raw_via_helper = token_amount_raw(EXPECTED_AMOUNT_MICROS, def.decimals);
            let token = AcceptedToken {
                symbol: "USDC",
                contract: def.usdc.to_lowercase(),
                decimals: def.decimals,
            };
            assert_eq!(
                token.expected_token_raw(),
                raw_via_helper,
                "USDC projection raw mismatch for chain {}",
                def.chain_id
            );
        }
    }

    #[test]
    fn usdt_decimals_own_raw_math_not_rail_decimals() {
        // KTD6: per-token decimals own raw-amount math. A later mismatch must not silently misprice.
        // For 6-decimal USDT, $50 is 50e6; for 18-decimal (BNB) it is 50e18.
        for def in RAIL_DEFS {
            let usdt_raw = token_amount_raw(EXPECTED_AMOUNT_MICROS, def.usdt_decimals);
            let expected = if def.usdt_decimals == 6 {
                50_000_000u128
            } else if def.usdt_decimals == 18 {
                50u128 * 10u128.pow(18)
            } else {
                panic!("unexpected usdt_decimals {}", def.usdt_decimals);
            };
            assert_eq!(
                usdt_raw, expected,
                "USDT raw mismatch for chain {}",
                def.chain_id
            );
            // USDT override must still use pinned decimals (KTD1): changing contract does not change decimals.
            let overridden = AcceptedToken {
                symbol: "USDT",
                contract: "0x1111111111111111111111111111111111111111".to_string(),
                decimals: def.usdt_decimals, // pinned, not derived from contract
            };
            assert_eq!(
                overridden.expected_token_raw(),
                expected,
                "override decimals not pinned for chain {}",
                def.chain_id
            );
        }
    }

    #[test]
    fn unofficial_address_not_in_any_rail_set() {
        let unofficial = "0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef";
        for def in RAIL_DEFS {
            assert_ne!(
                def.usdc.to_lowercase(),
                unofficial,
                "unofficial collides with USDC on chain {}",
                def.chain_id
            );
            assert_ne!(
                def.usdt.to_lowercase(),
                unofficial,
                "unofficial collides with USDT on chain {}",
                def.chain_id
            );
        }
        // Also check runtime helper contains_contract would be false — simulate with AcceptedTokens.
        for def in RAIL_DEFS {
            let tokens = vec![
                AcceptedToken {
                    symbol: "USDC",
                    contract: def.usdc.to_lowercase(),
                    decimals: def.decimals,
                },
                AcceptedToken {
                    symbol: "USDT",
                    contract: def.usdt.to_lowercase(),
                    decimals: def.usdt_decimals,
                },
            ];
            let rail = Rail {
                chain_id: def.chain_id,
                name: def.name.to_string(),
                usdc: def.usdc.to_lowercase(),
                decimals: def.decimals,
                min_confirmations: def.min_confirmations,
                rpc_url: "http://example".to_string(),
                tokens,
            };
            assert!(
                !rail.contains_contract(unofficial),
                "unofficial should not be in accepted set for chain {}",
                def.chain_id
            );
            assert!(
                rail.contains_contract(def.usdc),
                "USDC should be in set for chain {}",
                def.chain_id
            );
            assert!(
                rail.contains_contract(def.usdt),
                "USDT should be in set for chain {}",
                def.chain_id
            );
            // Case-insensitive lookup
            assert!(rail.contains_contract(&def.usdt.to_uppercase()));
        }
    }

    #[test]
    fn accepted_token_raw_helpers() {
        let six = AcceptedToken {
            symbol: "USDC",
            contract: "0xabc".to_string(),
            decimals: 6,
        };
        assert_eq!(six.expected_token_raw(), 50_000_000);
        assert_eq!(six.expected_token_raw_str(), "50000000");
        let eighteen = AcceptedToken {
            symbol: "USDT",
            contract: "0xdef".to_string(),
            decimals: 18,
        };
        assert_eq!(eighteen.expected_token_raw(), 50u128 * 10u128.pow(18));
    }
}
