use chrono::{Duration, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::auth::crypto::{generate_invoice_id, validate_http_url};
use crate::core::dto::{build_checkout_response, build_invoice_response, InvoiceResponse};
use crate::core::events::CheckoutEventBus;
use crate::core::wallet::{allocate_hot_wallet_invoice, StoreLocks};
use crate::db::repo::{self, InvoiceStateUpdate, NewInvoiceRequest};
use crate::error::{AppError, AppResult};
use crate::traits::ScrupleGateway;
use crate::types::{parse_xsl_to_grains, WalletMode, DUST_FLOOR_GRAINS};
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
}

/// Parse mutually exclusive `amount_grains` / `amount_xsl` and enforce `>= DUST_FLOOR_GRAINS`.
pub fn resolve_invoice_amount(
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

    if grains < DUST_FLOOR_GRAINS {
        return Err(AppError::bad_request(
            "AMOUNT_BELOW_DUST_FLOOR",
            format!(
                "Invoice amount must be at least {DUST_FLOOR_GRAINS} grains (0.00005 XSL)"
            ),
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

    let amount_grains = resolve_invoice_amount(input.amount_grains, input.amount_xsl.as_deref())?;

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
    };

    let row = if store.wallet_mode == WalletMode::HotWallet.as_str() {
        allocate_hot_wallet_invoice(db, scruple, master_key, store_locks, new_req).await?
    } else {
        repo::create_invoice_atomic(db, new_req).await?
    };

    let resp = build_invoice_response(&row, Vec::new(), public_url);
    let network = scruple.current_network().await;
    let checkout_snapshot = build_checkout_response(&row, &store, &[], network);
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
    public_url: &str,
    store_id: &str,
    invoice_id: &str,
    reason: Option<String>,
) -> AppResult<InvoiceResponse> {
    let store = repo::get_store_by_id(db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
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

    let updated = repo::update_invoice_state(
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
        },
    )
    .await?;

    let payments = repo::list_invoice_payments(db, &updated.id).await?;
    let network = scruple.current_network().await;
    let checkout_snapshot = build_checkout_response(&updated, &store, &payments, network);
    event_bus.publish(checkout_snapshot);

    let resp = build_invoice_response(&updated, payments, public_url);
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
