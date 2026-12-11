use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::auth::crypto::{generate_invoice_id, validate_http_url};
use crate::core::dto::{build_checkout_response, build_invoice_response, InvoiceResponse};
use crate::core::events::CheckoutEventBus;
use crate::core::wallet::{allocate_hot_wallet_invoice, InvoiceLocks, StoreLocks};
use crate::db::models::InvoiceRow;
use crate::db::repo::{self, InvoiceStateUpdate, NewInvoiceRequest};
use crate::error::{AppError, AppResult};
use crate::traits::ScrupleGateway;
use crate::types::{
    parse_xsl_to_grains, PaymentMethod, WalletMode, DUST_FLOOR_GRAINS, MIN_ECASH_AMOUNT_GRAINS,
};
use crate::webhooks::dispatcher::WebhookDispatcher;
use crate::webhooks::signing::{EVENT_INVOICE_CREATED, EVENT_INVOICE_INVALID};

#[derive(Debug, Deserialize)]
pub struct CreateInvoiceInput {
    pub amount_grains: Option<u64>,
    pub amount_xsl: Option<String>,
    pub order_id: Option<String>,
    pub description: Option<String>,
    pub expiry_secs: Option<i64>,
    pub redirect_url: Option<String>,
    pub metadata: Option<Value>,
    pub payment_methods: Option<Vec<PaymentMethod>>,
    pub default_payment_method: Option<PaymentMethod>,
}

/// Parse mutually exclusive `amount_grains` / `amount_xsl` without dust-floor enforcement yet
/// (minimum depends on whether ecash or on-chain is selected).
pub fn parse_invoice_amount_raw(
    amount_grains: Option<u64>,
    amount_xsl: Option<&str>,
) -> AppResult<u64> {
    let grains = match (amount_grains, amount_xsl) {
        (Some(_), Some(_)) => {
            return Err(AppError::bad_request(
                "AMBIGUOUS_AMOUNT",
                "Provide either amount_grains or amount_xsl, not both",
            ));
        }
        (None, None) => {
            return Err(AppError::bad_request(
                "MISSING_AMOUNT",
                "Either amount_grains or amount_xsl is required",
            ));
        }
        (Some(g), None) => g,
        (None, Some(xsl_str)) => parse_xsl_to_grains(xsl_str)
            .map_err(|msg| AppError::bad_request("INVALID_AMOUNT", msg))?,
    };

    if grains == 0 {
        return Err(AppError::bad_request(
            "AMOUNT_BELOW_DUST_FLOOR",
            "Invoice amount must be greater than zero",
        ));
    }
    if grains > i64::MAX as u64 {
        return Err(AppError::bad_request(
            "AMOUNT_TOO_LARGE",
            "Invoice amount exceeds maximum supported integer grains",
        ));
    }

    Ok(grains)
}

/// Hydrate a list of `InvoiceRow`s with on-chain payments, ecash payments, and enabled store mints.
pub async fn hydrate_invoice_responses(
    db: &SqlitePool,
    store_id: &str,
    rows: Vec<InvoiceRow>,
    public_url: &str,
) -> AppResult<Vec<InvoiceResponse>> {
    let enabled_mints = repo::list_enabled_store_ecash_mints(db, store_id).await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let payments = repo::list_invoice_payments(db, &row.id).await?;
        let ecash_payments = repo::list_invoice_ecash_payments(db, &row.id).await?;
        items.push(build_invoice_response(
            &row,
            payments,
            ecash_payments,
            &enabled_mints,
            public_url,
        ));
    }
    Ok(items)
}

