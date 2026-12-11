//! Streamable HTTP Model Context Protocol (MCP 2025-03-26) JSON-RPC 2.0 server at `/mcp`.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::extractors::{authenticate_bearer_api_key, AuthenticatedApiKey};
use crate::api::AppState;
use crate::auth::crypto::{encrypt_secret, generate_webhook_secret};
use crate::auth::rate_limit::ClientIp;
use crate::auth::scopes::{
    has_scope, SCOPE_INVOICES_READ, SCOPE_INVOICES_WRITE, SCOPE_MCP_ACCESS, SCOPE_STORE_READ,
    SCOPE_WEBHOOKS_MANAGE,
};
use crate::core::dto::{
    build_invoice_response, StoreResponse, WebhookDeliveryResponse, WebhookResponse,
    WebhookWithSecretResponse,
};
use crate::core::ecash::load_store_ecash_summary;
use crate::core::invoice::{create_invoice, hydrate_invoice_responses, CreateInvoiceInput};
use crate::db::repo;
use crate::error::{AppError, AppResult};
use crate::types::format_grains_as_xsl;
use crate::webhooks::signing::validate_webhook_events;
use crate::webhooks::ssrf::validate_webhook_url_syntax;

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";

#[derive(Debug, Deserialize)]
struct JsonRpcRequest {
    jsonrpc: String,
    #[serde(default)]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

fn jsonrpc_ok(id: Value, result: Value) -> Response {
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result
        })),
    )
        .into_response()
}

fn jsonrpc_err(id: Value, code: i32, message: impl Into<String>, data: Option<Value>) -> Response {
    let mut err_obj = json!({
        "code": code,
        "message": message.into()
    });
    if let Some(d) = data {
        err_obj["data"] = d;
    }
    (
        StatusCode::OK,
        Json(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": err_obj
        })),
    )
        .into_response()
}

pub async fn handle_mcp_get() -> Response {
    (
        StatusCode::METHOD_NOT_ALLOWED,
        [("Allow", "POST")],
        Json(json!({
            "error": {
                "code": "METHOD_NOT_ALLOWED",
                "message": "ScruplePay MCP uses stateless Streamable HTTP; send JSON-RPC 2.0 requests via POST /mcp"
            }
        })),
    )
        .into_response()
}

pub async fn handle_mcp_post(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    body: Bytes,
) -> AppResult<Response> {
    state.rate_limiters.api.check(ip)?;

    let api_key = authenticate_bearer_api_key(&state.db, &headers).await?;
    if !has_scope(&api_key.scopes, SCOPE_MCP_ACCESS) {
        return Err(AppError::forbidden(
            "INSUFFICIENT_SCOPE",
            "API key is missing required scope \"mcp:access\"",
        ));
    }

    let req: JsonRpcRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(err) => {
            return Ok(jsonrpc_err(
                Value::Null,
                -32700,
                format!("Parse error: {err}"),
                None,
            ));
        }
    };

    if req.jsonrpc != "2.0" {
        return Ok(jsonrpc_err(
            req.id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request: jsonrpc must be \"2.0\"",
            None,
        ));
    }

    // Notifications (no `id`) receive 202 Accepted per MCP Streamable HTTP spec.
    let Some(id) = req.id else {
        return Ok(StatusCode::ACCEPTED.into_response());
    };

    let response = match req.method.as_str() {
        "initialize" => jsonrpc_ok(
            id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": {}
                },
                "serverInfo": {
                    "name": "scruplepay",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        ),
        "ping" => jsonrpc_ok(id, json!({})),
        "tools/list" => jsonrpc_ok(id, json!({ "tools": tool_definitions() })),
        "tools/call" => handle_tool_call(&state, &api_key, id, req.params).await,
        other => jsonrpc_err(id, -32601, format!("Method not found: {other}"), None),
    };

    Ok(response)
}

#[derive(Debug, Deserialize)]
struct ToolCallParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

