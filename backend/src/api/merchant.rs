use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::extractors::{MerchantCaller, StoreRole};
use crate::api::AppState;
use crate::auth::crypto::{encrypt_secret, generate_webhook_secret};
use crate::auth::rate_limit::ClientIp;
use crate::auth::scopes::{
    SCOPE_INVOICES_READ, SCOPE_INVOICES_WRITE, SCOPE_STORE_READ, SCOPE_WEBHOOKS_MANAGE,
};
use crate::core::dto::{
    build_invoice_response, InvoiceResponse, StoreResponse, WebhookDeliveryResponse,
    WebhookResponse, WebhookWithSecretResponse,
};
use crate::core::ecash::load_store_ecash_summary;
use crate::core::invoice::{create_invoice, hydrate_invoice_responses, CreateInvoiceInput};
use crate::db::repo;
use crate::error::{AppError, AppResult};
use crate::webhooks::signing::validate_webhook_events;
use crate::webhooks::ssrf::validate_webhook_url_syntax;

pub async fn get_store(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path(store_id): Path<String>,
) -> AppResult<Json<StoreResponse>> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(&state.db, &store_id, SCOPE_STORE_READ, StoreRole::Viewer)
        .await?;

    let store = repo::get_store_by_id(&state.db, &store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let counts = repo::get_address_pool_counts(&state.db, &store_id).await?;
    let network = state.scruple.current_network().await;
    let ecash_summary =
        load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &store_id).await?;
    Ok(Json(StoreResponse::from_row(
        store,
        &counts,
        &ecash_summary,
    )))
}

pub async fn create_store_invoice(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path(store_id): Path<String>,
    Json(input): Json<CreateInvoiceInput>,
) -> AppResult<(StatusCode, Json<InvoiceResponse>)> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(
            &state.db,
            &store_id,
            SCOPE_INVOICES_WRITE,
            StoreRole::Manager,
        )
        .await?;

    let inv = create_invoice(
        &state.db,
        state.scruple.as_ref(),
        &state.event_bus,
        &state.webhooks,
        &state.config.master_key,
        &state.store_locks,
        &state.config.public_url,
        &store_id,
        input,
    )
    .await?;

    Ok((StatusCode::CREATED, Json(inv)))
}

#[derive(Debug, Deserialize)]
pub struct ListInvoicesQuery {
    pub status: Option<String>,
    pub order_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub async fn list_store_invoices(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path(store_id): Path<String>,
    Query(query): Query<ListInvoicesQuery>,
) -> AppResult<Json<Value>> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(&state.db, &store_id, SCOPE_INVOICES_READ, StoreRole::Viewer)
        .await?;

    if let Some(ref st) = query.status {
        if !matches!(
            st.as_str(),
            "new" | "processing" | "settled" | "expired" | "invalid"
        ) {
            return Err(AppError::bad_request(
                "INVALID_STATUS",
                format!("unsupported invoice status filter {st:?}"),
            ));
        }
    }

    let limit = query.limit.unwrap_or(50).clamp(1, 200);
    let offset = query.offset.unwrap_or(0).max(0);
    let (rows, total) = repo::list_invoices_for_store(
        &state.db,
        &store_id,
        query.status.as_deref(),
        query.order_id.as_deref(),
        limit,
        offset,
    )
    .await?;

    let items =
        hydrate_invoice_responses(&state.db, &store_id, rows, &state.config.public_url).await?;

    Ok(Json(json!({
        "items": items,
        "total": total,
        "limit": limit,
        "offset": offset
    })))
}

pub async fn get_store_invoice(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path((store_id, invoice_id)): Path<(String, String)>,
) -> AppResult<Json<InvoiceResponse>> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(&state.db, &store_id, SCOPE_INVOICES_READ, StoreRole::Viewer)
        .await?;

    let row = repo::get_invoice_for_store(&state.db, &store_id, &invoice_id)
        .await?
        .ok_or_else(|| AppError::not_found("INVOICE_NOT_FOUND", "Invoice not found"))?;
    let payments = repo::list_invoice_payments(&state.db, &row.id).await?;
    let ecash_payments = repo::list_invoice_ecash_payments(&state.db, &row.id).await?;
    let enabled_mints = repo::list_enabled_store_ecash_mints(&state.db, &store_id).await?;
    Ok(Json(build_invoice_response(
        &row,
        payments,
        ecash_payments,
        &enabled_mints,
        &state.config.public_url,
    )))
}

// ============================================================================
// Webhooks
// ============================================================================

pub async fn list_webhooks(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path(store_id): Path<String>,
) -> AppResult<Json<Value>> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(
            &state.db,
            &store_id,
            SCOPE_WEBHOOKS_MANAGE,
            StoreRole::Viewer,
        )
        .await?;

    let rows = repo::list_webhooks_for_store(&state.db, &store_id).await?;
    let items: Vec<WebhookResponse> = rows.into_iter().map(WebhookResponse::from).collect();
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
pub struct CreateWebhookInput {
    pub url: String,
    pub events: Vec<String>,
    pub enabled: Option<bool>,
}

