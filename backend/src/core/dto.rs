use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::db::models::*;
use crate::db::repo::now_rfc3339;
use crate::types::{
    format_ecash_cli_command, format_ecash_payment_uri, format_grains_as_xsl, ScrupleNetwork,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserResponse {
    pub id: String,
    pub email: String,
    pub name: String,
    pub role: String,
    pub is_active: bool,
    pub totp_enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl From<UserRow> for UserResponse {
    fn from(r: UserRow) -> Self {
        Self {
            id: r.id,
            email: r.email,
            name: r.name,
            role: r.role,
            is_active: r.is_active != 0,
            totp_enabled: r.totp_enabled != 0,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct StoreEcashSummary {
    pub mint_count: i64,
    pub enabled_mint_count: i64,
    pub balance_grains: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreResponse {
    pub id: String,
    pub name: String,
    pub slug: String,
    pub wallet_mode: String,
    pub static_address: Option<String>,
    pub static_addr_version: Option<i64>,
    pub low_pool_threshold: i64,
    pub default_expiry_secs: i64,
    pub required_confirmations: i64,
    pub underpayment_tolerance_grains: i64,
    pub brand_color: String,
    pub logo_url: Option<String>,
    pub default_redirect_url: Option<String>,
    pub available_addresses: i64,
    pub low_pool_warning: bool,
    pub default_payment_method: String,
    pub ecash_enabled: bool,
    pub onchain_enabled: bool,
    pub ecash_mint_count: i64,
    pub ecash_ready: bool,
    pub ecash_balance_grains: u64,
    pub ecash_balance_xsl: String,
    pub created_at: String,
    pub updated_at: String,
}

impl StoreResponse {
    pub fn from_row(row: StoreRow, counts: &AddressPoolCounts, ecash: &StoreEcashSummary) -> Self {
        let low_pool_warning =
            row.wallet_mode == "address_pool" && counts.available <= row.low_pool_threshold;
        let ecash_enabled = row.ecash_enabled != 0;
        let onchain_enabled = row.onchain_enabled != 0;
        let ecash_ready = ecash_enabled && ecash.enabled_mint_count > 0;
        Self {
            id: row.id,
            name: row.name,
            slug: row.slug,
            wallet_mode: row.wallet_mode,
            static_address: row.static_address,
            static_addr_version: row.static_addr_version,
            low_pool_threshold: row.low_pool_threshold,
            default_expiry_secs: row.default_expiry_secs,
            required_confirmations: row.required_confirmations,
            underpayment_tolerance_grains: row.underpayment_tolerance_grains,
            brand_color: row.brand_color,
            logo_url: row.logo_url,
            default_redirect_url: row.default_redirect_url,
            available_addresses: counts.available,
            low_pool_warning,
            default_payment_method: row.default_payment_method,
            ecash_enabled,
            onchain_enabled,
            ecash_mint_count: ecash.mint_count,
            ecash_ready,
            ecash_balance_grains: ecash.balance_grains,
            ecash_balance_xsl: format_grains_as_xsl(ecash.balance_grains),
            created_at: row.created_at,
            updated_at: row.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletCountsDto {
    pub available: i64,
    pub assigned: i64,
    pub retired: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletAddressDto {
    pub id: String,
    pub address: String,
    pub addr_hash: String,
    pub addr_version: i64,
    pub label: Option<String>,
    pub status: String,
    pub assigned_invoice_id: Option<String>,
    pub created_at: String,
}

impl From<StoreAddressRow> for WalletAddressDto {
    fn from(r: StoreAddressRow) -> Self {
        Self {
            id: r.id,
            address: r.address,
            addr_hash: r.addr_hash,
            addr_version: r.addr_version,
            label: r.label,
            status: r.status,
            assigned_invoice_id: r.assigned_invoice_id,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletResponse {
    pub wallet_mode: String,
    pub static_address: Option<String>,
    pub static_addr_version: Option<i64>,
    pub low_pool_threshold: i64,
    pub low_pool_warning: bool,
    pub counts: WalletCountsDto,
    pub addresses: Vec<WalletAddressDto>,
    pub hot_wallet_initialized: bool,
    pub hot_wallet_backed_up: bool,
    pub hot_wallet_next_receive_index: Option<u32>,
    pub hot_wallet_next_change_index: Option<u32>,
    pub hot_wallet_address_count: i64,
}

impl WalletResponse {
    pub fn build(
        store: &StoreRow,
        counts: &AddressPoolCounts,
        addresses: Vec<StoreAddressRow>,
        hot_wallet: Option<&StoreHotWalletRow>,
        hot_wallet_address_count: i64,
    ) -> Self {
        let low_pool_warning =
            store.wallet_mode == "address_pool" && counts.available <= store.low_pool_threshold;
        Self {
            wallet_mode: store.wallet_mode.clone(),
            static_address: store.static_address.clone(),
            static_addr_version: store.static_addr_version,
            low_pool_threshold: store.low_pool_threshold,
            low_pool_warning,
            counts: WalletCountsDto {
                available: counts.available,
                assigned: counts.assigned,
                retired: counts.retired,
            },
            addresses: addresses.into_iter().map(WalletAddressDto::from).collect(),
            hot_wallet_initialized: hot_wallet.is_some(),
            hot_wallet_backed_up: hot_wallet
                .map(|w| w.mnemonic_backed_up != 0)
                .unwrap_or(false),
            hot_wallet_next_receive_index: hot_wallet.map(|w| w.next_receive_index.max(0) as u32),
            hot_wallet_next_change_index: hot_wallet.map(|w| w.next_change_index.max(0) as u32),
            hot_wallet_address_count,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashAcceptedMintDto {
    pub federation_id: String,
    pub name: String,
    pub urls: Vec<String>,
    pub swap_fee_grains: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckoutEcashInfo {
    pub enabled: bool,
    pub accepted_mints: Vec<EcashAcceptedMintDto>,
    pub amount_grains: u64,
    pub amount_xsl: String,
    pub memo: String,
    pub cli_command: String,
    pub payment_request_uri: String,
}

pub fn build_checkout_ecash_info(
    invoice: &InvoiceRow,
    enabled_mints: &[StoreEcashMintRow],
) -> Option<CheckoutEcashInfo> {
    if invoice.ecash_enabled == 0 {
        return None;
    }
    let accepted_mints: Vec<EcashAcceptedMintDto> = enabled_mints
        .iter()
        .filter(|m| m.enabled != 0)
        .map(|m| EcashAcceptedMintDto {
            federation_id: m.federation_id.clone(),
            name: m.name.clone(),
            urls: m.urls(),
            swap_fee_grains: m.swap_fee_grains.max(0) as u64,
        })
        .collect();

    let amount = invoice.amount_grains.max(0) as u64;
    if accepted_mints.is_empty() {
        return Some(CheckoutEcashInfo {
            enabled: false,
            amount_grains: amount,
            amount_xsl: format_grains_as_xsl(amount),
            memo: invoice.id.clone(),
            cli_command: String::new(),
            payment_request_uri: String::new(),
            accepted_mints,
        });
    }

    // Prefer the first enabled mint (primary-first order) whose swap_fee_grains < amount so
    // micro-invoices never generate a CLI command targeting a mint whose fee >= amount.
    let chosen = accepted_mints
        .iter()
        .find(|m| m.swap_fee_grains < amount)
        .unwrap_or(&accepted_mints[0]);
    let primary_fed = chosen.federation_id.as_str();
    let primary_url = chosen.urls.first().map(String::as_str);

    Some(CheckoutEcashInfo {
        enabled: true,
        amount_grains: amount,
        amount_xsl: format_grains_as_xsl(amount),
        memo: invoice.id.clone(),
        cli_command: format_ecash_cli_command(primary_fed, amount, &invoice.id),
        payment_request_uri: format_ecash_payment_uri(
            primary_fed,
            amount,
            primary_url,
            &invoice.id,
        ),
        accepted_mints,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckoutPaymentDto {
    pub txid: String,
    pub out_index: u32,
    pub amount_grains: u64,
    pub amount_xsl: String,
    pub confirmations: u64,
    pub double_spend_detected: bool,
    pub payment_method: String,
    pub federation_id: Option<String>,
    pub fee_grains: Option<u64>,
    pub first_seen_at: Option<String>,
    pub confirmed_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvoicePaymentDto {
    pub txid: String,
    pub out_index: u32,
    pub amount_grains: u64,
    pub amount_xsl: String,
    pub confirmations: u64,
    pub block_height: Option<u64>,
    pub double_spend_detected: bool,
    pub first_seen_at: String,
    pub confirmed_at: Option<String>,
    pub payment_method: String,
    pub federation_id: Option<String>,
    pub fee_grains: Option<u64>,
}

impl From<InvoicePaymentRow> for InvoicePaymentDto {
    fn from(r: InvoicePaymentRow) -> Self {
        let amt = r.amount_grains.max(0) as u64;
        Self {
            txid: r.txid,
            out_index: r.out_index.max(0) as u32,
            amount_grains: amt,
            amount_xsl: format_grains_as_xsl(amt),
            confirmations: r.confirmations.max(0) as u64,
            block_height: r.block_height.map(|h| h.max(0) as u64),
            double_spend_detected: r.double_spend_detected != 0,
            first_seen_at: r.first_seen_at,
            confirmed_at: r.confirmed_at,
            payment_method: "onchain".to_string(),
            federation_id: None,
            fee_grains: None,
        }
    }
}

impl From<InvoiceEcashPaymentRow> for InvoicePaymentDto {
    fn from(r: InvoiceEcashPaymentRow) -> Self {
        let amt = r.gross_grains.max(0) as u64;
        Self {
            txid: r.request_id,
            out_index: r.leaf_index.max(0) as u32,
            amount_grains: amt,
            amount_xsl: format_grains_as_xsl(amt),
            confirmations: 0,
            block_height: None,
            double_spend_detected: false,
            first_seen_at: r.settled_at.clone(),
            confirmed_at: Some(r.settled_at),
            payment_method: "ecash".to_string(),
            federation_id: Some(r.federation_id),
            fee_grains: Some(r.fee_grains.max(0) as u64),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckoutResponse {
    pub id: String,
    pub store_name: String,
    pub brand_color: String,
    pub logo_url: Option<String>,
    pub order_id: Option<String>,
    pub description: Option<String>,
    pub amount_grains: u64,
    pub amount_xsl: String,
    pub received_grains: u64,
    pub received_xsl: String,
    pub confirmed_grains: u64,
    pub confirmed_xsl: String,
    pub remaining_grains: u64,
    pub remaining_xsl: String,
    pub payment_address: Option<String>,
    pub payment_uri: Option<String>,
    pub network: String,
    pub status: String,
    pub status_reason: Option<String>,
    pub confirmations: u64,
    pub required_confirmations: u64,
    pub double_spend_detected: bool,
    pub overpaid: bool,
    pub redirect_url: Option<String>,
    pub expires_at: String,
    pub server_time: String,
    pub paid_at: Option<String>,
    pub settled_at: Option<String>,
    pub default_payment_method: String,
    pub ecash_enabled: bool,
    pub onchain_enabled: bool,
    pub paid_method: Option<String>,
    pub ecash: Option<CheckoutEcashInfo>,
    pub payments: Vec<CheckoutPaymentDto>,
}

pub fn compute_effective_confirmations(payments: &[InvoicePaymentRow]) -> u64 {
    if payments.is_empty() {
        return 0;
    }
    payments
        .iter()
        .map(|p| p.confirmations.max(0) as u64)
        .min()
        .unwrap_or(0)
}

pub fn build_checkout_response(
    invoice: &InvoiceRow,
    store: &StoreRow,
    payments: &[InvoicePaymentRow],
    ecash_payments: &[InvoiceEcashPaymentRow],
    enabled_mints: &[StoreEcashMintRow],
    network: ScrupleNetwork,
) -> CheckoutResponse {
    let amount = invoice.amount_grains.max(0) as u64;
    let received = invoice.received_grains.max(0) as u64;
    let confirmed = invoice.confirmed_grains.max(0) as u64;
    let remaining = amount.saturating_sub(received);
    let confirmations = compute_effective_confirmations(payments);

    let mut combined_payments: Vec<CheckoutPaymentDto> = payments
        .iter()
        .map(|p| {
            let amt = p.amount_grains.max(0) as u64;
            CheckoutPaymentDto {
                txid: p.txid.clone(),
                out_index: p.out_index.max(0) as u32,
                amount_grains: amt,
                amount_xsl: format_grains_as_xsl(amt),
                confirmations: p.confirmations.max(0) as u64,
                double_spend_detected: p.double_spend_detected != 0,
                payment_method: "onchain".to_string(),
                federation_id: None,
                fee_grains: None,
                first_seen_at: Some(p.first_seen_at.clone()),
                confirmed_at: p.confirmed_at.clone(),
            }
        })
        .collect();

    for ep in ecash_payments {
        let amt = ep.gross_grains.max(0) as u64;
        combined_payments.push(CheckoutPaymentDto {
            txid: ep.request_id.clone(),
            out_index: ep.leaf_index.max(0) as u32,
            amount_grains: amt,
            amount_xsl: format_grains_as_xsl(amt),
            confirmations: 0,
            double_spend_detected: false,
            payment_method: "ecash".to_string(),
            federation_id: Some(ep.federation_id.clone()),
            fee_grains: Some(ep.fee_grains.max(0) as u64),
            first_seen_at: Some(ep.settled_at.clone()),
            confirmed_at: Some(ep.settled_at.clone()),
        });
    }

    CheckoutResponse {
        id: invoice.id.clone(),
        store_name: store.name.clone(),
        brand_color: store.brand_color.clone(),
        logo_url: store.logo_url.clone(),
        order_id: invoice.order_id.clone(),
        description: invoice.description.clone(),
        amount_grains: amount,
        amount_xsl: format_grains_as_xsl(amount),
        received_grains: received,
        received_xsl: format_grains_as_xsl(received),
        confirmed_grains: confirmed,
        confirmed_xsl: format_grains_as_xsl(confirmed),
        remaining_grains: remaining,
        remaining_xsl: format_grains_as_xsl(remaining),
        payment_address: invoice.payment_address.clone(),
        payment_uri: invoice.payment_uri.clone(),
        network: network.as_str().to_string(),
        status: invoice.status.clone(),
        status_reason: invoice.status_reason.clone(),
        confirmations,
        required_confirmations: invoice.required_confirmations.max(0) as u64,
        double_spend_detected: invoice.double_spend_detected != 0,
        overpaid: received > amount,
        redirect_url: invoice.redirect_url.clone(),
        expires_at: invoice.expires_at.clone(),
        server_time: now_rfc3339(),
        paid_at: invoice.paid_at.clone(),
        settled_at: invoice.settled_at.clone(),
        default_payment_method: invoice.default_payment_method.clone(),
        ecash_enabled: invoice.ecash_enabled != 0,
        onchain_enabled: invoice.onchain_enabled != 0,
        paid_method: invoice.paid_method.clone(),
        ecash: build_checkout_ecash_info(invoice, enabled_mints),
        payments: combined_payments,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashCheckoutReceipt {
    pub federation_id: String,
    pub request_id: String,
    pub gross_grains: u64,
    pub gross_xsl: String,
    pub fee_grains: u64,
    pub net_grains: u64,
    pub net_xsl: String,
    pub settled_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PayInvoiceWithEcashResponse {
    pub invoice: CheckoutResponse,
    pub receipt: EcashCheckoutReceipt,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvoiceResponse {
    pub id: String,
    pub store_id: String,
    pub order_id: Option<String>,
    pub description: Option<String>,
    pub amount_grains: u64,
    pub amount_xsl: String,
    pub received_grains: u64,
    pub received_xsl: String,
    pub confirmed_grains: u64,
    pub confirmed_xsl: String,
    pub remaining_grains: u64,
    pub remaining_xsl: String,
    pub payment_address: Option<String>,
    pub payment_addr_hash: Option<String>,
    pub payment_addr_version: Option<u8>,
    pub payment_uri: Option<String>,
    pub checkout_url: String,
    pub confirmations: u64,
    pub required_confirmations: u64,
    pub status: String,
    pub status_reason: Option<String>,
    pub double_spend_detected: bool,
    pub overpaid: bool,
    pub default_payment_method: String,
    pub ecash_enabled: bool,
    pub onchain_enabled: bool,
    pub paid_method: Option<String>,
    pub ecash: Option<CheckoutEcashInfo>,
    pub metadata: Value,
    pub redirect_url: Option<String>,
    pub expires_at: String,
    pub paid_at: Option<String>,
    pub settled_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub payments: Vec<InvoicePaymentDto>,
}

pub fn build_invoice_response(
    invoice: &InvoiceRow,
    payments: Vec<InvoicePaymentRow>,
    ecash_payments: Vec<InvoiceEcashPaymentRow>,
    enabled_mints: &[StoreEcashMintRow],
    public_url: &str,
) -> InvoiceResponse {
    let amount = invoice.amount_grains.max(0) as u64;
    let received = invoice.received_grains.max(0) as u64;
    let confirmed = invoice.confirmed_grains.max(0) as u64;
    let remaining = amount.saturating_sub(received);
    let confirmations = compute_effective_confirmations(&payments);
    let metadata: Value = serde_json::from_str(&invoice.metadata_json)
        .unwrap_or_else(|_| Value::Object(serde_json::Map::new()));

    let mut combined_payments: Vec<InvoicePaymentDto> =
        payments.into_iter().map(InvoicePaymentDto::from).collect();
    combined_payments.extend(ecash_payments.into_iter().map(InvoicePaymentDto::from));

    InvoiceResponse {
        id: invoice.id.clone(),
        store_id: invoice.store_id.clone(),
        order_id: invoice.order_id.clone(),
        description: invoice.description.clone(),
        amount_grains: amount,
        amount_xsl: format_grains_as_xsl(amount),
        received_grains: received,
        received_xsl: format_grains_as_xsl(received),
        confirmed_grains: confirmed,
        confirmed_xsl: format_grains_as_xsl(confirmed),
        remaining_grains: remaining,
        remaining_xsl: format_grains_as_xsl(remaining),
        payment_address: invoice.payment_address.clone(),
        payment_addr_hash: invoice.payment_addr_hash.clone(),
        payment_addr_version: invoice.payment_addr_version.map(|v| v as u8),
        payment_uri: invoice.payment_uri.clone(),
        checkout_url: format!("{}/i/{}", public_url.trim_end_matches('/'), invoice.id),
        confirmations,
        required_confirmations: invoice.required_confirmations.max(0) as u64,
        status: invoice.status.clone(),
        status_reason: invoice.status_reason.clone(),
        double_spend_detected: invoice.double_spend_detected != 0,
        overpaid: received > amount,
        default_payment_method: invoice.default_payment_method.clone(),
        ecash_enabled: invoice.ecash_enabled != 0,
        onchain_enabled: invoice.onchain_enabled != 0,
        paid_method: invoice.paid_method.clone(),
        ecash: build_checkout_ecash_info(invoice, enabled_mints),
        metadata,
        redirect_url: invoice.redirect_url.clone(),
        expires_at: invoice.expires_at.clone(),
        paid_at: invoice.paid_at.clone(),
        settled_at: invoice.settled_at.clone(),
        created_at: invoice.created_at.clone(),
        updated_at: invoice.updated_at.clone(),
        payments: combined_payments,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyResponse {
    pub id: String,
    pub store_id: String,
    pub label: String,
    pub key_prefix: String,
    pub scopes: Vec<String>,
    pub last_used_at: Option<String>,
    pub revoked_at: Option<String>,
    pub created_at: String,
}

impl From<ApiKeyRow> for ApiKeyResponse {
    fn from(r: ApiKeyRow) -> Self {
        let scopes: Vec<String> = serde_json::from_str(&r.scopes_json).unwrap_or_default();
        Self {
            id: r.id,
            store_id: r.store_id,
            label: r.label,
            key_prefix: r.key_prefix,
            scopes,
            last_used_at: r.last_used_at,
            revoked_at: r.revoked_at,
            created_at: r.created_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiKeyCreatedResponse {
    pub id: String,
    pub store_id: String,
    pub label: String,
    pub key_prefix: String,
    pub scopes: Vec<String>,
    pub last_used_at: Option<String>,
    pub revoked_at: Option<String>,
    pub created_at: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookResponse {
    pub id: String,
    pub store_id: String,
    pub url: String,
    pub events: Vec<String>,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

impl From<WebhookRow> for WebhookResponse {
    fn from(r: WebhookRow) -> Self {
        let events: Vec<String> = serde_json::from_str(&r.events_json).unwrap_or_default();
        Self {
            id: r.id,
            store_id: r.store_id,
            url: r.url,
            events,
            enabled: r.enabled != 0,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookWithSecretResponse {
    pub id: String,
    pub store_id: String,
    pub url: String,
    pub events: Vec<String>,
    pub enabled: bool,
    pub created_at: String,
    pub updated_at: String,
    pub secret: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookDeliveryResponse {
    pub id: String,
    pub webhook_id: String,
    pub store_id: String,
    pub invoice_id: Option<String>,
    pub event_type: String,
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

impl From<WebhookDeliveryRow> for WebhookDeliveryResponse {
    fn from(r: WebhookDeliveryRow) -> Self {
        Self {
            id: r.id,
            webhook_id: r.webhook_id,
            store_id: r.store_id,
            invoice_id: r.invoice_id,
            event_type: r.event_type,
            attempt: r.attempt,
            max_attempts: r.max_attempts,
            status: r.status,
            http_status: r.http_status,
            response_body_snippet: r.response_body_snippet,
            error_message: r.error_message,
            next_retry_at: r.next_retry_at,
            created_at: r.created_at,
            completed_at: r.completed_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeSettingsResponse {
    pub mode: String,
    pub rpc_url: String,
    pub cookie_path: Option<String>,
    pub network: String,
    pub has_manual_token: bool,
    pub updated_at: String,
}

impl From<NodeSettingsRow> for NodeSettingsResponse {
    fn from(r: NodeSettingsRow) -> Self {
        Self {
            mode: r.mode,
            rpc_url: r.rpc_url,
            cookie_path: r.cookie_path,
            network: r.network,
            has_manual_token: r.rpc_token_encrypted.is_some(),
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InvoiceCountsDto {
    pub new: i64,
    pub processing: i64,
    pub settled: i64,
    pub expired: i64,
    pub invalid: i64,
    pub total: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PoolHealthDto {
    pub wallet_mode: String,
    pub available_addresses: i64,
    pub assigned_addresses: i64,
    pub retired_addresses: i64,
    pub low_pool_threshold: i64,
    pub low_pool_warning: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookHealthDto {
    pub total: i64,
    pub enabled: i64,
    pub failed_deliveries_24h: i64,
    pub dead_deliveries_24h: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreStatsResponse {
    pub store_id: String,
    pub total_settled_grains: u64,
    pub total_settled_xsl: String,
    pub ecash_balance_grains: u64,
    pub ecash_balance_xsl: String,
    pub ecash_mint_count: i64,
    pub ecash_ready: bool,
    pub settled_ecash_grains: u64,
    pub settled_ecash_xsl: String,
    pub settled_onchain_grains: u64,
    pub settled_onchain_xsl: String,
    pub settled_ecash_count: i64,
    pub settled_onchain_count: i64,
    pub counts: InvoiceCountsDto,
    pub pool: PoolHealthDto,
    pub webhooks: WebhookHealthDto,
    pub recent_invoices: Vec<InvoiceResponse>,
}

/// Format a signed grain delta as a canonical decimal XSL string (e.g. -150_000_000 -> "-1.5").
pub fn format_signed_grains_as_xsl(grains: i64) -> String {
    if grains < 0 {
        format!("-{}", format_grains_as_xsl(grains.unsigned_abs()))
    } else {
        format_grains_as_xsl(grains as u64)
    }
}

// ============================================================================
// TOTP 2FA DTOs (Architecture Section 11.3)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TotpStatusResponse {
    pub totp_enabled: bool,
    pub totp_enabled_at: Option<String>,
    pub remaining_recovery_codes: i64,
    pub has_pending_setup: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TotpSetupResponse {
    pub secret_base32: String,
    pub otpauth_uri: String,
    pub issuer: String,
    pub account: String,
    pub digits: u32,
    pub period_secs: u64,
}

impl fmt::Debug for TotpSetupResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TotpSetupResponse")
            .field("secret_base32", &"[REDACTED]")
            .field("otpauth_uri", &"[REDACTED]")
            .field("issuer", &self.issuer)
            .field("account", &self.account)
            .field("digits", &self.digits)
            .field("period_secs", &self.period_secs)
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct TotpEnableResponse {
    pub totp_enabled: bool,
    pub recovery_codes: Vec<String>,
}

impl fmt::Debug for TotpEnableResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TotpEnableResponse")
            .field("totp_enabled", &self.totp_enabled)
            .field("recovery_codes", &"[REDACTED]")
            .finish()
    }
}

// ============================================================================
// Hot Wallet & Send/Receive DTOs (Architecture Section 11.4)
// ============================================================================

#[derive(Clone, Serialize, Deserialize)]
pub struct HotWalletCreateResponse {
    pub mnemonic: String,
    pub first_address: String,
    pub addr_hash: String,
    pub wallet_mode: String,
    pub mnemonic_backed_up: bool,
}

impl fmt::Debug for HotWalletCreateResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HotWalletCreateResponse")
            .field("mnemonic", &"[REDACTED]")
            .field("first_address", &self.first_address)
            .field("addr_hash", &self.addr_hash)
            .field("wallet_mode", &self.wallet_mode)
            .field("mnemonic_backed_up", &self.mnemonic_backed_up)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotWalletImportResponse {
    pub first_address: String,
    pub discovered_receive_count: usize,
    pub discovered_change_count: usize,
    pub wallet_mode: String,
    pub mnemonic_backed_up: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletBalanceResponse {
    pub wallet_mode: String,
    pub can_send: bool,
    pub confirmed_spendable_grains: u64,
    pub confirmed_spendable_xsl: String,
    pub immature_grains: u64,
    pub immature_xsl: String,
    pub unconfirmed_incoming_grains: u64,
    pub unconfirmed_incoming_xsl: String,
    pub pending_outgoing_grains: u64,
    pub pending_outgoing_xsl: String,
    pub total_grains: u64,
    pub total_xsl: String,
    pub utxo_count: usize,
    pub spendable_utxo_count: usize,
    pub recommended_fee_per_byte: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletReceiveAddressDto {
    pub id: String,
    pub hd_index: Option<u32>,
    pub address: String,
    pub addr_hash: String,
    pub label: Option<String>,
    pub assigned_invoice_id: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletReceiveResponse {
    pub wallet_mode: String,
    pub current_address: Option<String>,
    pub current_addr_hash: Option<String>,
    pub payment_uri: Option<String>,
    pub can_generate: bool,
    pub addresses: Vec<WalletReceiveAddressDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneratedReceiveAddressResponse {
    pub id: String,
    pub hd_index: u32,
    pub address: String,
    pub addr_hash: String,
    pub label: Option<String>,
    pub payment_uri: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletTransactionItemDto {
    pub txid: String,
    pub direction: String,
    pub amount_grains: i64,
    pub amount_xsl: String,
    pub fee_grains: u64,
    pub fee_xsl: String,
    pub block_height: Option<u64>,
    pub timestamp: Option<u64>,
    pub confirmations: u64,
    pub coinbase: bool,
    pub status: String,
    pub recipient_address: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletTransactionsResponse {
    pub items: Vec<WalletTransactionItemDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletFeeEstimateResponse {
    pub tx_bytes: usize,
    pub fee_grains: u64,
    pub fee_xsl: String,
    pub fee_rate_grains_per_byte: u64,
    pub input_count: usize,
    pub has_change: bool,
    pub change_grains: u64,
    pub change_xsl: String,
    pub max_sendable_grains: u64,
    pub max_sendable_xsl: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WalletSendResponse {
    pub txid: String,
    pub recipient_address: String,
    pub amount_grains: u64,
    pub amount_xsl: String,
    pub fee_grains: u64,
    pub fee_xsl: String,
    pub change_grains: u64,
    pub change_xsl: String,
    pub tx_bytes: usize,
    pub fast_fluff: bool,
}

// ============================================================================
// Admin Ecash Wallet DTOs
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashMintSummary {
    pub federation_id: String,
    pub name: String,
    pub urls: Vec<String>,
    pub enabled: bool,
    pub is_primary: bool,
    pub network: String,
    pub status: String,
    pub balance_grains: u64,
    pub balance_xsl: String,
    pub unspent_note_count: usize,
    pub max_single_send_grains: u64,
    pub max_single_send_xsl: String,
    pub swap_fee_grains: u64,
    pub min_melt_fee_reserve_grains: u64,
    pub soft_balance_cap_grains: u64,
    pub retired_tree_grains: u64,
    pub reserves_healthy: Option<bool>,
    pub last_synced_at: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashWalletOverview {
    pub initialized: bool,
    pub ecash_enabled: bool,
    pub default_payment_method: String,
    pub default_mint_url: Option<String>,
    pub default_mint_urls: Vec<String>,
    pub total_balance_grains: u64,
    pub total_balance_xsl: String,
    pub total_unspent_notes: usize,
    pub mints: Vec<EcashMintSummary>,
    pub notes_needing_consolidation: usize,
    pub retired_tree_warning: bool,
    pub can_spend: bool,
    pub totp_enabled: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct EcashInitResponse {
    pub initialized: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mnemonic: Option<String>,
}

impl fmt::Debug for EcashInitResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashInitResponse")
            .field("initialized", &self.initialized)
            .field("mnemonic", &self.mnemonic.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct EcashAddMintResponse {
    pub mint: EcashMintSummary,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mnemonic: Option<String>,
}

impl fmt::Debug for EcashAddMintResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashAddMintResponse")
            .field("mint", &self.mint)
            .field("mnemonic", &self.mnemonic.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashMintResponse {
    pub mint: EcashMintSummary,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashDeleteMintResponse {
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashReceiveResponse {
    pub federation_id: String,
    pub gross_grains: u64,
    pub gross_xsl: String,
    pub fee_grains: u64,
    pub net_grains: u64,
    pub net_xsl: String,
    pub transaction_id: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct EcashSendResponse {
    pub token: String,
    pub federation_id: String,
    pub amount_grains: u64,
    pub amount_xsl: String,
    pub fee_grains: u64,
    pub change_grains: u64,
    pub transaction_id: String,
}

impl fmt::Debug for EcashSendResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashSendResponse")
            .field("token", &"[REDACTED]")
            .field("federation_id", &self.federation_id)
            .field("amount_grains", &self.amount_grains)
            .field("fee_grains", &self.fee_grains)
            .field("change_grains", &self.change_grains)
            .field("transaction_id", &self.transaction_id)
            .finish()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashMeltResponse {
    pub quote_id: String,
    pub status: String,
    pub federation_id: String,
    pub amount_grains: u64,
    pub amount_xsl: String,
    pub fee_reserve_grains: u64,
    pub l1_txid: Option<String>,
    pub transaction_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashMintQuoteResponse {
    pub quote_id: String,
    pub address: String,
    pub amount_grains: u64,
    pub amount_xsl: String,
    pub state: String,
    pub required_confirmations: u64,
    pub expiry_unix: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashMintClaimResponse {
    pub federation_id: String,
    pub quote_id: String,
    pub state: String,
    pub minted_grains: u64,
    pub minted_xsl: String,
    pub transaction_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashConsolidateResponse {
    pub federation_id: String,
    pub inputs_merged: usize,
    pub fee_grains: u64,
    pub output_grains: u64,
    pub output_xsl: String,
    pub transaction_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashMigrateResponse {
    pub federation_id: String,
    pub migrated_notes: usize,
    pub migrated_grains: u64,
    pub migrated_xsl: String,
    pub transaction_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashTransactionResponse {
    pub id: String,
    pub store_id: String,
    pub invoice_id: Option<String>,
    pub federation_id: String,
    pub kind: String,
    pub gross_grains: u64,
    pub gross_xsl: String,
    pub fee_grains: u64,
    pub net_grains: u64,
    pub net_xsl: String,
    pub status: String,
    pub request_id: Option<String>,
    pub quote_id: Option<String>,
    pub l1_txid: Option<String>,
    pub memo: Option<String>,
    pub destination: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl From<EcashTransactionRow> for EcashTransactionResponse {
    fn from(r: EcashTransactionRow) -> Self {
        let gross = r.gross_grains.max(0) as u64;
        let fee = r.fee_grains.max(0) as u64;
        let net = r.net_grains.max(0) as u64;
        Self {
            id: r.id,
            store_id: r.store_id,
            invoice_id: r.invoice_id,
            federation_id: r.federation_id,
            kind: r.kind,
            gross_grains: gross,
            gross_xsl: format_grains_as_xsl(gross),
            fee_grains: fee,
            net_grains: net,
            net_xsl: format_grains_as_xsl(net),
            status: r.status,
            request_id: r.request_id,
            quote_id: r.quote_id,
            l1_txid: r.l1_txid,
            memo: r.memo,
            destination: r.destination,
            created_at: r.created_at,
            updated_at: r.updated_at,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EcashTransactionsListResponse {
    pub transactions: Vec<EcashTransactionResponse>,
}