async fn handle_tool_call(
    state: &AppState,
    api_key: &AuthenticatedApiKey,
    id: Value,
    params: Value,
) -> Response {
    let call: ToolCallParams = match serde_json::from_value(params) {
        Ok(c) => c,
        Err(err) => {
            return jsonrpc_err(id, -32602, format!("Invalid params: {err}"), None);
        }
    };

    let args = if call.arguments.is_null() {
        json!({})
    } else {
        call.arguments
    };

    let result = match call.name.as_str() {
        "get_store_info" => tool_get_store_info(state, api_key).await,
        "create_invoice" => tool_create_invoice(state, api_key, args).await,
        "get_invoice" => tool_get_invoice(state, api_key, args).await,
        "list_invoices" => tool_list_invoices(state, api_key, args).await,
        "get_node_and_wallet_status" => tool_get_node_and_wallet_status(state, api_key).await,
        "list_webhooks" => tool_list_webhooks(state, api_key).await,
        "create_webhook" => tool_create_webhook(state, api_key, args).await,
        "test_webhook" => tool_test_webhook(state, api_key, args).await,
        unknown => {
            return jsonrpc_err(id, -32602, format!("Unknown tool: {unknown}"), None);
        }
    };

    match result {
        Ok(payload) => {
            let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
            jsonrpc_ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "structuredContent": payload,
                    "isError": false
                }),
            )
        }
        Err(AppError::Forbidden { code, message }) => {
            jsonrpc_err(id, -32003, message, Some(json!({ "code": code })))
        }
        Err(err) => jsonrpc_ok(
            id,
            json!({
                "content": [{ "type": "text", "text": err.to_string() }],
                "isError": true
            }),
        ),
    }
}

fn require_tool_scope(api_key: &AuthenticatedApiKey, scope: &str) -> AppResult<()> {
    if !has_scope(&api_key.scopes, scope) {
        return Err(AppError::forbidden(
            "INSUFFICIENT_SCOPE",
            format!("API key is missing required scope {scope:?} for this MCP tool"),
        ));
    }
    Ok(())
}

async fn tool_get_store_info(state: &AppState, api_key: &AuthenticatedApiKey) -> AppResult<Value> {
    require_tool_scope(api_key, SCOPE_STORE_READ)?;
    let store = repo::get_store_by_id(&state.db, &api_key.row.store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let counts = repo::get_address_pool_counts(&state.db, &store.id).await?;
    let network = state.scruple.current_network().await;
    let ecash_summary =
        load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &store.id).await?;
    serde_json::to_value(StoreResponse::from_row(store, &counts, &ecash_summary))
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))
}

async fn tool_create_invoice(
    state: &AppState,
    api_key: &AuthenticatedApiKey,
    args: Value,
) -> AppResult<Value> {
    require_tool_scope(api_key, SCOPE_INVOICES_WRITE)?;
    let input: CreateInvoiceInput = serde_json::from_value(args)
        .map_err(|e| AppError::bad_request("INVALID_PARAMS", format!("invalid arguments: {e}")))?;
    let inv = create_invoice(
        &state.db,
        state.scruple.as_ref(),
        &state.event_bus,
        &state.webhooks,
        &state.config.master_key,
        &state.store_locks,
        &state.config.public_url,
        &api_key.row.store_id,
        input,
    )
    .await?;
    serde_json::to_value(inv).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))
}

#[derive(Debug, Deserialize)]
struct GetInvoiceArgs {
    invoice_id: String,
}

async fn tool_get_invoice(
    state: &AppState,
    api_key: &AuthenticatedApiKey,
    args: Value,
) -> AppResult<Value> {
    require_tool_scope(api_key, SCOPE_INVOICES_READ)?;
    let parsed: GetInvoiceArgs = serde_json::from_value(args)
        .map_err(|e| AppError::bad_request("INVALID_PARAMS", format!("invalid arguments: {e}")))?;
    let row = repo::get_invoice_for_store(&state.db, &api_key.row.store_id, &parsed.invoice_id)
        .await?
        .ok_or_else(|| AppError::not_found("INVOICE_NOT_FOUND", "Invoice not found"))?;
    let payments = repo::list_invoice_payments(&state.db, &row.id).await?;
    let ecash_payments = repo::list_invoice_ecash_payments(&state.db, &row.id).await?;
    let enabled_mints = repo::list_enabled_store_ecash_mints(&state.db, &row.store_id).await?;
    let resp = build_invoice_response(
        &row,
        payments,
        ecash_payments,
        &enabled_mints,
        &state.config.public_url,
    );
    serde_json::to_value(resp).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))
}

#[derive(Debug, Default, Deserialize)]
struct ListInvoicesArgs {
    status: Option<String>,
    order_id: Option<String>,
    limit: Option<i64>,
}

