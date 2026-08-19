//! Tron Base58Check address codec and official Tether USDT pin (U1).
//!
//! Product identity for Tron is checksum-valid Base58Check `T…` (Bitcoin alphabet,
//! version `0x41`, SHA-256d checksum). Hex / 20-byte is RPC-internal only and is
//! derived by dropping the `0x41` prefix. Never lowercase `T…` — Base58Check is
//! case-sensitive and lowercasing must be rejected (KTD3).
//!
//! Official Tether USDT on Tron: `TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t` →
//! `0xa614f803b6fd780986a42c78ec9c7f77e6ded13c`, 6 decimals. Fifty whole tokens
//! is `50_000_000` raw (`token_amount_raw` with 6 decimals).
//!
//! This module intentionally does not touch EVM rails (`RAIL_DEFS`) and keeps
//! `validate_wallet_address` (EVM `0x` hex) unchanged.

#![allow(dead_code)]

use sha2::{Digest, Sha256};

use crate::chain::AcceptedToken;

/// Tron mainnet JSON-RPC chain id (KTD2). Clients branch on `kind`, not this number,
/// but create-order still binds by it.
pub const TRON_CHAIN_ID: u64 = 728126428;

/// Whether `chain_id` is the Tron chain (KTD2 / KTD1 helper).
pub fn is_tron_chain_id(chain_id: u64) -> bool {
    chain_id == TRON_CHAIN_ID
}

/// Official Tether USDT on Tron — product identity `T…` (verbatim, checksum-valid).
pub const TRON_USDT_T_ADDR: &str = "TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6t";

/// 20-byte hex of the official USDT contract (lowercase, `0x` prefix) — wire form
/// for JSON-RPC `log.address` and topic compares (KTD3).
pub const TRON_USDT_HEX: &str = "0xa614f803b6fd780986a42c78ec9c7f77e6ded13c";

/// Official USDT decimals on Tron (KTD3) — same as micro-USD, so `$50 = 50_000_000` raw.
pub const TRON_USDT_DECIMALS: u8 = 6;

/// Expected raw amount for `$50` of Tron USDT (50 whole tokens, 6 decimals).
pub const TRON_USDT_AMOUNT_RAW: u128 = 50_000_000;

/// Returns the 20-byte address bytes of the official Tron USDT contract.
pub fn tron_usdt_20_bytes() -> [u8; 20] {
    hex_to_20(TRON_USDT_HEX).expect("TRON_USDT_HEX is a valid 20-byte hex literal")
}

/// Raw amount for `$50` derived via the shared `token_amount_raw` helper (KTD3).
/// Must equal `TRON_USDT_AMOUNT_RAW`.
pub fn tron_usdt_expected_raw() -> u128 {
    crate::chain::token_amount_raw(crate::chain::EXPECTED_AMOUNT_MICROS, TRON_USDT_DECIMALS)
}

/// Tron payment rail — separate optional slot on AppState (KTD1, KTD5).
///
/// Not inserted into the EVM `HashMap<u64, Rail>`. Enabled only when
/// `RPC_URL_TRON` + checksum-valid `RECIPIENT_WALLET_TRON` are present and
/// `ENABLE_RAIL_TRON` is not an explicit disable. Product identity stays `T…`
/// (never lowercased); 20-byte wire form is derived by dropping `0x41` for
/// JSON-RPC / ABI compares. USDT-only accepted set (KTD3).
#[derive(Debug, Clone)]
pub struct TronRail {
    /// Always `TRON_CHAIN_ID` (728126428) — clients branch on `kind`, not this number.
    pub chain_id: u64,
    pub name: String,
    pub rpc_url: String,
    /// Verbatim checksum-valid `T…` Tron recipient (never lowercased).
    pub recipient: String,
    /// 20-byte wire form of `recipient` (for JSON-RPC log compares).
    pub recipient_bytes: [u8; 20],
    /// Official USDT contract `T…` for this rail (pin or `USDT_TRON` override, verbatim).
    pub usdt_contract: String,
    /// 20-byte wire form of `usdt_contract`.
    pub usdt_20: [u8; 20],
    pub decimals: u8,
    /// USDT-only accepted set advertised to the frontend (KTD3).
    pub tokens: Vec<AcceptedToken>,
    /// Optional `TRON_PRO_API_KEY` — sent as `TRON-PRO-API-KEY` on Tron RPC (KTD5).
    pub tron_pro_api_key: Option<String>,
}

/// Validate that `addr` is a checksum-valid Tron Base58Check `T…` address.
///
/// Returns `false` for `0x` hex, wrong length, wrong prefix, or bad checksum.
/// This is the product-identity validator for Tron (parallel to `orders::validate_wallet_address` for EVM).
pub fn validate_tron_address(addr: &str) -> bool {
    tron_address_to_bytes(addr).is_ok()
}