pub async fn create_webhook(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path(store_id): Path<String>,
    Json(input): Json<CreateWebhookInput>,
) -> AppResult<(StatusCode, Json<WebhookWithSecretResponse>)> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(
            &state.db,
            &store_id,
            SCOPE_WEBHOOKS_MANAGE,
            StoreRole::Manager,
        )
        .await?;

    let parsed_url = validate_webhook_url_syntax(&input.url, state.config.allow_local_webhooks)
        .map_err(|msg| AppError::bad_request("INVALID_WEBHOOK_URL", msg))?;
    let events = validate_webhook_events(&input.events)
        .map_err(|msg| AppError::bad_request("INVALID_WEBHOOK_EVENTS", msg))?;

    let plaintext_secret = generate_webhook_secret();
    let secret_encrypted =
        encrypt_secret(&state.config.master_key, &plaintext_secret).map_err(AppError::Internal)?;
    let events_json =
        serde_json::to_string(&events).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;

    let row = repo::create_webhook(
        &state.db,
        &store_id,
        parsed_url.as_str(),
        &secret_encrypted,
        &events_json,
        input.enabled.unwrap_or(true),
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(WebhookWithSecretResponse {
            id: row.id,
            store_id: row.store_id,
            url: row.url,
            events,
            enabled: row.enabled != 0,
            created_at: row.created_at,
            updated_at: row.updated_at,
            secret: plaintext_secret,
        }),
    ))
}

#[derive(Debug, Deserialize)]
pub struct UpdateWebhookInput {
    pub url: Option<String>,
    pub events: Option<Vec<String>>,
    pub enabled: Option<bool>,
}

pub async fn update_webhook(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path((store_id, webhook_id)): Path<(String, String)>,
    Json(input): Json<UpdateWebhookInput>,
) -> AppResult<Json<WebhookResponse>> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(
            &state.db,
            &store_id,
            SCOPE_WEBHOOKS_MANAGE,
            StoreRole::Manager,
        )
        .await?;

    let validated_url = match input.url {
        Some(ref raw) => Some(
            validate_webhook_url_syntax(raw, state.config.allow_local_webhooks)
                .map_err(|msg| AppError::bad_request("INVALID_WEBHOOK_URL", msg))?
                .to_string(),
        ),
        None => None,
    };

    let events_json = match input.events {
        Some(ref evs) => {
            let valid = validate_webhook_events(evs)
                .map_err(|msg| AppError::bad_request("INVALID_WEBHOOK_EVENTS", msg))?;
            Some(
                serde_json::to_string(&valid)
                    .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?,
            )
        }
        None => None,
    };

    let row = repo::update_webhook(
        &state.db,
        &store_id,
        &webhook_id,
        validated_url.as_deref(),
        events_json.as_deref(),
        input.enabled,
    )
    .await?;

    Ok(Json(WebhookResponse::from(row)))
}

pub async fn delete_webhook(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path((store_id, webhook_id)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(
            &state.db,
            &store_id,
            SCOPE_WEBHOOKS_MANAGE,
            StoreRole::Manager,
        )
        .await?;

    let deleted = repo::delete_webhook(&state.db, &store_id, &webhook_id).await?;
    if !deleted {
        return Err(AppError::not_found(
            "WEBHOOK_NOT_FOUND",
            "Webhook not found",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn rotate_webhook_secret(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path((store_id, webhook_id)): Path<(String, String)>,
) -> AppResult<Json<WebhookWithSecretResponse>> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(
            &state.db,
            &store_id,
            SCOPE_WEBHOOKS_MANAGE,
            StoreRole::Manager,
        )
        .await?;

    let plaintext_secret = generate_webhook_secret();
    let secret_encrypted =
        encrypt_secret(&state.config.master_key, &plaintext_secret).map_err(AppError::Internal)?;
    let row =
        repo::rotate_webhook_secret(&state.db, &store_id, &webhook_id, &secret_encrypted).await?;
    let events: Vec<String> = serde_json::from_str(&row.events_json).unwrap_or_default();

    Ok(Json(WebhookWithSecretResponse {
        id: row.id,
        store_id: row.store_id,
        url: row.url,
        events,
        enabled: row.enabled != 0,
        created_at: row.created_at,
        updated_at: row.updated_at,
        secret: plaintext_secret,
    }))
}

pub async fn list_webhook_deliveries(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path((store_id, webhook_id)): Path<(String, String)>,
) -> AppResult<Json<Value>> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(
            &state.db,
            &store_id,
            SCOPE_WEBHOOKS_MANAGE,
            StoreRole::Viewer,
        )
        .await?;

    if repo::get_webhook_for_store(&state.db, &store_id, &webhook_id)
        .await?
        .is_none()
    {
        return Err(AppError::not_found(
            "WEBHOOK_NOT_FOUND",
            "Webhook not found",
        ));
    }

    let rows = repo::list_deliveries_for_webhook(&state.db, &store_id, &webhook_id, 100).await?;
    let items: Vec<WebhookDeliveryResponse> = rows
        .into_iter()
        .map(WebhookDeliveryResponse::from)
        .collect();
    Ok(Json(json!({ "items": items })))
}

pub async fn test_webhook(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path((store_id, webhook_id)): Path<(String, String)>,
) -> AppResult<Json<WebhookDeliveryResponse>> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(
            &state.db,
            &store_id,
            SCOPE_WEBHOOKS_MANAGE,
            StoreRole::Manager,
        )
        .await?;

    let delivery = state
        .webhooks
        .send_test_event(&store_id, &webhook_id)
        .await?;
    Ok(Json(WebhookDeliveryResponse::from(delivery)))
}

pub async fn redeliver_webhook(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    caller: MerchantCaller,
    Path((store_id, delivery_id)): Path<(String, String)>,
) -> AppResult<Json<WebhookDeliveryResponse>> {
    state.rate_limiters.api.check(ip)?;
    caller
        .authorize_store(
            &state.db,
            &store_id,
            SCOPE_WEBHOOKS_MANAGE,
            StoreRole::Manager,
        )
        .await?;

    let delivery = state.webhooks.redeliver(&store_id, &delivery_id).await?;
    Ok(Json(WebhookDeliveryResponse::from(delivery)))
}
