use std::fmt;

use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Clone, FromRow)]
pub struct UserRow {
    pub id: String,
    pub email: String,
    pub name: String,
    pub password_hash: String,
    pub role: String,
    pub is_active: i64,
    pub totp_enabled: i64,
    pub totp_secret_enc: Option<String>,
    pub totp_pending_secret_enc: Option<String>,
    pub totp_last_used_step: Option<i64>,
    pub totp_enabled_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl fmt::Debug for UserRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserRow")
            .field("id", &self.id)
            .field("email", &self.email)
            .field("name", &self.name)
            .field("password_hash", &"[REDACTED]")
            .field("role", &self.role)
            .field("is_active", &self.is_active)
            .field("totp_enabled", &self.totp_enabled)
            .field(
                "totp_secret_enc",
                &self.totp_secret_enc.as_ref().map(|_| "[REDACTED]"),
            )
            .field(
                "totp_pending_secret_enc",
                &self.totp_pending_secret_enc.as_ref().map(|_| "[REDACTED]"),
            )
            .field("totp_last_used_step", &self.totp_last_used_step)
            .field("totp_enabled_at", &self.totp_enabled_at)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

#[derive(Clone, FromRow)]
pub struct SessionRow {
    pub token_hash: String,
    pub user_id: String,
    pub csrf_token: String,
    pub expires_at: String,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: String,
}

impl fmt::Debug for SessionRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionRow")
            .field("token_hash", &"[REDACTED]")
            .field("user_id", &self.user_id)
            .field("csrf_token", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .field("ip_address", &self.ip_address)
            .field("created_at", &self.created_at)
            .finish()
    }
}

#[derive(Clone, FromRow)]
pub struct NodeSettingsRow {
    pub id: i64,
    pub mode: String,
    pub rpc_url: String,
    pub cookie_path: Option<String>,
    pub rpc_token_encrypted: Option<String>,
    pub network: String,
    pub updated_at: String,
}

impl fmt::Debug for NodeSettingsRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NodeSettingsRow")
            .field("id", &self.id)
            .field("mode", &self.mode)
            .field("rpc_url", &self.rpc_url)
            .field("cookie_path", &self.cookie_path)
            .field(
                "rpc_token_encrypted",
                &self.rpc_token_encrypted.as_ref().map(|_| "[REDACTED]"),
            )
            .field("network", &self.network)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct StoreRow {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub wallet_mode: String,
    pub static_address: Option<String>,
    pub static_addr_hash: Option<String>,
    pub static_addr_version: Option<i64>,
    pub low_pool_threshold: i64,
    pub default_expiry_secs: i64,
    pub required_confirmations: i64,
    pub underpayment_tolerance_grains: i64,
    pub brand_color: String,
    pub logo_url: Option<String>,
    pub default_redirect_url: Option<String>,
    pub default_payment_method: String,
    pub ecash_enabled: i64,
    pub onchain_enabled: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct StoreMemberRow {
    pub store_id: String,
    pub user_id: String,
    pub role: String,
    pub created_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct StoreMemberWithUserRow {
    pub store_id: String,
    pub user_id: String,
    pub email: String,
    pub name: String,
    pub user_role: String,
    pub role: String,
    pub created_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct StoreAddressRow {
    pub id: String,
    pub store_id: String,
    pub address: String,
    pub addr_hash: String,
    pub addr_version: i64,
    pub label: Option<String>,
    pub status: String,
    pub assigned_invoice_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Default)]
pub struct AddressPoolCounts {
    pub available: i64,
    pub assigned: i64,
    pub retired: i64,
}

#[derive(Debug, Clone, FromRow)]
pub struct InvoiceRow {
    pub id: String,
    pub store_id: String,
    pub order_id: Option<String>,
    pub description: Option<String>,
    pub amount_grains: i64,
    pub received_grains: i64,
    pub confirmed_grains: i64,
    pub payment_address: Option<String>,
    pub payment_addr_hash: Option<String>,
    pub payment_addr_version: Option<i64>,
    pub payment_uri: Option<String>,
    pub required_confirmations: i64,
    pub status: String,
    pub status_reason: Option<String>,
    pub double_spend_detected: i64,
    pub metadata_json: String,
    pub redirect_url: Option<String>,
    pub expires_at: String,
    pub paid_at: Option<String>,
    pub settled_at: Option<String>,
    pub default_payment_method: String,
    pub ecash_enabled: i64,
    pub onchain_enabled: i64,
    pub paid_method: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct InvoicePaymentRow {
    pub id: String,
    pub invoice_id: String,
    pub txid: String,
    pub out_index: i64,
    pub amount_grains: i64,
    pub confirmations: i64,
    pub block_height: Option<i64>,
    pub double_spend_detected: i64,
    pub first_seen_at: String,
    pub confirmed_at: Option<String>,
    pub updated_at: String,
}

#[derive(Clone, FromRow)]
pub struct ApiKeyRow {
    pub id: String,
    pub store_id: String,
    pub created_by_user_id: String,
    pub label: String,
    pub key_prefix: String,
    pub key_hash: String,
    pub scopes_json: String,
    pub last_used_at: Option<String>,
    pub revoked_at: Option<String>,
    pub created_at: String,
}

impl fmt::Debug for ApiKeyRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiKeyRow")
            .field("id", &self.id)
            .field("store_id", &self.store_id)
            .field("created_by_user_id", &self.created_by_user_id)
            .field("label", &self.label)
            .field("key_prefix", &self.key_prefix)
            .field("key_hash", &"[REDACTED]")
            .field("scopes_json", &self.scopes_json)
            .field("last_used_at", &self.last_used_at)
            .field("revoked_at", &self.revoked_at)
            .field("created_at", &self.created_at)
            .finish()
    }
}

#[derive(Clone, FromRow)]
pub struct WebhookRow {
    pub id: String,
    pub store_id: String,
    pub url: String,
    pub secret_encrypted: String,
    pub events_json: String,
    pub enabled: i64,
    pub created_at: String,
    pub updated_at: String,
}

impl fmt::Debug for WebhookRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WebhookRow")
            .field("id", &self.id)
            .field("store_id", &self.store_id)
            .field("url", &self.url)
            .field("secret_encrypted", &"[REDACTED]")
            .field("events_json", &self.events_json)
            .field("enabled", &self.enabled)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

#[derive(Debug, Clone, FromRow)]
pub struct WebhookDeliveryRow {
    pub id: String,
    pub webhook_id: String,
    pub store_id: String,
    pub invoice_id: Option<String>,
    pub event_type: String,
    pub payload_json: String,
    pub attempt: i64,
    pub max_attempts: i64,
    pub status: String,
    pub http_status: Option<i64>,
    pub response_body_snippet: Option<String>,
    pub error_message: Option<String>,
    pub next_retry_at: Option<String>,
    pub created_at: String,
    pub completed_at: Option<String>,
}

#[derive(Clone, FromRow)]
pub struct AuthChallengeRow {
    pub token_hash: String,
    pub user_id: String,
    pub attempts: i64,
    pub expires_at: String,
    pub consumed_at: Option<String>,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub created_at: String,
}

impl fmt::Debug for AuthChallengeRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthChallengeRow")
            .field("token_hash", &"[REDACTED]")
            .field("user_id", &self.user_id)
            .field("attempts", &self.attempts)
            .field("expires_at", &self.expires_at)
            .field("consumed_at", &self.consumed_at)
            .field("created_at", &self.created_at)
            .finish()
    }
}

