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

/// Configuration loaded from environment at startup.
#[derive(Clone)]
pub struct Config {
    pub database_url: String,
    pub port: u16,
    pub recipient: String,
    pub recipient_address: Address,
    /// Enabled rails keyed by chain_id (must include Base when multi-rail is on).
    pub rails: HashMap<u64, Rail>,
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

fn resolve_usdc(def: &RailDef) -> Option<String> {
    if let Some(key) = def.usdc_env {
        if let Some(u) = env_nonempty(key) {
            return Some(u.to_lowercase());
        }
    }
    if def.usdc.is_empty() {
        None
    } else {
        Some(def.usdc.to_lowercase())
    }
}

fn resolve_usdt(def: &RailDef) -> Option<String> {
    if let Some(key) = def.usdt_env {
        if let Some(u) = env_nonempty(key) {
            return Some(u.to_lowercase());
        }
    }
    if def.usdt.is_empty() {
        None
    } else {
        Some(def.usdt.to_lowercase())
    }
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
