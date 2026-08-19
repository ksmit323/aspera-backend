//! Application configuration loaded from the environment.

use std::collections::HashMap;
use std::env;
use std::path::PathBuf;
use std::time::Duration;

use alloy_primitives::Address;
use reqwest::Client;
use tracing::{info, warn};

use crate::chain::{self, AcceptedToken, Rail, RailDef, RAIL_DEFS};
use crate::orders;
use crate::tron::{TronRail, TRON_CHAIN_ID, TRON_USDT_DECIMALS, TRON_USDT_T_ADDR};

/// Configuration loaded from environment at startup.
#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub port: u16,
    pub recipient: String,
    pub recipient_address: Address,
    /// Enabled rails keyed by chain_id (must include Base when multi-rail is on).
    pub rails: HashMap<u64, Rail>,
    /// Optional Tron rail — separate slot, not inserted into `rails` (KTD1, KTD5).
    pub tron_rail: Option<TronRail>,
    pub http_client: Client,
    /// Linux product archive (AppImage + deb tarball). From BINARY_PATH_LINUX or BINARY_PATH.
    pub binary_path_linux: PathBuf,
    /// Windows NSIS installer. From BINARY_PATH_WINDOWS (optional until configured).
    pub binary_path_windows: Option<PathBuf>,
    pub allowed_origins: Vec<String>,
}