#[derive(Clone, FromRow)]
pub struct StoreHotWalletRow {
    pub store_id: String,
    pub master_seed_encrypted: String,
    pub mnemonic_backed_up: i64,
    pub next_receive_index: i64,
    pub next_change_index: i64,
    pub created_by_user_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl fmt::Debug for StoreHotWalletRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoreHotWalletRow")
            .field("store_id", &self.store_id)
            .field("master_seed_encrypted", &"[REDACTED]")
            .field("mnemonic_backed_up", &self.mnemonic_backed_up)
            .field("next_receive_index", &self.next_receive_index)
            .field("next_change_index", &self.next_change_index)
            .field("created_by_user_id", &self.created_by_user_id)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct HotWalletAddressRow {
    pub id: String,
    pub store_id: String,
    pub hd_index: i64,
    pub is_change: i64,
    pub address: String,
    pub addr_hash: String,
    pub pubkey_hex: String,
    pub label: Option<String>,
    pub assigned_invoice_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct WalletBroadcastRow {
    pub id: String,
    pub store_id: String,
    pub txid: String,
    pub recipient_address: String,
    pub recipient_addr_hash: String,
    pub recipient_addr_version: i64,
    pub amount_grains: i64,
    pub fee_grains: i64,
    pub change_grains: i64,
    pub change_address: Option<String>,
    pub tx_bytes: i64,
    pub fast_fluff: i64,
    pub spent_outpoints_json: String,
    pub status: String,
    pub initiated_by_user_id: Option<String>,
    pub note: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct StoreEcashMintRow {
    pub store_id: String,
    pub federation_id: String,
    pub name: String,
    pub urls_json: String,
    pub enabled: i64,
    pub is_primary: i64,
    pub network: String,
    pub status: String,
    pub swap_fee_grains: i64,
    pub min_melt_fee_reserve_grains: i64,
    pub soft_balance_cap_grains: i64,
    pub reserves_healthy: Option<i64>,
    pub last_synced_at: Option<String>,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl StoreEcashMintRow {
    pub fn urls(&self) -> Vec<String> {
        serde_json::from_str(&self.urls_json).unwrap_or_default()
    }
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct InvoiceEcashPaymentRow {
    pub id: String,
    pub invoice_id: String,
    pub store_id: String,
    pub federation_id: String,
    pub request_id: String,
    pub out_tree_id: i64,
    pub leaf_index: i64,
    pub gross_grains: i64,
    pub fee_grains: i64,
    pub net_grains: i64,
    pub settled_at: String,
}

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct EcashTransactionRow {
    pub id: String,
    pub store_id: String,
    pub invoice_id: Option<String>,
    pub federation_id: String,
    pub kind: String,
    pub gross_grains: i64,
    pub fee_grains: i64,
    pub net_grains: i64,
    pub status: String,
    pub request_id: Option<String>,
    pub quote_id: Option<String>,
    pub l1_txid: Option<String>,
    pub memo: Option<String>,
    pub destination: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}
