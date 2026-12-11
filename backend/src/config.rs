use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use rand::RngCore;

use crate::types::{NodeConnectionConfig, NodeMode, ScrupleNetwork};

#[derive(Clone)]
pub struct AppConfig {
    pub bind_addr: SocketAddr,
    pub public_url: String,
    pub data_dir: PathBuf,
    pub database_url: String,
    pub static_dir: PathBuf,
    pub master_key: [u8; 32],
    pub secure_cookies: bool,
    pub allow_local_webhooks: bool,
    pub allow_local_mints: bool,
    pub default_node: NodeConnectionConfig,
    pub default_mint_urls: Vec<String>,
    pub poll_interval_ms: u64,
    pub webhook_poll_interval_ms: u64,
}

impl fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppConfig")
            .field("bind_addr", &self.bind_addr)
            .field("public_url", &self.public_url)
            .field("data_dir", &self.data_dir)
            .field("database_url", &self.database_url)
            .field("static_dir", &self.static_dir)
            .field("master_key", &"[REDACTED]")
            .field("secure_cookies", &self.secure_cookies)
            .field("allow_local_webhooks", &self.allow_local_webhooks)
            .field("allow_local_mints", &self.allow_local_mints)
            .field("default_node", &self.default_node)
            .field("default_mint_urls", &self.default_mint_urls)
            .field("poll_interval_ms", &self.poll_interval_ms)
            .field("webhook_poll_interval_ms", &self.webhook_poll_interval_ms)
            .finish()
    }
}

impl AppConfig {
    pub fn from_env() -> Result<Self> {
        let _ = dotenvy::dotenv();

        let bind_addr: SocketAddr = std::env::var("SCRUPLEPAY_BIND_ADDR")
            .unwrap_or_else(|_| "0.0.0.0:8080".to_string())
            .parse()
            .context("invalid SCRUPLEPAY_BIND_ADDR")?;

        let public_url = std::env::var("SCRUPLEPAY_PUBLIC_URL")
            .unwrap_or_else(|_| format!("http://localhost:{}", bind_addr.port()))
            .trim_end_matches('/')
            .to_string();

        let data_dir = PathBuf::from(
            std::env::var("SCRUPLEPAY_DATA_DIR").unwrap_or_else(|_| "./data".to_string()),
        );
        fs::create_dir_all(&data_dir)
            .with_context(|| format!("failed to create data dir {}", data_dir.display()))?;

        let database_url = std::env::var("SCRUPLEPAY_DATABASE_URL").unwrap_or_else(|_| {
            format!(
                "sqlite://{}?mode=rwc",
                data_dir.join("scruplepay.db").display()
            )
        });

        let static_dir = PathBuf::from(
            std::env::var("SCRUPLEPAY_STATIC_DIR")
                .unwrap_or_else(|_| "./frontend/dist".to_string()),
        );

        let master_key = load_or_init_master_key(&data_dir)?;

        let secure_cookies = match std::env::var("SCRUPLEPAY_SECURE_COOKIES") {
            Ok(v) => matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
            Err(_) => public_url.starts_with("https://"),
        };

        let allow_local_webhooks = std::env::var("SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS")
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);

        let node_mode = match std::env::var("SCRUPLE_NODE_MODE")
            .unwrap_or_else(|_| "embedded".to_string())
            .to_ascii_lowercase()
            .as_str()
        {
            "external" => NodeMode::External,
            _ => NodeMode::Embedded,
        };

        let network = std::env::var("SCRUPLE_NETWORK")
            .unwrap_or_else(|_| "mainnet".to_string())
            .parse::<ScrupleNetwork>()
            .unwrap_or(ScrupleNetwork::Mainnet);

        let allow_local_mints = parse_allow_local_mints(
            std::env::var("SCRUPLE_MINT_ALLOW_LOCAL").ok().as_deref(),
            network,
        );

        let rpc_url = std::env::var("SCRUPLE_RPC_URL").unwrap_or_else(|_| {
            let port = network.default_rpc_port();
            format!("http://127.0.0.1:{port}")
        });

        let cookie_path = std::env::var("SCRUPLE_RPC_COOKIE_PATH")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);

        let rpc_token = std::env::var("SCRUPLE_RPC_TOKEN")
            .ok()
            .filter(|s| !s.trim().is_empty());

        let default_mint_urls = parse_mint_urls_env();

        let poll_interval_ms = std::env::var("SCRUPLEPAY_POLL_INTERVAL_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3_000);

        let webhook_poll_interval_ms = std::env::var("SCRUPLEPAY_WEBHOOK_POLL_INTERVAL_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(2_000);

        Ok(Self {
            bind_addr,
            public_url,
            data_dir,
            database_url,
            static_dir,
            master_key,
            secure_cookies,
            allow_local_webhooks,
            allow_local_mints,
            default_node: NodeConnectionConfig {
                mode: node_mode,
                rpc_url,
                cookie_path,
                rpc_token,
                network,
            },
            default_mint_urls,
            poll_interval_ms,
            webhook_poll_interval_ms,
        })
    }

    pub fn default_mint_url(&self) -> Option<String> {
        if self.default_mint_urls.is_empty() {
            None
        } else {
            Some(self.default_mint_urls.join("\n"))
        }
    }
}