impl Config {
    pub fn from_env() -> Self {
        let port = env::var("PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(3001);
        let database_url =
            env::var("DATABASE_URL").unwrap_or_else(|_| String::from("sqlite:./aspera.db"));
        let recipient = match env::var("RECIPIENT_WALLET") {
            Ok(w) if orders::validate_wallet_address(&w) => w.to_lowercase(),
            _ => {
                eprintln!("RECIPIENT_WALLET env var is required and must be a valid 0x-prefixed 40-hex address");
                std::process::exit(1);
            }
        };
        let recipient_address: Address = recipient
            .parse()
            .expect("RECIPIENT_WALLET was validated as a well-formed address at startup");

        let rails = load_rails();
        if rails.is_empty() {
            eprintln!(
                "No payment rails configured. Set RPC_URL (Base) or RPC_URL_BASE, and optionally RPC_URL_ETHEREUM / RPC_URL_ARBITRUM / RPC_URL_BNB (+ USDC_BNB for BNB)."
            );
            std::process::exit(1);
        }
        if !rails.contains_key(&chain::CHAIN_ID) {
            eprintln!("Base rail (chain 8453) is required. Set RPC_URL or RPC_URL_BASE.");
            std::process::exit(1);
        }

        for r in rails.values() {
            let tokens_str = r
                .tokens
                .iter()
                .map(|t| format!("{}:{}:{}d", t.symbol, t.contract, t.decimals))
                .collect::<Vec<_>>()
                .join(", ");
            info!(
                "payment rail enabled chain_id={} name={} usdc={} decimals={} min_conf={} tokens=[{}]",
                r.chain_id, r.name, r.usdc, r.decimals, r.min_confirmations, tokens_str
            );
        }

        // Tron slot — optional, independent of EVM rails (KTD1, KTD5).
        // Fail-fast on invalid recipient/usdt when RPC is configured.
        let tron_rail = match try_load_tron_rail() {
            Ok(slot) => slot,
            Err(msg) => {
                eprintln!("{}", msg);
                std::process::exit(1);
            }
        };
        if let Some(tron) = &tron_rail {
            let tokens_str = tron
                .tokens
                .iter()
                .map(|t| format!("{}:{}:{}d", t.symbol, t.contract, t.decimals))
                .collect::<Vec<_>>()
                .join(", ");
            info!(
                "payment rail enabled chain_id={} name={} recipient={} tokens=[{}] rpc={} tron_pro_api_key={}",
                tron.chain_id,
                tron.name,
                tron.recipient,
                tokens_str,
                tron.rpc_url,
                if tron.tron_pro_api_key.is_some() { "set" } else { "unset" }
            );
        }

        let http_client = Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .expect("failed to build reqwest client");

        // Linux product: BINARY_PATH_LINUX preferred; BINARY_PATH kept for prod compat.
        let binary_path_linux: PathBuf = env_nonempty("BINARY_PATH_LINUX")
            .or_else(|| env_nonempty("BINARY_PATH"))
            .unwrap_or_else(|| {
                warn!(
                    "BINARY_PATH_LINUX / BINARY_PATH not set; linux download will fail until configured"
                );
                "./aspera-product-linux.tar.gz".to_string()
            })
            .into();
        if !binary_path_linux.exists() {
            warn!(
                "Linux product file does not exist at startup: {}",
                binary_path_linux.display()
            );
        }

        let binary_path_windows: Option<PathBuf> = env_nonempty("BINARY_PATH_WINDOWS").map(|p| {
            let path = PathBuf::from(p);
            if !path.exists() {
                warn!(
                    "BINARY_PATH_WINDOWS file does not exist at startup: {}",
                    path.display()
                );
            }
            path
        });
        if binary_path_windows.is_none() {
            warn!("BINARY_PATH_WINDOWS not set; platform=windows downloads will return 503");
        }

        let mut allowed_origins: Vec<String> = Vec::new();
        if let Some(v) = env_nonempty("ALLOWED_ORIGIN_PROD") {
            allowed_origins.push(v);
        } else {
            warn!("ALLOWED_ORIGIN_PROD not set; production CORS requests will be rejected");
        }
        if let Some(v) = env_nonempty("ALLOWED_ORIGIN_DEV") {
            allowed_origins.push(v);
        } else {
            warn!("ALLOWED_ORIGIN_DEV not set; localhost dev CORS requests will be rejected");
        }
        if allowed_origins.is_empty() {
            eprintln!("No CORS origins configured (set ALLOWED_ORIGIN_PROD and/or ALLOWED_ORIGIN_DEV); exiting");
            std::process::exit(1);
        }

        Self {
            database_url,
            port,
            recipient,
            recipient_address,
            rails,
            tron_rail,
            http_client,
            binary_path_linux,
            binary_path_windows,
            allowed_origins,
        }
    }
}

fn env_nonempty(key: &str) -> Option<String> {
    env::var(key).ok().and_then(|v| {
        let t = v.trim().to_string();
        if t.is_empty() {
            None
        } else {
            Some(t)
        }
    })
}

fn resolve_rpc(def: &RailDef) -> Option<String> {
    if let Some(u) = env_nonempty(def.rpc_env) {
        return Some(u);
    }
    // Legacy single-RPC env enables Base only.
    if def.chain_id == chain::CHAIN_ID {
        return env_nonempty("RPC_URL");
    }
    None
}

fn resolve_pinned_contract(env_key: Option<&'static str>, pin: &'static str) -> Option<String> {
    if let Some(key) = env_key {
        if let Some(v) = env_nonempty(key) {
            return Some(v.to_lowercase());
        }
    }
    if pin.is_empty() {
        None
    } else {
        Some(pin.to_lowercase())
    }
}

fn resolve_usdc(def: &RailDef) -> Option<String> {
    resolve_pinned_contract(def.usdc_env, def.usdc)
}

fn resolve_usdt(def: &RailDef) -> Option<String> {
    resolve_pinned_contract(def.usdt_env, def.usdt)
}

fn load_rails() -> HashMap<u64, Rail> {
    let mut map = HashMap::new();
    for def in RAIL_DEFS {
        // Optional explicit disable: ENABLE_RAIL_BASE=0 etc.
        let enable_key = format!("ENABLE_RAIL_{}", def.name.to_uppercase().replace(' ', "_"));
        if let Ok(v) = env::var(&enable_key) {
            if matches!(
                v.trim().to_lowercase().as_str(),
                "0" | "false" | "no" | "off"
            ) {
                continue;
            }
        }

        let Some(rpc_url) = resolve_rpc(def) else {
            continue;
        };
        let Some(usdc) = resolve_usdc(def) else {
            warn!(
                "rail {} (chain {}) has no USDC address; skipping",
                def.name, def.chain_id
            );
            continue;
        };
        if !orders::validate_wallet_address(&usdc) {
            eprintln!(
                "Invalid USDC address for rail {} ({}): {}",
                def.name, def.chain_id, usdc
            );
            std::process::exit(1);
        }

        // USDT: required for every enabled rail (KTD1); missing or invalid is fatal — same class as USDC.
        let Some(usdt) = resolve_usdt(def) else {
            eprintln!(
                "Missing USDT address for enabled rail {} ({}); set {} or fix pin",
                def.name,
                def.chain_id,
                def.usdt_env.unwrap_or("USDT_*")
            );
            std::process::exit(1);
        };
        if !orders::validate_wallet_address(&usdt) {
            eprintln!(
                "Invalid USDT address for rail {} ({}): {}",
                def.name, def.chain_id, usdt
            );
            std::process::exit(1);
        }

        let tokens = vec![
            AcceptedToken {
                symbol: "USDC",
                contract: usdc.clone(),
                decimals: def.decimals,
            },
            AcceptedToken {
                symbol: "USDT",
                contract: usdt.clone(),
                decimals: def.usdt_decimals,
            },
        ];

        map.insert(
            def.chain_id,
            Rail {
                chain_id: def.chain_id,
                name: def.name.to_string(),
                usdc: usdc.clone(),
                decimals: def.decimals,
                min_confirmations: def.min_confirmations,
                rpc_url,
                tokens,
            },
        );
    }
    map
}

/// Whether Tron rail is explicitly disabled via `ENABLE_RAIL_TRON=0|false|no|off` (KTD5).
fn is_tron_disabled() -> bool {
    if let Ok(v) = env::var("ENABLE_RAIL_TRON") {
        matches!(
            v.trim().to_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
    } else {
        false
    }
}

/// Try to load the optional Tron rail from environment (KTD5).
///
/// - Returns `Ok(None)` when disabled or when `RPC_URL_TRON` or `RECIPIENT_WALLET_TRON` is missing
///   (missing either omits Tron, not an error — `unsupported_chain` for 728126428).
/// - Returns `Err(msg)` when RPC is set but recipient or USDT override is an invalid `T…`
///   (fail-fast, same class as a bad EVM recipient / pin).
/// - `Ok(Some(TronRail))` when RPC + valid `T…` recipient produce an enabled slot with official USDT.
///
/// This `Result` helper exists so unit tests do not need `process::exit` (KTD5 approach step 3).
pub fn try_load_tron_rail() -> Result<Option<TronRail>, String> {
    let rpc_url = env_nonempty("RPC_URL_TRON");
    let recipient = env_nonempty("RECIPIENT_WALLET_TRON");
    let usdt_override = env_nonempty("USDT_TRON");
    let api_key = env_nonempty("TRON_PRO_API_KEY");
    let disabled = is_tron_disabled();
    try_build_tron_rail(rpc_url, recipient, usdt_override, api_key, disabled)
}

/// Pure builder for the Tron slot — testable without `process::exit` or env mutation.
///
/// Mirrors `try_load_tron_rail` but takes already-resolved `Option<String>` inputs so
/// tests can call it directly. `disabled` corresponds to `ENABLE_RAIL_TRON` disable flag.
pub(crate) fn try_build_tron_rail(
    rpc_url: Option<String>,
    recipient: Option<String>,
    usdt_override: Option<String>,
    tron_pro_api_key: Option<String>,
    disabled: bool,
) -> Result<Option<TronRail>, String> {
    if disabled {
        return Ok(None);
    }
    let Some(rpc_url) = rpc_url else {
        return Ok(None);
    };
    // Trim rpc_url already done by env_nonempty; keep verbatim
    let Some(recipient) = recipient else {
        return Ok(None);
    };
    // Validate recipient as checksum-valid T… (never lowercased — KTD3)
    let recipient_bytes = crate::tron::tron_address_to_bytes(&recipient)
        .map_err(|e| format!("Invalid RECIPIENT_WALLET_TRON '{}': {}", recipient, e))?;

    // USDT contract: override replaces only the T… contract (KTD3), decimals stay 6.
    let usdt_contract = if let Some(v) = usdt_override {
        let trimmed = v.trim().to_string();
        if trimmed.is_empty() {
            TRON_USDT_T_ADDR.to_string()
        } else {
            crate::tron::tron_address_to_bytes(&trimmed)
                .map_err(|e| format!("Invalid USDT_TRON '{}': {}", trimmed, e))?;
            trimmed
        }
    } else {
        TRON_USDT_T_ADDR.to_string()
    };
    let usdt_20 = crate::tron::tron_address_to_bytes(&usdt_contract)
        .expect("usdt_contract was validated as T… or is the pin");

    let tokens = vec![AcceptedToken {
        symbol: "USDT",
        contract: usdt_contract.clone(),
        decimals: TRON_USDT_DECIMALS,
    }];

    Ok(Some(TronRail {
        chain_id: TRON_CHAIN_ID,
        name: "Tron".to_string(),
        rpc_url,
        recipient: recipient.clone(),
        recipient_bytes,
        usdt_contract,
        usdt_20,
        decimals: TRON_USDT_DECIMALS,
        tokens,
        tron_pro_api_key,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tron_recipient() -> String {
        // Official USDT address is a valid T… sample, but use a distinct recipient
        // (also valid T…) for clarity. Use TRON_USDT_T_ADDR as known-good T…
        // and a derived address from 20 zero bytes as second sample.
        crate::tron::TRON_USDT_T_ADDR.to_string()
    }

    fn tron_other_recipient() -> String {
        // 20 bytes of 0x01.. plus valid checksum -> valid T…
        let bytes = [0x11u8; 20];
        crate::tron::tron_bytes_to_address(&bytes)
    }

    #[test]
    fn tron_disabled_flag_omits_slot_even_with_rpc() {
        let rpc = Some("https://api.trongrid.io/jsonrpc".to_string());
        let recipient = Some(tron_recipient());
        // Disabled flag true should omit
        let res = try_build_tron_rail(rpc.clone(), recipient.clone(), None, None, true).unwrap();
        assert!(
            res.is_none(),
            "ENABLE_RAIL_TRON=0 should omit Tron even when RPC set"
        );
        // Not disabled should produce slot
        let res2 = try_build_tron_rail(rpc, recipient, None, None, false).unwrap();
        assert!(
            res2.is_some(),
            "without disable flag, RPC+recipient should enable Tron"
        );
    }

    #[test]
    fn tron_happy_path_produces_enabled_slot_with_official_usdt() {
        let rpc = Some("https://api.trongrid.io/jsonrpc".to_string());
        let recipient = Some(tron_recipient());
        let slot = try_build_tron_rail(rpc.clone(), recipient.clone(), None, None, false)
            .unwrap()
            .expect("should be enabled");
        assert_eq!(slot.chain_id, TRON_CHAIN_ID);
        assert_eq!(slot.name, "Tron");
        assert_eq!(slot.rpc_url, rpc.unwrap());
        assert_eq!(slot.recipient, recipient.unwrap());
        // Official USDT pin verbatim
        assert_eq!(slot.usdt_contract, TRON_USDT_T_ADDR);
        assert_eq!(slot.decimals, TRON_USDT_DECIMALS);
        assert_eq!(slot.decimals, 6);
        assert_eq!(slot.tokens.len(), 1);
        assert_eq!(slot.tokens[0].symbol, "USDT");
        assert_eq!(slot.tokens[0].contract, TRON_USDT_T_ADDR);
        assert_eq!(slot.tokens[0].decimals, 6);
        assert_eq!(slot.tokens[0].expected_token_raw(), 50_000_000);
        // Wire forms
        assert_eq!(
            slot.recipient_bytes,
            crate::tron::tron_address_to_bytes(&slot.recipient).unwrap()
        );
        assert_eq!(
            slot.usdt_20,
            crate::tron::tron_address_to_bytes(TRON_USDT_T_ADDR).unwrap()
        );
        // No lowercasing
        assert!(slot.recipient.starts_with('T'));
        assert!(slot.usdt_contract.starts_with('T'));
    }

    #[test]
    fn tron_usdt_override_replaces_contract_only_decimals_stay_6() {
        let rpc = Some("https://api.trongrid.io/jsonrpc".to_string());
        let recipient = Some(tron_recipient());
        let override_addr = tron_other_recipient();
        let slot = try_build_tron_rail(rpc, recipient, Some(override_addr.clone()), None, false)
            .unwrap()
            .expect("override should enable");
        assert_eq!(slot.usdt_contract, override_addr);
        assert_eq!(slot.decimals, 6);
        assert_eq!(slot.tokens[0].contract, override_addr);
        assert_eq!(slot.tokens[0].decimals, 6);
        // Lowercasing override must be rejected (checksum)
        let lower = override_addr.to_ascii_lowercase();
        let res = try_build_tron_rail(
            Some("https://api.trongrid.io/jsonrpc".to_string()),
            Some(tron_recipient()),
            Some(lower),
            None,
            false,
        );
        assert!(res.is_err(), "lowercased USDT_TRON must be rejected");
    }

    #[test]
    fn tron_invalid_recipient_is_error_when_rpc_set() {
        let rpc = Some("https://api.trongrid.io/jsonrpc".to_string());
        // Invalid Tron recipient (bad checksum or 0x hex)
        let bad = Some("0xa614f803b6fd780986a42c78ec9c7f77e6ded13c".to_string());
        let res = try_build_tron_rail(rpc.clone(), bad, None, None, false);
        assert!(
            res.is_err(),
            "invalid Tron recipient with RPC should be Err (fail-fast)"
        );
        // Also truncated
        let bad2 = Some("TR7NHqjeKQxGTCi8q8ZY4pL8otSzgjLj6tXXX".to_string());
        let res2 = try_build_tron_rail(rpc, bad2, None, None, false);
        assert!(res2.is_err());
    }

    #[test]
    fn tron_invalid_usdt_override_is_error() {
        let rpc = Some("https://api.trongrid.io/jsonrpc".to_string());
        let recipient = Some(tron_recipient());
        let bad_usdt = Some("0xdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_string());
        let res = try_build_tron_rail(rpc, recipient, bad_usdt, None, false);
        assert!(res.is_err(), "invalid USDT_TRON should be Err");
    }

    #[test]
    fn tron_no_rpc_omits_slot_not_error() {
        let res = try_build_tron_rail(None, Some(tron_recipient()), None, None, false).unwrap();
        assert!(res.is_none(), "no RPC should omit Tron, not error");
        // No recipient also omits (missing either omits — KTD5)
        let res2 = try_build_tron_rail(
            Some("https://api.trongrid.io/jsonrpc".to_string()),
            None,
            None,
            None,
            false,
        )
        .unwrap();
        assert!(res2.is_none(), "RPC without recipient should omit Tron");
        // Both missing
        let res3 = try_build_tron_rail(None, None, None, None, false).unwrap();
        assert!(res3.is_none());
    }

    #[test]
    fn tron_pro_api_key_stored_when_set() {
        let rpc = Some("https://api.trongrid.io/jsonrpc".to_string());
        let recipient = Some(tron_recipient());
        let key = Some("my-tron-api-key".to_string());
        let slot = try_build_tron_rail(rpc, recipient, None, key.clone(), false)
            .unwrap()
            .expect("should be enabled");
        assert_eq!(slot.tron_pro_api_key, key);
        let slot2 = try_build_tron_rail(
            Some("https://api.trongrid.io/jsonrpc".to_string()),
            Some(tron_recipient()),
            None,
            None,
            false,
        )
        .unwrap()
        .expect("should be enabled");
        assert!(slot2.tron_pro_api_key.is_none());
    }

    #[test]
    fn tron_recipient_not_lowercased_and_bytes_match() {
        let rpc = Some("https://api.trongrid.io/jsonrpc".to_string());
        let recipient = tron_other_recipient(); // already valid T…
        let slot = try_build_tron_rail(rpc, Some(recipient.clone()), None, None, false)
            .unwrap()
            .unwrap();
        assert_eq!(
            slot.recipient, recipient,
            "recipient must stay verbatim, not lowercased"
        );
        // Ensure bytes round-trip
        assert_eq!(
            slot.recipient,
            crate::tron::tron_bytes_to_address(&slot.recipient_bytes)
        );
    }
}