async fn is_onchain_ready(db: &SqlitePool, store: &crate::db::models::StoreRow) -> AppResult<bool> {
    match store.wallet_mode.parse().unwrap_or(WalletMode::AddressPool) {
        WalletMode::AddressPool => {
            let counts = repo::get_address_pool_counts(db, &store.id).await?;
            Ok(counts.available > 0)
        }
        WalletMode::StaticAddress => Ok(store.static_address.is_some()),
        WalletMode::HotWallet => Ok(repo::get_store_hot_wallet(db, &store.id).await?.is_some()),
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn create_invoice(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    event_bus: &CheckoutEventBus,
    webhooks: &WebhookDispatcher,
    master_key: &[u8; 32],
    store_locks: &StoreLocks,
    public_url: &str,
    store_id: &str,
    input: CreateInvoiceInput,
) -> AppResult<InvoiceResponse> {
    let store = repo::get_store_by_id(db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;

    let amount_grains = parse_invoice_amount_raw(input.amount_grains, input.amount_xsl.as_deref())?;

    let expiry_secs = input.expiry_secs.unwrap_or(store.default_expiry_secs);
    if !(60..=86_400).contains(&expiry_secs) {
        return Err(AppError::bad_request(
            "INVALID_EXPIRY",
            "expiry_secs must be between 60 and 86400 seconds",
        ));
    }

    let redirect_url = match input.redirect_url {
        Some(ref raw) if !raw.trim().is_empty() => {
            Some(validate_http_url(raw).map_err(|e| AppError::bad_request("INVALID_URL", e))?)
        }
        Some(_) => None,
        None => store.default_redirect_url.clone(),
    };

    let metadata_json = match input.metadata {
        Some(v) => {
            if !v.is_object() {
                return Err(AppError::bad_request(
                    "INVALID_METADATA",
                    "metadata must be a JSON object",
                ));
            }
            let serialized = serde_json::to_string(&v)
                .map_err(|e| AppError::bad_request("INVALID_METADATA", e.to_string()))?;
            if serialized.len() > 16_384 {
                return Err(AppError::bad_request(
                    "METADATA_TOO_LARGE",
                    "metadata exceeds 16 KiB limit",
                ));
            }
            serialized
        }
        None => "{}".to_string(),
    };

    let order_id = input
        .order_id
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(ref oid) = order_id {
        if oid.len() > 256 {
            return Err(AppError::bad_request(
                "INVALID_ORDER_ID",
                "order_id exceeds 256 characters",
            ));
        }
    }

    let description = input
        .description
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(ref desc) = description {
        if desc.len() > 1024 {
            return Err(AppError::bad_request(
                "INVALID_DESCRIPTION",
                "description exceeds 1024 characters",
            ));
        }
    }

    // Determine payment rail readiness and effective enabled methods.
    let store_ecash_enabled = store.ecash_enabled != 0;
    let store_onchain_enabled = store.onchain_enabled != 0;
    let enabled_mints = repo::list_enabled_store_ecash_mints(db, &store.id).await?;
    let ecash_ready = store_ecash_enabled && !enabled_mints.is_empty();
    let onchain_ready = store_onchain_enabled && is_onchain_ready(db, &store).await?;

    let (use_ecash, use_onchain) = if let Some(ref methods) = input.payment_methods {
        if methods.is_empty() {
            return Err(AppError::bad_request(
                "INVALID_PAYMENT_METHODS",
                "payment_methods must specify at least one payment method",
            ));
        }
        let want_ecash = methods.contains(&PaymentMethod::Ecash);
        let want_onchain = methods.contains(&PaymentMethod::Onchain);

        if want_ecash && !ecash_ready {
            return Err(AppError::bad_request(
                "ECASH_NOT_ENABLED",
                "Ecash is not enabled or no enabled mint is connected for this store",
            ));
        }
        if want_onchain && !store_onchain_enabled {
            return Err(AppError::bad_request(
                "ONCHAIN_NOT_ENABLED",
                "On-chain payments are disabled for this store",
            ));
        }

        if amount_grains < DUST_FLOOR_GRAINS {
            if !want_ecash {
                return Err(AppError::bad_request(
                    "AMOUNT_BELOW_DUST_FLOOR",
                    format!(
                        "On-chain invoice amount must be at least {DUST_FLOOR_GRAINS} grains (0.00005 XSL)"
                    ),
                ));
            }
            (true, false)
        } else {
            (want_ecash, want_onchain)
        }
    } else if ecash_ready {
        // Ecash is ready: support ecash-only for micro-amounts or stores without an on-chain wallet,
        // and dual-rail when both ecash & on-chain are ready and amount >= dust floor.
        let allow_onchain = onchain_ready && amount_grains >= DUST_FLOOR_GRAINS;
        (true, allow_onchain)
    } else if store_onchain_enabled {
        // Backward-compatible fallback for on-chain-only stores (no mint connected yet).
        if amount_grains < DUST_FLOOR_GRAINS {
            return Err(AppError::bad_request(
                "AMOUNT_BELOW_DUST_FLOOR",
                format!("Invoice amount must be at least {DUST_FLOOR_GRAINS} grains (0.00005 XSL)"),
            ));
        }
        (false, true)
    } else {
        return Err(AppError::bad_request(
            "NO_PAYMENT_METHODS_READY",
            "No payment method is enabled and ready; connect an ecash mint or configure an on-chain wallet",
        ));
    };

    if use_ecash {
        let min_swap_fee = enabled_mints
            .iter()
            .map(|m| m.swap_fee_grains.max(0) as u64)
            .min()
            .unwrap_or(1);
        let min_ecash = MIN_ECASH_AMOUNT_GRAINS.max(min_swap_fee.saturating_add(1));
        if amount_grains < min_ecash {
            return Err(AppError::bad_request(
                "AMOUNT_BELOW_DUST_FLOOR",
                format!(
                    "Ecash invoice amount must be at least {min_ecash} grains (strictly greater than swap fee)"
                ),
            ));
        }
    }

    if use_onchain && amount_grains < DUST_FLOOR_GRAINS {
        return Err(AppError::bad_request(
            "AMOUNT_BELOW_DUST_FLOOR",
            format!("Invoice amount must be at least {DUST_FLOOR_GRAINS} grains (0.00005 XSL)"),
        ));
    }

    let default_payment_method = match (use_ecash, use_onchain) {
        (true, true) => input
            .default_payment_method
            .map(|m| m.as_str().to_string())
            .unwrap_or_else(|| store.default_payment_method.clone()),
        (true, false) => PaymentMethod::Ecash.as_str().to_string(),
        (false, true) => PaymentMethod::Onchain.as_str().to_string(),
        (false, false) => {
            return Err(AppError::bad_request(
                "NO_PAYMENT_METHODS_READY",
                "No payment method available for this invoice",
            ));
        }
    };

    let invoice_id = generate_invoice_id();
    let expires_at = repo::format_rfc3339(Utc::now() + Duration::seconds(expiry_secs));

    let new_req = NewInvoiceRequest {
        id: invoice_id,
        store_id: store.id.clone(),
        order_id,
        description,
        amount_grains,
        required_confirmations: store.required_confirmations,
        metadata_json,
        redirect_url,
        expires_at,
        default_payment_method,
        ecash_enabled: use_ecash,
        onchain_enabled: use_onchain,
    };

    let row = if !use_onchain {
        repo::create_ecash_only_invoice_atomic(db, new_req).await?
    } else if store.wallet_mode == WalletMode::HotWallet.as_str() {
        allocate_hot_wallet_invoice(db, scruple, master_key, store_locks, new_req).await?
    } else {
        repo::create_invoice_atomic(db, new_req).await?
    };

    let resp = build_invoice_response(&row, Vec::new(), Vec::new(), &enabled_mints, public_url);
    let network = scruple.current_network().await;
    let checkout_snapshot =
        build_checkout_response(&row, &store, &[], &[], &enabled_mints, network);
    event_bus.publish(checkout_snapshot);

    if let Err(err) = webhooks
        .enqueue_event(
            &store.id,
            Some(&row.id),
            EVENT_INVOICE_CREATED,
            json!({ "invoice": resp }),
        )
        .await
    {
        tracing::warn!(invoice_id = %row.id, error = %err, "failed to enqueue invoice.created webhook");
    }

    Ok(resp)
}

#[allow(clippy::too_many_arguments)]
pub async fn invalidate_invoice(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    event_bus: &CheckoutEventBus,
    webhooks: &WebhookDispatcher,
    invoice_locks: &InvoiceLocks,
    public_url: &str,
    store_id: &str,
    invoice_id: &str,
    reason: Option<String>,
) -> AppResult<InvoiceResponse> {
    let store = repo::get_store_by_id(db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    // Verify existence before acquiring per-invoice lock.
    if repo::get_invoice_for_store(db, store_id, invoice_id)
        .await?
        .is_none()
    {
        return Err(AppError::not_found(
            "INVOICE_NOT_FOUND",
            "Invoice not found",
        ));
    }

    let _inv_guard = invoice_locks.lock_invoice(invoice_id).await;
    let invoice = repo::get_invoice_for_store(db, store_id, invoice_id)
        .await?
        .ok_or_else(|| AppError::not_found("INVOICE_NOT_FOUND", "Invoice not found"))?;

    if invoice.status == "settled" {
        return Err(AppError::conflict(
            "INVOICE_ALREADY_SETTLED",
            "A settled invoice cannot be marked invalid",
        ));
    }

    let status_reason = reason
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "manually_invalidated".to_string());

    let Some(updated) = repo::update_invoice_state(
        db,
        &invoice.id,
        InvoiceStateUpdate {
            received_grains: invoice.received_grains,
            confirmed_grains: invoice.confirmed_grains,
            status: "invalid",
            status_reason: Some(&status_reason),
            double_spend_detected: invoice.double_spend_detected != 0,
            paid_at: invoice.paid_at.as_deref(),
            settled_at: invoice.settled_at.as_deref(),
            paid_method: None,
        },
    )
    .await?
    else {
        return Err(AppError::conflict(
            "INVOICE_ALREADY_SETTLED",
            "A settled invoice cannot be marked invalid",
        ));
    };

    let payments = repo::list_invoice_payments(db, &updated.id).await?;
    let ecash_payments = repo::list_invoice_ecash_payments(db, &updated.id).await?;
    let enabled_mints = repo::list_enabled_store_ecash_mints(db, &store.id).await?;
    let network = scruple.current_network().await;
    let checkout_snapshot = build_checkout_response(
        &updated,
        &store,
        &payments,
        &ecash_payments,
        &enabled_mints,
        network,
    );
    event_bus.publish(checkout_snapshot);

    let resp = build_invoice_response(
        &updated,
        payments,
        ecash_payments,
        &enabled_mints,
        public_url,
    );
    if invoice.status != "invalid" {
        if let Err(err) = webhooks
            .enqueue_event(
                &store.id,
                Some(&updated.id),
                EVENT_INVOICE_INVALID,
                json!({ "invoice": resp }),
            )
            .await
        {
            tracing::warn!(invoice_id = %updated.id, error = %err, "failed to enqueue invoice.invalid webhook");
        }
    }

    Ok(resp)
}
