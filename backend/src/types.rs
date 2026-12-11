use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// 1 XSL = 100,000,000 grains (8 decimal places).
pub const GRAINS_PER_XSL: u64 = 100_000_000;

/// Scruple mempool/wallet dust floor: 5,000 grains (0.00005 XSL).
pub const DUST_FLOOR_GRAINS: u64 = 5_000;

/// Minimum ecash invoice amount in grains (`> swap_fee_grains` default of 1 grain).
pub const MIN_ECASH_AMOUNT_GRAINS: u64 = 2;

/// Default merchant per-mint soft balance cap: 10,000 XSL (`1_000_000_000_000` grains).
pub const DEFAULT_MERCHANT_SOFT_CAP_GRAINS: u64 = 1_000_000_000_000;

/// Minimum transaction relay fee rate in grains per serialized byte.
pub const MIN_RELAY_FEE_PER_BYTE: u64 = 1;

/// SQIsign Round-3 Level 1 public key size in bytes.
pub const SQISIGN_PK_LEN: usize = 83;

/// SQIsign Round-3 Level 1 compressed signature size in bytes.
pub const SQISIGN_SIG_LEN: usize = 176;

/// Maximum serialized Scruple transaction size in bytes (100 KB).
pub const MAX_TX_SIZE_BYTES: usize = 100_000;

/// Maximum inputs/outputs per Scruple transaction.
pub const MAX_TX_IO: usize = 1_024;

/// Supported Scruple address version 1: SQIsign Round-3 Level 1 single-sig.
pub const ADDR_VERSION_V1: u8 = 1;

/// Supported Scruple address version 2: Native M-of-N SQIsign multisig.
pub const ADDR_VERSION_V2: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScrupleNetwork {
    Mainnet,
    Testnet,
    Devnet,
}

impl ScrupleNetwork {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mainnet => "mainnet",
            Self::Testnet => "testnet",
            Self::Devnet => "devnet",
        }
    }

    pub fn hrp(self) -> &'static str {
        match self {
            Self::Mainnet => "xsl",
            Self::Testnet => "txsl",
            Self::Devnet => "dxsl",
        }
    }

    pub fn default_rpc_port(self) -> u16 {
        match self {
            Self::Mainnet => 18332,
            Self::Testnet => 28332,
            Self::Devnet => 18332,
        }
    }

    pub fn default_p2p_port(self) -> u16 {
        match self {
            Self::Mainnet => 18333,
            Self::Testnet => 28333,
            Self::Devnet => 18333,
        }
    }
}

impl fmt::Display for ScrupleNetwork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ScrupleNetwork {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mainnet" => Ok(Self::Mainnet),
            "testnet" => Ok(Self::Testnet),
            "devnet" => Ok(Self::Devnet),
            other => Err(format!(
                "unknown Scruple network {other:?} (expected mainnet, testnet, or devnet)"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeMode {
    Embedded,
    External,
}

impl NodeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Embedded => "embedded",
            Self::External => "external",
        }
    }
}

impl FromStr for NodeMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "embedded" => Ok(Self::Embedded),
            "external" => Ok(Self::External),
            other => Err(format!("invalid node mode {other:?}")),
        }
    }
}

#[derive(Clone)]
pub struct NodeConnectionConfig {
    pub mode: NodeMode,
    pub rpc_url: String,
    pub cookie_path: Option<PathBuf>,
    pub rpc_token: Option<String>,
    pub network: ScrupleNetwork,
}

impl fmt::Debug for NodeConnectionConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeConnectionConfig")
            .field("mode", &self.mode)
            .field("rpc_url", &self.rpc_url)
            .field("cookie_path", &self.cookie_path)
            .field("rpc_token", &self.rpc_token.as_ref().map(|_| "[REDACTED]"))
            .field("network", &self.network)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WalletMode {
    AddressPool,
    StaticAddress,
    HotWallet,
}

impl WalletMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AddressPool => "address_pool",
            Self::StaticAddress => "static_address",
            Self::HotWallet => "hot_wallet",
        }
    }
}

impl FromStr for WalletMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "address_pool" => Ok(Self::AddressPool),
            "static_address" => Ok(Self::StaticAddress),
            "hot_wallet" => Ok(Self::HotWallet),
            other => Err(format!("invalid wallet mode {other:?}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaymentMethod {
    Ecash,
    Onchain,
}

impl PaymentMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ecash => "ecash",
            Self::Onchain => "onchain",
        }
    }
}

impl fmt::Display for PaymentMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PaymentMethod {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ecash" => Ok(Self::Ecash),
            "onchain" => Ok(Self::Onchain),
            other => Err(format!(
                "invalid payment method {other:?} (expected 'ecash' or 'onchain')"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InvoiceStatus {
    New,
    Processing,
    Settled,
    Expired,
    Invalid,
}

impl InvoiceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Processing => "processing",
            Self::Settled => "settled",
            Self::Expired => "expired",
            Self::Invalid => "invalid",
        }
    }