async fn tool_list_invoices(
    state: &AppState,
    api_key: &AuthenticatedApiKey,
    args: Value,
) -> AppResult<Value> {
    require_tool_scope(api_key, SCOPE_INVOICES_READ)?;
    let parsed: ListInvoicesArgs = serde_json::from_value(args)
        .map_err(|e| AppError::bad_request("INVALID_PARAMS", format!("invalid arguments: {e}")))?;
    let limit = parsed.limit.unwrap_or(20).clamp(1, 100);
    let (rows, total) = repo::list_invoices_for_store(
        &state.db,
        &api_key.row.store_id,
        parsed.status.as_deref(),
        parsed.order_id.as_deref(),
        limit,
        0,
    )
    .await?;
    let items = hydrate_invoice_responses(
        &state.db,
        &api_key.row.store_id,
        rows,
        &state.config.public_url,
    )
    .await?;
    Ok(json!({
        "items": items,
        "total": total
    }))
}

async fn tool_get_node_and_wallet_status(
    state: &AppState,
    api_key: &AuthenticatedApiKey,
) -> AppResult<Value> {
    require_tool_scope(api_key, SCOPE_STORE_READ)?;
    let node = state.scruple.get_node_status().await;
    let store = repo::get_store_by_id(&state.db, &api_key.row.store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let counts = repo::get_address_pool_counts(&state.db, &store.id).await?;
    let hot_wallet = repo::get_store_hot_wallet(&state.db, &store.id).await?;
    let hot_wallet_address_count = if hot_wallet.is_some() {
        repo::count_hot_wallet_addresses(&state.db, &store.id).await?
    } else {
        0
    };
    let low_pool_warning =
        store.wallet_mode == "address_pool" && counts.available <= store.low_pool_threshold;
    let network = state.scruple.current_network().await;
    let ecash_summary =
        load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &store.id).await?;
    let mints = repo::list_store_ecash_mints(&state.db, &store.id).await?;
    let mint_summaries: Vec<Value> = mints
        .iter()
        .map(|m| {
            json!({
                "federation_id": m.federation_id,
                "name": m.name,
                "enabled": m.enabled != 0,
                "is_primary": m.is_primary != 0,
                "status": m.status,
                "swap_fee_grains": m.swap_fee_grains,
                "reserves_healthy": m.reserves_healthy.map(|v| v != 0)
            })
        })
        .collect();
    Ok(json!({
        "node": node,
        "wallet": {
            "wallet_mode": store.wallet_mode,
            "static_address": store.static_address,
            "static_addr_version": store.static_addr_version,
            "low_pool_threshold": store.low_pool_threshold,
            "low_pool_warning": low_pool_warning,
            "available_addresses": counts.available,
            "assigned_addresses": counts.assigned,
            "retired_addresses": counts.retired,
            "hot_wallet_initialized": hot_wallet.is_some(),
            "hot_wallet_backed_up": hot_wallet.as_ref().map(|w| w.mnemonic_backed_up != 0).unwrap_or(false),
            "hot_wallet_address_count": hot_wallet_address_count
        },
        "ecash": {
            "enabled": store.ecash_enabled != 0,
            "default_payment_method": store.default_payment_method,
            "ready": store.ecash_enabled != 0 && ecash_summary.enabled_mint_count > 0,
            "mint_count": ecash_summary.mint_count,
            "balance_grains": ecash_summary.balance_grains,
            "balance_xsl": format_grains_as_xsl(ecash_summary.balance_grains),
            "mints": mint_summaries
        }
    }))
}

async fn tool_list_webhooks(state: &AppState, api_key: &AuthenticatedApiKey) -> AppResult<Value> {
    require_tool_scope(api_key, SCOPE_WEBHOOKS_MANAGE)?;
    let rows = repo::list_webhooks_for_store(&state.db, &api_key.row.store_id).await?;
    let mut items = Vec::with_capacity(rows.len());
    for wh in rows {
        let recent =
            repo::list_deliveries_for_webhook(&state.db, &api_key.row.store_id, &wh.id, 5).await?;
        let deliveries: Vec<WebhookDeliveryResponse> = recent
            .into_iter()
            .map(WebhookDeliveryResponse::from)
            .collect();
        let dto = WebhookResponse::from(wh);
        items.push(json!({
            "webhook": dto,
            "recent_deliveries": deliveries
        }));
    }
    Ok(json!({ "items": items }))
}

#[derive(Debug, Deserialize)]
struct CreateWebhookArgs {
    url: String,
    events: Vec<String>,
}