/// Decode a `T…` Tron address to its 20-byte wire form (dropping `0x41`).
///
/// Errors on `0x` hex, bad Base58, wrong length, bad checksum, or non-`0x41` version.
/// The input is not lowercased — a lowercased `T…` fails checksum by design.
pub fn tron_address_to_bytes(addr: &str) -> Result<[u8; 20], String> {
    let payload = decode_tron_payload(addr)?;
    let mut out = [0u8; 20];
    out.copy_from_slice(&payload[1..]);
    Ok(out)
}

/// Encode 20-byte wire bytes to a checksum-valid `T…` Tron address.
///
/// The inverse of `tron_address_to_bytes`. Never lowercases.
pub fn tron_bytes_to_address(bytes: &[u8; 20]) -> String {
    let mut payload = [0u8; 21];
    payload[0] = 0x41;
    payload[1..].copy_from_slice(bytes);
    let checksum = checksum_of(&payload);
    let mut full = [0u8; 25];
    full[..21].copy_from_slice(&payload);
    full[21..].copy_from_slice(&checksum);
    bs58::encode(full)
        .with_alphabet(bs58::Alphabet::BITCOIN)
        .into_string()
}

/// Convert a `T…` address to `0x`-prefixed 40-hex (lowercase) wire string.
/// Convenience for JSON-RPC log comparisons where a hex string is needed.
pub fn tron_address_to_hex(addr: &str) -> Result<String, String> {
    let bytes = tron_address_to_bytes(addr)?;
    Ok(format!("0x{}", hex::encode(bytes)))
}

/// Decode a `T…` address to 21-byte payload (`0x41` + 20). Lower-level; prefer
/// `tron_address_to_bytes` when the 20-byte wire form is needed.
pub fn decode_tron_address(addr: &str) -> Result<[u8; 21], String> {
    decode_tron_payload(addr)
}

fn decode_tron_payload(addr: &str) -> Result<[u8; 21], String> {
    if addr.starts_with("0x") || addr.starts_with("0X") {
        return Err("not a Tron Base58Check address: starts with 0x".to_string());
    }
    let decoded = bs58::decode(addr)
        .with_alphabet(bs58::Alphabet::BITCOIN)
        .into_vec()
        .map_err(|e| format!("base58 decode failed: {e}"))?;

    if decoded.len() != 25 {
        return Err(format!(
            "invalid Tron address length: expected 25 bytes (21 payload + 4 checksum), got {}",
            decoded.len()
        ));
    }

    let (payload, checksum) = decoded.split_at(21);
    if payload[0] != 0x41 {
        return Err(format!(
            "invalid Tron address version: expected 0x41, got 0x{:02x}",
            payload[0]
        ));
    }

    let expected = checksum_of(payload);
    if checksum != expected {
        return Err("invalid Tron address checksum".to_string());
    }

    let mut out = [0u8; 21];
    out.copy_from_slice(payload);
    Ok(out)
}

fn checksum_of(payload: &[u8]) -> [u8; 4] {
    let second = Sha256::digest(Sha256::digest(payload));
    let mut out = [0u8; 4];
    out.copy_from_slice(&second[0..4]);
    out
}