fn parse_allow_local_mints(raw: Option<&str>, network: ScrupleNetwork) -> bool {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(v) => matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"),
        None => network == ScrupleNetwork::Devnet,
    }
}

fn parse_mint_urls_env() -> Vec<String> {
    let mut urls = Vec::new();
    for var in ["SCRUPLE_MINT_URLS", "SCRUPLE_MINT_URL"] {
        if let Ok(raw) = std::env::var(var) {
            for part in raw.split(',') {
                let trimmed = part.trim().trim_end_matches('/');
                if !trimmed.is_empty() && !urls.iter().any(|u| u == trimmed) {
                    urls.push(trimmed.to_string());
                }
            }
        }
    }
    urls
}

fn load_or_init_master_key(data_dir: &Path) -> Result<[u8; 32]> {
    if let Ok(hex_key) = std::env::var("SCRUPLEPAY_MASTER_KEY") {
        let trimmed = hex_key.trim();
        if !trimmed.is_empty() {
            return parse_master_key_hex(trimmed)
                .context("SCRUPLEPAY_MASTER_KEY must be exactly 64 hex characters (32 bytes)");
        }
    }

    let key_path = data_dir.join(".master_key");
    if key_path.exists() {
        let contents = fs::read_to_string(&key_path)
            .with_context(|| format!("failed to read {}", key_path.display()))?;
        return parse_master_key_hex(contents.trim())
            .with_context(|| format!("invalid master key in {}", key_path.display()));
    }

    // Generate cryptographically secure 32-byte key on first boot with mode 0600
    let mut key = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut key);
    let hex_key = hex::encode(key);

    let tmp_path = data_dir.join(format!(".master_key.tmp.{}", uuid::Uuid::new_v4()));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&tmp_path)
        .with_context(|| format!("failed to create temp key file {}", tmp_path.display()))?;
    file.write_all(hex_key.as_bytes())?;
    file.sync_all()?;
    drop(file);

    fs::rename(&tmp_path, &key_path)
        .with_context(|| format!("failed to persist master key to {}", key_path.display()))?;

    Ok(key)
}

fn parse_master_key_hex(s: &str) -> Result<[u8; 32]> {
    let bytes = hex::decode(s).context("invalid hex")?;
    if bytes.len() != 32 {
        bail!("expected 32 bytes, got {}", bytes.len());
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    Ok(arr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_master_key_and_rpc_token() {
        let cfg = AppConfig {
            bind_addr: "127.0.0.1:8080".parse().unwrap(),
            public_url: "http://localhost:8080".to_string(),
            data_dir: PathBuf::from("/tmp/data"),
            database_url: "sqlite::memory:".to_string(),
            static_dir: PathBuf::from("./frontend/dist"),
            master_key: [0xAB; 32],
            secure_cookies: false,
            allow_local_webhooks: false,
            allow_local_mints: false,
            default_node: NodeConnectionConfig {
                mode: NodeMode::External,
                rpc_url: "http://127.0.0.1:18332".to_string(),
                cookie_path: None,
                rpc_token: Some("super-secret-rpc-cookie-token".to_string()),
                network: ScrupleNetwork::Devnet,
            },
            default_mint_urls: Vec::new(),
            poll_interval_ms: 3000,
            webhook_poll_interval_ms: 2000,
        };
        let rendered = format!("{cfg:?}");
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains("super-secret-rpc-cookie-token"));
        assert!(!rendered.contains("171, 171, 171"));
    }

    #[test]
    fn allow_local_mints_treats_empty_as_unset_and_defaults_by_network() {
        assert!(parse_allow_local_mints(None, ScrupleNetwork::Devnet));
        assert!(parse_allow_local_mints(Some(""), ScrupleNetwork::Devnet));
        assert!(parse_allow_local_mints(Some("   "), ScrupleNetwork::Devnet));
        assert!(!parse_allow_local_mints(
            Some("false"),
            ScrupleNetwork::Devnet
        ));
        assert!(!parse_allow_local_mints(None, ScrupleNetwork::Testnet));
        assert!(!parse_allow_local_mints(Some(""), ScrupleNetwork::Testnet));
        assert!(parse_allow_local_mints(
            Some("true"),
            ScrupleNetwork::Testnet
        ));
        assert!(!parse_allow_local_mints(None, ScrupleNetwork::Mainnet));
        assert!(!parse_allow_local_mints(
            Some("  "),
            ScrupleNetwork::Mainnet
        ));
        assert!(parse_allow_local_mints(Some("1"), ScrupleNetwork::Mainnet));
    }
}
