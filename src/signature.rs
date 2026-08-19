//! EIP-191 `personal_sign` and TIP-191 V2 Tron recovery using the `k256` crate.
//!
//! EVM front-run protection (M5) uses EIP-191 over "aspera order {uuid}".
//! Tron orders use TIP-191 V2 (TronLink `signMessageV2`) over the same
//! UTF-8 order message: `keccak256("\x19TRON Signed Message:\n" || len || message)`.
//! The two recover paths are intentionally separate (KTD4) — the Tron path
//! returns a Base58Check `T…` product address, never an `0x` hex.

#![allow(dead_code)]

use alloy_primitives::{keccak256, Address};
use anyhow::{bail, Result};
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

/// Recover the Tron `T…` signer from a TIP-191 V2 `signMessageV2` signature.
///
/// Hash is `keccak256( utf8("\x19TRON Signed Message:\n") || utf8(decimal_len) || message_bytes )`
/// over the UTF-8 `aspera order {id}` message (KTD4). The 65-byte `r||s||v` signature
/// uses the same `v` convention as EIP-191 (0/1 or 27/28). The recovered secp256k1
/// public key's last-20 keccak bytes are encoded as Base58Check `T…` (version `0x41`).
/// EIP-191 signatures and deprecated V1 (`\n32`) must not recover to the same `T…`.
pub fn recover_tron_signer(message: &str, signature_hex: &str) -> Result<String> {
    // TIP-191 V2 hash: keccak256("\x19TRON Signed Message:\n{len}{message}")
    let prefix = format!("\x19TRON Signed Message:\n{}", message.len());
    let mut tron_signed_message = prefix.into_bytes();
    tron_signed_message.extend_from_slice(message.as_bytes());
    let digest = keccak256(&tron_signed_message);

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

    let pubkey_point = verifying_key.to_encoded_point(false);
    let pubkey_bytes = pubkey_point.as_bytes();

    if pubkey_bytes.len() != 65 || pubkey_bytes[0] != 0x04 {
        bail!("recovered pubkey is not uncompressed 65-byte format");
    }

    let pubkey_hash = keccak256(&pubkey_bytes[1..]);
    let address_bytes: [u8; 20] = pubkey_hash[12..32]
        .try_into()
        .expect("slice is exactly 20 bytes");

    // Encode as Tron Base58Check `T…` (KTD3). Never lowercase.
    Ok(crate::tron::tron_bytes_to_address(&address_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Known-good vector generated with:
    //   cast wallet sign --private-key 0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80 "aspera order test"
    // Recovers to Anvil's default account 0xf39Fd6e51aad88F6F4ce6aB8827279cfFFb92266
    const KNOWN_MESSAGE: &str = "aspera order test";
    const KNOWN_SIGNATURE: &str = "0x3287492fa2d5bef793c0a071991d718bf4e05df7bfdb5d55549ab9bd5be246b14d4971a73112056b131f4d2b0de87ddc5eda9729e44c93eb8680a0ce0ba9e0cb1b";
    const KNOWN_SIGNER: &str = "0xf39Fd6e51aad88F6F4ce6aB8827279cfFFb92266";

    // Tron V2 vector for the same key: `TRON Signed Message` over "aspera order test"
    // Private key ac0974..., digest 0x42dc0e56..., sig 0xe9e452..., tron TYBNg...
    const TRON_KNOWN_MESSAGE: &str = "aspera order test";
    const TRON_KNOWN_SIGNATURE: &str =
        "0xe9e452c6005f9b6e5f6a119cd8b47868299800118b50c6b0383051bcd6121e0a06348265c95d6d7e4ef2c125c6ec104f0f0a27c0e0a41eaecfe648456780bd9f1b";
    const TRON_KNOWN_SIGNER: &str = "TYBNgWfhGuNzdLtjKtxXTfskAhTbMcqbaG";

    // Second Tron vector over a uuid order message (covers uuid path, R6 submit arm)
    // Message "aspera order 550e8400-e29b-41d4-a716-446655440000" with same key
    const TRON_UUID_MESSAGE: &str = "aspera order 550e8400-e29b-41d4-a716-446655440000";
    const TRON_UUID_SIGNATURE: &str =
        "0xe16ae5bb7326bfb32c8727b41a7053fb074e658be7b412aa05a29a58cdad346571f9519d6f7c407f4101c80e2c23ea2103fcedb6ede1c11a7feed821de98a5aa1b";
    const TRON_UUID_SIGNER: &str = "TYBNgWfhGuNzdLtjKtxXTfskAhTbMcqbaG";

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

    // -- Tron TIP-191 V2 tests (U2) --

    #[test]
    fn tron_recover_known_good_v2() {
        let addr = recover_tron_signer(TRON_KNOWN_MESSAGE, TRON_KNOWN_SIGNATURE)
            .expect("tron known good must recover");
        assert_eq!(
            addr, TRON_KNOWN_SIGNER,
            "tron V2 recovery must match expected T address"
        );
    }

    #[test]
    fn tron_recover_uuid_known_good() {
        let addr = recover_tron_signer(TRON_UUID_MESSAGE, TRON_UUID_SIGNATURE)
            .expect("tron uuid vector must recover");
        assert_eq!(addr, TRON_UUID_SIGNER);
        // also verify without 0x prefix still works (hex tolerance)
        let without_prefix = TRON_UUID_SIGNATURE
            .trim_start_matches("0x")
            .trim_start_matches("0X");
        let addr2 = recover_tron_signer(TRON_UUID_MESSAGE, without_prefix)
            .expect("without 0x must also recover");
        assert_eq!(addr2, TRON_UUID_SIGNER);
        // v normalization: 27 -> 0 should also be accepted if we rewrite v to 0/1
        let mut bytes = hex::decode(TRON_UUID_SIGNATURE.trim_start_matches("0x")).unwrap();
        assert_eq!(bytes[64], 27);
        bytes[64] = 0;
        let sig_0 = format!("0x{}", hex::encode(bytes));
        let addr3 =
            recover_tron_signer(TRON_UUID_MESSAGE, &sig_0).expect("v 0 must be accepted as 27");
        assert_eq!(addr3, TRON_UUID_SIGNER);
    }

    #[test]
    fn tron_eip191_signature_does_not_recover_same_t_address() {
        // Same message but EIP-191 signature must NOT recover the Tron signer.
        let recovered = recover_tron_signer(TRON_KNOWN_MESSAGE, KNOWN_SIGNATURE)
            .expect("recovery with wrong prefix still returns some address");
        assert_ne!(
            recovered, TRON_KNOWN_SIGNER,
            "EIP-191 sig recovered via Tron path must not equal the Tron signer"
        );
        // And vice versa: Tron sig via EIP path must not equal EVM signer
        let evm_recovered = recover_signer(TRON_KNOWN_MESSAGE, TRON_KNOWN_SIGNATURE)
            .expect("tron sig via EIP path still recovers something");
        let expected_evm: Address = KNOWN_SIGNER.parse().unwrap();
        assert_ne!(
            evm_recovered, expected_evm,
            "Tron V2 sig via EIP-191 must not recover the EVM signer"
        );
    }

    #[test]
    fn tron_v1_prefix_does_not_recover_v2_address() {
        // Deprecated V1 uses "\x19TRON Signed Message:\n32" + message (fixed 32, not len)
        // Generate its signature and ensure V2 recovery does not match.
        // V1 sig for "aspera order test" with same key: 0x78e38a83...
        const V1_SIG: &str =
            "0x78e38a83a44f60b078a1ec4ed910511c42cc86a4a7ef2bf4c4c0ee157ff2ac887bbc77239c9728c777263ba47da04f4466029df0cce6b25267a463a7c1b62a291b";
        let recovered = recover_tron_signer(TRON_KNOWN_MESSAGE, V1_SIG)
            .expect("V1 sig via V2 recover still returns address");
        assert_ne!(
            recovered, TRON_KNOWN_SIGNER,
            "V1 prefix sig must not recover the V2 signer"
        );
    }

    #[test]
    fn tron_truncated_signature_fails() {
        let result = recover_tron_signer(TRON_KNOWN_MESSAGE, "0x1234");
        assert!(result.is_err(), "truncated tron sig must error");
        let mut too_short = TRON_KNOWN_SIGNATURE.to_string();
        // drop last byte (2 hex chars) -> 64 bytes instead of 65
        too_short.truncate(too_short.len() - 2);
        let result = recover_tron_signer(TRON_KNOWN_MESSAGE, &too_short);
        assert!(result.is_err(), "64-byte sig must error");
        // wrong length: plus one byte
        let too_long = format!("{}00", TRON_KNOWN_SIGNATURE);
        let result = recover_tron_signer(TRON_KNOWN_MESSAGE, &too_long);
        assert!(result.is_err(), "66-byte sig must error");
    }

    #[test]
    fn tron_invalid_v_fails() {
        let mut bytes = hex::decode(TRON_KNOWN_SIGNATURE.trim_start_matches("0x")).unwrap();
        bytes[64] = 0x02; // invalid recovery id
        let bad = format!("0x{}", hex::encode(&bytes));
        let result = recover_tron_signer(TRON_KNOWN_MESSAGE, &bad);
        assert!(result.is_err(), "invalid v 0x02 must error");
        bytes[64] = 0xff;
        let bad2 = format!("0x{}", hex::encode(&bytes));
        assert!(recover_tron_signer(TRON_KNOWN_MESSAGE, &bad2).is_err());
    }

    #[test]
    fn evm_recover_still_passes_after_tron_addition() {
        // Ensure EVM path unchanged by the Tron addition (regression guard)
        let addr = recover_signer(KNOWN_MESSAGE, KNOWN_SIGNATURE).unwrap();
        let expected: Address = KNOWN_SIGNER.parse().unwrap();
        assert_eq!(addr, expected);
    }
}