    pub fn webhook_event_name(self) -> &'static str {
        match self {
            Self::New => "invoice.created",
            Self::Processing => "invoice.processing",
            Self::Settled => "invoice.settled",
            Self::Expired => "invoice.expired",
            Self::Invalid => "invoice.invalid",
        }
    }
}

impl FromStr for InvoiceStatus {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "new" => Ok(Self::New),
            "processing" => Ok(Self::Processing),
            "settled" => Ok(Self::Settled),
            "expired" => Ok(Self::Expired),
            "invalid" => Ok(Self::Invalid),
            other => Err(format!("invalid invoice status {other:?}")),
        }
    }
}

/// Validated Scruple address parsed from Bech32m or legacy hex.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedAddress {
    /// Network encoded in Bech32m HRP, or `None` if parsed from network-agnostic legacy hex.
    pub network: Option<ScrupleNetwork>,
    /// Consensus address version (`1` = SQIsign L1 single-sig, `2` = native M-of-N multisig).
    pub version: u8,
    /// Lowercase 64-character hex representation of the 32-byte `addr_hash`.
    pub addr_hash_hex: String,
    /// Canonical BIP-350 Bech32m address formatted for the target network.
    pub canonical_bech32m: String,
    /// Whether the original input was unchecksummed legacy hex (`xsl1:...`/`xsl2:...`).
    pub was_legacy: bool,
}

/// Live status summary returned by the Scruple node `info` RPC.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeStatus {
    pub connected: bool,
    pub synced: bool,
    pub network: String,
    pub height: u64,
    pub header_height: u64,
    pub tip_hash: String,
    pub mempool_len: usize,
    pub mempool_bytes: usize,
    pub utxo_count: usize,
    pub connected_peers: usize,
    pub txindex: bool,
    pub dust_floor: u64,
    pub block_reward: u64,
    pub coinbase_maturity: u64,
    pub dsproof_count: usize,
    pub clock_skew_warnings: u64,
    pub pruned_below_height: u64,
    pub last_error: Option<String>,
}

impl NodeStatus {
    pub fn disconnected(network: ScrupleNetwork, error: impl Into<String>) -> Self {
        Self {
            connected: false,
            synced: false,
            network: network.as_str().to_string(),
            height: 0,
            header_height: 0,
            tip_hash: String::new(),
            mempool_len: 0,
            mempool_bytes: 0,
            utxo_count: 0,
            connected_peers: 0,
            txindex: false,
            dust_floor: DUST_FLOOR_GRAINS,
            block_reward: GRAINS_PER_XSL,
            coinbase_maturity: 24,
            dsproof_count: 0,
            clock_skew_warnings: 0,
            pruned_below_height: 0,
            last_error: Some(error.into()),
        }
    }
}

/// Output entry belonging to a watched address from `address_history`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddressHistoryOutput {
    pub out_index: u32,
    pub addr_hash: String,
    pub amount: u64,
}

/// Transaction entry returned by `address_history`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddressHistoryItem {
    pub txid: String,
    pub direction: String,
    pub amount: i64,
    pub fee: u64,
    pub block_height: Option<u64>,
    pub timestamp: Option<u64>,
    pub confirmations: u64,
    pub coinbase: bool,
    pub wallet_outputs: Vec<AddressHistoryOutput>,
}

/// Active 0-conf double-spend fraud proof returned by `dsproofs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoubleSpendProof {
    pub outpoint: String,
    pub original_txid: String,
    pub conflicting_txid: String,
}

/// Compact Scruple UTXO outpoint pointer: `(block_height, tx_index, out_index)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Outpoint {
    pub height: u64,
    pub tx_index: u32,
    pub out_index: u32,
}

/// Confirmed UTXO entry returned by Scruple's `utxos` RPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeUtxo {
    pub outpoint: Outpoint,
    /// 64-char lowercase hex transaction ID that created this output.
    pub txid: String,
    /// Consensus address version (`1` = v1 single-sig, `2` = v2 multisig).
    pub addr_version: u8,
    /// 64-char lowercase hex 32-byte address commitment hash.
    pub addr_hash: String,
    /// Value in grains (1 XSL = 100,000,000 grains).
    pub amount: u64,
    pub is_coinbase: bool,
    /// `true` iff non-coinbase OR `(tip_height + 1) >= outpoint.height + coinbase_maturity`.
    pub mature: bool,
}

/// Live mempool summary & recommended fee rate derived from Scruple's `mempool` RPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MempoolStats {
    pub tx_count: usize,
    pub total_bytes: usize,
    /// Minimum relay fee rate in grains/byte (always `>= MIN_RELAY_FEE_PER_BYTE`).
    pub min_fee_per_byte: u64,
    /// Recommended fee rate in grains/byte (always `>= MIN_RELAY_FEE_PER_BYTE`).
    pub recommended_fee_per_byte: u64,
}