async fn tool_create_webhook(
    state: &AppState,
    api_key: &AuthenticatedApiKey,
    args: Value,
) -> AppResult<Value> {
    require_tool_scope(api_key, SCOPE_WEBHOOKS_MANAGE)?;
    let parsed: CreateWebhookArgs = serde_json::from_value(args)
        .map_err(|e| AppError::bad_request("INVALID_PARAMS", format!("invalid arguments: {e}")))?;
    let url = validate_webhook_url_syntax(&parsed.url, state.config.allow_local_webhooks)
        .map_err(|e| AppError::bad_request("INVALID_WEBHOOK_URL", e))?;
    let events = validate_webhook_events(&parsed.events)
        .map_err(|e| AppError::bad_request("INVALID_WEBHOOK_EVENTS", e))?;

    let plaintext_secret = generate_webhook_secret();
    let secret_encrypted =
        encrypt_secret(&state.config.master_key, &plaintext_secret).map_err(AppError::Internal)?;
    let events_json =
        serde_json::to_string(&events).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let row = repo::create_webhook(
        &state.db,
        &api_key.row.store_id,
        url.as_str(),
        &secret_encrypted,
        &events_json,
        true,
    )
    .await?;

    let resp = WebhookWithSecretResponse {
        id: row.id,
        store_id: row.store_id,
        url: row.url,
        events,
        enabled: row.enabled != 0,
        created_at: row.created_at,
        updated_at: row.updated_at,
        secret: plaintext_secret,
    };
    serde_json::to_value(resp).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))
}

#[derive(Debug, Deserialize)]
struct TestWebhookArgs {
    webhook_id: String,
}

async fn tool_test_webhook(
    state: &AppState,
    api_key: &AuthenticatedApiKey,
    args: Value,
) -> AppResult<Value> {
    require_tool_scope(api_key, SCOPE_WEBHOOKS_MANAGE)?;
    let parsed: TestWebhookArgs = serde_json::from_value(args)
        .map_err(|e| AppError::bad_request("INVALID_PARAMS", format!("invalid arguments: {e}")))?;
    let delivery = state
        .webhooks
        .send_test_event(&api_key.row.store_id, &parsed.webhook_id)
        .await?;
    serde_json::to_value(WebhookDeliveryResponse::from(delivery))
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "get_store_info",
            "description": "Retrieve store metadata, payment methods (ecash default + on-chain), ecash readiness, address pool availability, and checkout defaults.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "create_invoice",
            "description": "Create a new Scruple (XSL) checkout invoice (SIP-0002 ecash default with optional on-chain rail). Provide either amount_xsl (decimal string, e.g. '1.5') or amount_grains (>= 2 for ecash, >= 5000 for on-chain).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "amount_xsl": { "type": "string", "description": "Decimal XSL amount (up to 8 decimals)" },
                    "amount_grains": { "type": "integer", "minimum": 2, "description": "Atomic grains (1 XSL = 100,000,000 grains)" },
                    "order_id": { "type": "string" },
                    "description": { "type": "string" },
                    "expiry_secs": { "type": "integer", "minimum": 60, "maximum": 86400 },
                    "redirect_url": { "type": "string" },
                    "payment_methods": {
                        "type": "array",
                        "items": { "type": "string", "enum": ["ecash", "onchain"] }
                    },
                    "default_payment_method": { "type": "string", "enum": ["ecash", "onchain"] }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "get_invoice",
            "description": "Get full invoice details, payment status, confirmations, and matched Scruple transactions.",
            "inputSchema": {
                "type": "object",
                "required": ["invoice_id"],
                "properties": {
                    "invoice_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "list_invoices",
            "description": "List store invoices with optional status, order_id, and limit filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "status": { "type": "string", "enum": ["new", "processing", "settled", "expired", "invalid"] },
                    "order_id": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "get_node_and_wallet_status",
            "description": "Get live Scruple node sync/height/network/txindex/dsproof status, store on-chain wallet status, and read-only SIP-0002 ecash mint/balance summary.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "list_webhooks",
            "description": "List configured store webhook endpoints along with their recent delivery attempts.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "create_webhook",
            "description": "Register a new HMAC-SHA256 signed webhook endpoint and return its signing secret once.",
            "inputSchema": {
                "type": "object",
                "required": ["url", "events"],
                "properties": {
                    "url": { "type": "string" },
                    "events": {
                        "type": "array",
                        "items": {
                            "type": "string",
                            "enum": ["invoice.created", "invoice.processing", "invoice.settled", "invoice.expired", "invoice.invalid", "webhook.test"]
                        }
                    }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "test_webhook",
            "description": "Send a signed webhook.test delivery immediately and return the delivery result.",
            "inputSchema": {
                "type": "object",
                "required": ["webhook_id"],
                "properties": {
                    "webhook_id": { "type": "string" }
                },
                "additionalProperties": false
            }
        }
    ])
}