fn hex_to_20(hex_str: &str) -> Result<[u8; 20], String> {
    let h = hex_str
        .strip_prefix("0x")
        .or_else(|| hex_str.strip_prefix("0X"))
        .unwrap_or(hex_str);
    let bytes = hex::decode(h).map_err(|e| format!("hex decode failed: {e}"))?;
    if bytes.len() != 20 {
        return Err(format!("expected 20 bytes, got {}", bytes.len()));
    }
    let mut out = [0u8; 20];
    out.copy_from_slice(&bytes);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain;

    #[test]
    fn official_usdt_t_decodes_to_pinned_20_bytes_and_round_trips() {
        let bytes = tron_address_to_bytes(TRON_USDT_T_ADDR).expect("official USDT T… must decode");
        let expected_hex = TRON_USDT_HEX;
        let expected_bytes = hex_to_20(expected_hex).unwrap();
        assert_eq!(
            bytes, expected_bytes,
            "official USDT T… must decode to pinned 20-byte 0xa614..."
        );
        // Encode must round-trip to the same verbatim T… (checksum case preserved)
        let encoded = tron_bytes_to_address(&bytes);
        assert_eq!(
            encoded, TRON_USDT_T_ADDR,
            "round-trip encode must preserve checksum case"
        );
        // Also via hex helper
        let hex = tron_address_to_hex(TRON_USDT_T_ADDR).unwrap();
        assert!(
            hex.eq_ignore_ascii_case(TRON_USDT_HEX),
            "hex helper must match pinned hex"
        );
        assert_eq!(hex, TRON_USDT_HEX, "hex helper must be lowercase");
    }

    #[test]
    fn fifty_raw_for_six_decimal_usdt_is_50_000_000() {
        assert_eq!(TRON_USDT_AMOUNT_RAW, 50_000_000);
        assert_eq!(tron_usdt_expected_raw(), 50_000_000);
        assert_eq!(
            tron_usdt_expected_raw(),
            chain::token_amount_raw(chain::EXPECTED_AMOUNT_MICROS, TRON_USDT_DECIMALS)
        );
        assert_eq!(
            tron_usdt_expected_raw(),
            chain::token_amount_raw(chain::EXPECTED_AMOUNT_MICROS, 6)
        );
        // Via AcceptedToken helper as well
        let token = chain::AcceptedToken {
            symbol: "USDT",
            contract: TRON_USDT_T_ADDR.to_string(),
            decimals: TRON_USDT_DECIMALS,
        };
        assert_eq!(token.expected_token_raw(), 50_000_000);
        assert_eq!(token.expected_token_raw_str(), "50000000");
    }

    #[test]
    fn lowercased_official_usdt_fails_checksum() {
        let lower = TRON_USDT_T_ADDR.to_ascii_lowercase();
        assert_ne!(lower, TRON_USDT_T_ADDR);
        assert!(
            tron_address_to_bytes(&lower).is_err(),
            "lowercased T… must be rejected (checksum)"
        );
        assert!(
            !validate_tron_address(&lower),
            "validate must reject lowercased"
        );
    }

    #[test]
    fn hex_0x_address_is_not_valid_tron_product_address() {
        let hex_addr = "0xa614f803b6fd780986a42c78ec9c7f77e6ded13c";
        assert!(
            tron_address_to_bytes(hex_addr).is_err(),
            "0x hex must not be valid Tron product identity"
        );
        assert!(!validate_tron_address(hex_addr));
        // Also the 0x form of a valid EVM address
        let evm_like = "0x0000000000000000000000000000000000000001";
        assert!(!validate_tron_address(evm_like));
    }

    #[test]
    fn truncated_or_wrong_checksum_is_rejected() {
        // Truncated: drop last char
        let truncated = &TRON_USDT_T_ADDR[..TRON_USDT_T_ADDR.len() - 1];
        assert!(
            tron_address_to_bytes(truncated).is_err(),
            "truncated T… must be rejected"
        );
        assert!(!validate_tron_address(truncated));

        // Wrong checksum: flip last char (T… is Base58, so change to a different valid char)
        let mut wrong = TRON_USDT_T_ADDR.to_string();
        // Ensure we change last char to something different but still Base58-valid
        let last = wrong.pop().unwrap();
        let replacement = if last == 't' { 's' } else { 't' };
        wrong.push(replacement);
        assert_ne!(wrong, TRON_USDT_T_ADDR);
        assert!(
            tron_address_to_bytes(&wrong).is_err(),
            "wrong-checksum T… must be rejected: {wrong}"
        );
        assert!(!validate_tron_address(&wrong));

        // Empty and garbage
        assert!(!validate_tron_address(""));
        assert!(!validate_tron_address("not-an-address"));
        assert!(tron_address_to_bytes("").is_err());
    }

    #[test]
    fn validate_round_trip_on_generated_addresses() {
        // A couple of deterministic 20-byte samples to verify encode/decode round-trip
        let samples: [[u8; 20]; 3] = [
            [0x00; 20],
            [0xff; 20],
            hex_to_20("0x1234567890abcdef1234567890abcdef12345678").unwrap(),
        ];
        for bytes in samples {
            let addr = tron_bytes_to_address(&bytes);
            assert!(
                addr.starts_with('T'),
                "Tron address must start with T, got {addr}"
            );
            assert!(
                validate_tron_address(&addr),
                "generated address must validate: {addr}"
            );
            let decoded = tron_address_to_bytes(&addr).unwrap();
            assert_eq!(decoded, bytes, "round-trip must preserve bytes");
        }
    }

    #[test]
    fn tron_usdt_20_bytes_matches_hex_constant() {
        let bytes = tron_usdt_20_bytes();
        let hex = format!("0x{}", hex::encode(bytes));
        assert_eq!(hex, TRON_USDT_HEX);
        assert_eq!(bytes, hex_to_20(TRON_USDT_HEX).unwrap());
    }

    #[test]
    fn chain_id_and_decimals_pins() {
        assert_eq!(TRON_CHAIN_ID, 728126428);
        assert_eq!(TRON_USDT_DECIMALS, 6);
        // Ensure we did not touch EVM rails
        assert_eq!(chain::RAIL_DEFS.len(), 4);
        // Verify chain id does not collide with any EVM rail
        for def in chain::RAIL_DEFS {
            assert_ne!(
                def.chain_id, TRON_CHAIN_ID,
                "Tron chain_id must not collide with EVM rail {}",
                def.name
            );
        }
    }

    #[test]
    fn decode_21_byte_payload_has_0x41_prefix() {
        let payload = decode_tron_address(TRON_USDT_T_ADDR).unwrap();
        assert_eq!(payload[0], 0x41);
        assert_eq!(&payload[1..], &tron_usdt_20_bytes());
    }
}