/// Confirmation returned by Scruple's `submit_tx` RPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmitTxResult {
    pub txid: String,
    pub fee: u64,
    pub bytes: usize,
    pub fast_fluff: bool,
}

/// Format integer grains as a canonical trimmed decimal XSL string (e.g., 150_000_000 -> "1.5").
pub fn format_grains_as_xsl(grains: u64) -> String {
    let whole = grains / GRAINS_PER_XSL;
    let frac = grains % GRAINS_PER_XSL;
    if frac == 0 {
        return whole.to_string();
    }
    let frac_str = format!("{frac:08}");
    let trimmed = frac_str.trim_end_matches('0');
    format!("{whole}.{trimmed}")
}

/// Parse a decimal XSL string (up to 8 decimal places, non-negative) into exact integer grains.
pub fn parse_xsl_to_grains(input: &str) -> Result<u64, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("XSL amount cannot be empty".to_string());
    }
    if s.starts_with('-') || s.starts_with('+') {
        return Err("XSL amount must be an unsigned decimal".to_string());
    }
    let mut parts = s.split('.');
    let whole_str = parts.next().unwrap_or("");
    let frac_str = parts.next();
    if parts.next().is_some() {
        return Err("XSL amount has multiple decimal points".to_string());
    }
    if whole_str.is_empty() || !whole_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid whole XSL digits".to_string());
    }
    let whole: u64 = whole_str
        .parse()
        .map_err(|_| "XSL whole amount overflows u64".to_string())?;

    let frac: u64 = match frac_str {
        None => 0,
        Some("") => return Err("trailing decimal point without digits".to_string()),
        Some(f) => {
            if f.len() > 8 {
                return Err("XSL supports at most 8 decimal places (grains)".to_string());
            }
            if !f.bytes().all(|b| b.is_ascii_digit()) {
                return Err("invalid fractional XSL digits".to_string());
            }
            let padded = format!("{f:0<8}");
            padded
                .parse()
                .map_err(|_| "invalid fractional XSL amount".to_string())?
        }
    };

    whole
        .checked_mul(GRAINS_PER_XSL)
        .and_then(|w| w.checked_add(frac))
        .ok_or_else(|| "XSL amount overflows u64 grains".to_string())
}

/// Format canonical Scruple payment QR URI (`scruple:<bech32m_addr>?amount=<xsl>`).
pub fn format_payment_uri(bech32m_address: &str, amount_grains: u64) -> String {
    format!(
        "scruple:{}?amount={}",
        bech32m_address,
        format_grains_as_xsl(amount_grains)
    )
}

/// Format copyable `scruple-cash` CLI helper command for paying an invoice with ecash.
pub fn format_ecash_cli_command(federation_id: &str, amount_grains: u64, memo: &str) -> String {
    format!("scruple-cash send --fed-id {federation_id} --amount {amount_grains} --memo {memo}")
}

/// Format ScruplePay ecash checkout payment request URI for QR codes.
pub fn format_ecash_payment_uri(
    federation_id: &str,
    amount_grains: u64,
    mint_url: Option<&str>,
    memo: &str,
) -> String {
    let mut uri = format!("scruple-ecash:{federation_id}?amount={amount_grains}");
    if let Some(url) = mint_url {
        let encoded_mint: String = url::form_urlencoded::byte_serialize(url.as_bytes()).collect();
        uri.push_str("&mint=");
        uri.push_str(&encoded_mint);
    }
    if !memo.is_empty() {
        let encoded_memo: String = url::form_urlencoded::byte_serialize(memo.as_bytes()).collect();
        uri.push_str("&memo=");
        uri.push_str(&encoded_memo);
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grains_xsl_roundtrip() {
        assert_eq!(format_grains_as_xsl(0), "0");
        assert_eq!(format_grains_as_xsl(100_000_000), "1");
        assert_eq!(format_grains_as_xsl(150_000_000), "1.5");
        assert_eq!(format_grains_as_xsl(5_000), "0.00005");
        assert_eq!(format_grains_as_xsl(1), "0.00000001");

        assert_eq!(parse_xsl_to_grains("0").unwrap(), 0);
        assert_eq!(parse_xsl_to_grains("1").unwrap(), 100_000_000);
        assert_eq!(parse_xsl_to_grains("1.5").unwrap(), 150_000_000);
        assert_eq!(parse_xsl_to_grains("0.00005").unwrap(), 5_000);
        assert_eq!(parse_xsl_to_grains("0.00000001").unwrap(), 1);
        assert!(parse_xsl_to_grains("0.000000001").is_err());
        assert!(parse_xsl_to_grains("-1").is_err());
        assert!(parse_xsl_to_grains("1.").is_err());
    }
}
