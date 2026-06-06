//! EIP-191 `personal_sign` recovery using the `k256` crate.
//!
//! This is the front-run protection for submit-tx (M5).
//! A buyer must prove they control the `wallet_address` they gave when creating
//! the order by signing the exact message "aspera.dev order {uuid}".
//!
//! The implementation is intentionally pure (no side effects, easy to unit test).
//! It is currently only called from `orders::submit_tx` and `get_order` (poll path).

#![allow(dead_code)]

use alloy_primitives::{keccak256, Address};
use anyhow::{bail, Result};
use hex;
use k256::ecdsa::{RecoveryId, Signature, VerifyingKey};

/// Recover the signer address from an EIP-191 personal_sign signature over `message`.
///
/// The signature must be a 65-byte hex string (with or without 0x prefix) encoding r || s || v.
pub fn recover_signer(message: &str, signature_hex: &str) -> Result<Address> {
    // Construct the EIP-191 prefixed message exactly as wallets do for personal_sign.
    let prefix = format!("\x19Ethereum Signed Message:\n{}", message.len());
    let mut eth_signed_message = prefix.into_bytes();
    eth_signed_message.extend_from_slice(message.as_bytes());

    let digest = keccak256(&eth_signed_message);

    // Decode hex signature, tolerate optional 0x/0X prefix.
    let sig_bytes: Vec<u8> = if let Some(stripped) = signature_hex
        .strip_prefix("0x")
        .or_else(|| signature_hex.strip_prefix("0X"))
    {
        hex::decode(stripped)?
    } else {
        hex::decode(signature_hex)?
    };

    if sig_bytes.len() != 65 {
        bail!(
            "signature must be exactly 65 bytes, got {}",
            sig_bytes.len()
        );
    }

    let r = &sig_bytes[0..32];
    let s = &sig_bytes[32..64];
    let v = sig_bytes[64];

    // Normalize v (recovery id). Wallets may emit 0/1 or 27/28.
    let recovery_id = match v {
        0 | 1 => RecoveryId::from_byte(v).expect("valid recovery id byte"),
        27 => RecoveryId::from_byte(0).expect("valid recovery id byte"),
        28 => RecoveryId::from_byte(1).expect("valid recovery id byte"),
        _ => bail!("invalid recovery id (v): {}", v),
    };

    let mut raw_sig = [0u8; 64];
    raw_sig[..32].copy_from_slice(r);
    raw_sig[32..].copy_from_slice(s);

    let signature = Signature::from_bytes((&raw_sig).into())
        .map_err(|e| anyhow::anyhow!("invalid signature bytes: {}", e))?;

    let verifying_key =
        VerifyingKey::recover_from_prehash(digest.as_slice(), &signature, recovery_id)
            .map_err(|e| anyhow::anyhow!("public key recovery failed: {}", e))?;

    // Uncompressed pubkey is 0x04 || 32-byte-x || 32-byte-y (65 bytes total).
    let pubkey_point = verifying_key.to_encoded_point(false);
    let pubkey_bytes = pubkey_point.as_bytes();

    if pubkey_bytes.len() != 65 || pubkey_bytes[0] != 0x04 {
        bail!("recovered pubkey is not uncompressed 65-byte format");
    }

    // Address is keccak256(pubkey[1..])[12..32] (last 20 bytes).
    let pubkey_hash = keccak256(&pubkey_bytes[1..]);
    let address_bytes: [u8; 20] = pubkey_hash[12..32]
        .try_into()
        .expect("slice is exactly 20 bytes");

    Ok(Address::from(address_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Known-good vector generated with:
    //   cast wallet sign --private-key 0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80 "aspera.dev order test"
    // Recovers to Anvil's default account 0xf39Fd6e51aad88F6F4ce6aB8827279cfFFb92266
    const KNOWN_MESSAGE: &str = "aspera.dev order test";
    const KNOWN_SIGNATURE: &str = "0x53c251f5d28ca15101718ae72bb142bfce9d01fad76654d202e3dedca6fba4fa1b5e3041d60b2b0fd0d5a1b539438a94d22700ed498979a5a98e5a7dee03855d1b";
    const KNOWN_SIGNER: &str = "0xf39Fd6e51aad88F6F4ce6aB8827279cfFFb92266";

    #[test]
    fn test_recover_known_good() {
        let addr = recover_signer(KNOWN_MESSAGE, KNOWN_SIGNATURE).expect("known good must recover");
        let expected: Address = KNOWN_SIGNER.parse().expect("valid address literal");
        assert_eq!(
            addr, expected,
            "recovered address must match the signing key's address"
        );
    }

    #[test]
    fn test_malformed_signature_wrong_length() {
        let result = recover_signer("hello", "0x1234"); // way too short
        assert!(result.is_err(), "short signature must error");

        let too_long = format!("{}00", KNOWN_SIGNATURE);
        let result = recover_signer(KNOWN_MESSAGE, &too_long);
        assert!(result.is_err(), "wrong-length signature must error");
    }

    #[test]
    fn test_wrong_message_recovers_but_does_not_match_signer() {
        // Using the signature produced for KNOWN_MESSAGE but with a different message
        // must still "recover" something (valid sig format), but it will be a different address.
        let wrong_addr = recover_signer("this is the wrong message", KNOWN_SIGNATURE)
            .expect("malformed input not, recovery may succeed to garbage address");
        let expected: Address = KNOWN_SIGNER.parse().unwrap();

        assert_ne!(
            wrong_addr, expected,
            "signature for a different message must not recover the original signer"
        );
    }
}
