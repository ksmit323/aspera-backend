// Constants for the payment flow (Base USDC). Declared in M1 per plan; first used in verifier / orders (M4+).
// Silence dead_code for this milestone — these are the contract for later modules.
#![allow(dead_code)]

pub const USDC_BASE: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
pub const CHAIN_ID: u64 = 8453;
pub const TRANSFER_TOPIC: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";
pub const MIN_CONFIRMATIONS: u64 = 2;
