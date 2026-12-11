use std::convert::Infallible;
use std::fmt;
use std::time::Duration;

use axum::extract::{Path, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::Html;
use axum::Json;
use futures_util::stream::{self, Stream};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::wrappers::BroadcastStream;

use crate::api::AppState;
use crate::auth::rate_limit::ClientIp;
use crate::core::dto::{build_checkout_response, CheckoutResponse, PayInvoiceWithEcashResponse};
use crate::core::ecash::pay_invoice_with_ecash;
use crate::db::repo;
use crate::error::{AppError, AppResult};

pub async fn healthz() -> Json<Value> {
    Json(json!({ "status": "ok" }))
}

pub async fn v1_health(State(state): State<AppState>) -> Json<Value> {
    let node = state.scruple.get_node_status().await;
    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "node": {
            "connected": node.connected,
            "synced": node.synced,
            "network": node.network,
            "height": node.height,
            "header_height": node.header_height,
            "txindex": node.txindex
        }
    }))
}

async fn load_checkout_snapshot(state: &AppState, invoice_id: &str) -> AppResult<CheckoutResponse> {
    let invoice = repo::get_invoice_by_id(&state.db, invoice_id)
        .await?
        .ok_or_else(|| AppError::not_found("INVOICE_NOT_FOUND", "Invoice not found"))?;
    let store = repo::get_store_by_id(&state.db, &invoice.store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let payments = repo::list_invoice_payments(&state.db, &invoice.id).await?;
    let ecash_payments = repo::list_invoice_ecash_payments(&state.db, &invoice.id).await?;
    let enabled_mints = repo::list_enabled_store_ecash_mints(&state.db, &store.id).await?;
    let network = state.scruple.current_network().await;
    Ok(build_checkout_response(
        &invoice,
        &store,
        &payments,
        &ecash_payments,
        &enabled_mints,
        network,
    ))
}

#[derive(Deserialize)]
pub struct PayCheckoutEcashRequest {
    pub token: String,
}

impl fmt::Debug for PayCheckoutEcashRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PayCheckoutEcashRequest")
            .field("token", &"[REDACTED]")
            .finish()
    }
}

pub async fn pay_checkout_ecash(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Path(invoice_id): Path<String>,
    Json(req): Json<PayCheckoutEcashRequest>,
) -> AppResult<Json<PayInvoiceWithEcashResponse>> {
    state.rate_limiters.checkout_ecash.check(ip)?;
    let resp = pay_invoice_with_ecash(
        &state.db,
        state.scruple.as_ref(),
        state.ecash.as_ref(),
        &state.event_bus,
        &state.webhooks,
        &state.invoice_locks,
        &state.config.public_url,
        &invoice_id,
        &req.token,
    )
    .await?;
    Ok(Json(resp))
}

pub async fn get_checkout(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Path(invoice_id): Path<String>,
) -> AppResult<Json<CheckoutResponse>> {
    state.rate_limiters.checkout.check(ip)?;
    let snapshot = load_checkout_snapshot(&state, &invoice_id).await?;
    Ok(Json(snapshot))
}

pub async fn checkout_events_sse(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    Path(invoice_id): Path<String>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    state.rate_limiters.checkout.check(ip)?;

    // Subscribe BEFORE loading snapshot so no state update is missed between DB read and stream start.
    let rx = state.event_bus.subscribe();
    let initial = load_checkout_snapshot(&state, &invoice_id).await?;
    let initial_json = serde_json::to_string(&initial).unwrap_or_else(|_| "{}".to_string());

    let initial_stream = stream::once(async move {
        Ok::<Event, Infallible>(Event::default().event("invoice").data(initial_json))
    });

    let target_id = invoice_id;
    let live_stream = BroadcastStream::new(rx).filter_map(move |msg| {
        let target_id = target_id.clone();
        async move {
            match msg {
                Ok(evt) if evt.invoice_id == target_id => {
                    let data = serde_json::to_string(&evt.snapshot).ok()?;
                    Some(Ok::<Event, Infallible>(
                        Event::default().event("invoice").data(data),
                    ))
                }
                _ => None,
            }
        }
    });

    let combined = initial_stream.chain(live_stream);

    Ok(Sse::new(combined).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    ))
}

pub async fn openapi_json(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "openapi": "3.1.0",
        "info": {
            "title": "ScruplePay API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Self-hosted checkout and payment processing API for Scruple (XSL / ℈). Supports SIP-0002 post-quantum eCash as the default instant-settlement payment method alongside on-chain XSL (watch-only address pools, static/multisig addresses, and optional per-store SQIsign HD hot wallets). Fund sending/melting is restricted to Admin Owner sessions with mandatory TOTP 2FA and is never exposed over Merchant API keys or MCP."
        },
        "servers": [
            { "url": state.config.public_url }
        ],
        "components": {
            "securitySchemes": {
                "BearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "description": "Store-scoped API key (sp_...)"
                },
                "SessionCookie": {
                    "type": "apiKey",
                    "in": "cookie",
                    "name": "scruplepay_session"
                }
            },
            "schemas": {
                "ErrorResponse": {
                    "type": "object",
                    "required": ["error"],
                    "properties": {
                        "error": {
                            "type": "object",
                            "required": ["code", "message"],
                            "properties": {
                                "code": { "type": "string" },
                                "message": { "type": "string" }
                            }
                        }
                    }
                },
                "CreateInvoiceRequest": {
                    "type": "object",
                    "properties": {
                        "amount_xsl": { "type": "string", "description": "Decimal XSL amount (up to 8 decimals, e.g. '1.5'). Mutually exclusive with amount_grains." },
                        "amount_grains": { "type": "integer", "minimum": 2, "description": "Atomic grains (1 XSL = 100,000,000 grains; min 2 for ecash-only, min 5,000 for on-chain). Mutually exclusive with amount_xsl." },
                        "order_id": { "type": "string" },
                        "description": { "type": "string" },
                        "expiry_secs": { "type": "integer", "minimum": 60, "maximum": 86400 },
                        "redirect_url": { "type": "string", "format": "uri" },
                        "payment_methods": {
                            "type": "array",
                            "items": { "type": "string", "enum": ["ecash", "onchain"] },
                            "description": "Optional payment method override; defaults to the store's enabled rails (ecash default)."
                        },
                        "default_payment_method": { "type": "string", "enum": ["ecash", "onchain"] },
                        "metadata": { "type": "object" }
                    }
                },
                "InvoiceResponse": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string" },
                        "store_id": { "type": "string" },
                        "order_id": { "type": ["string", "null"] },
                        "description": { "type": ["string", "null"] },
                        "amount_grains": { "type": "integer" },
                        "amount_xsl": { "type": "string" },
                        "received_grains": { "type": "integer" },
                        "received_xsl": { "type": "string" },
                        "confirmed_grains": { "type": "integer" },
                        "confirmed_xsl": { "type": "string" },
                        "remaining_grains": { "type": "integer" },
                        "remaining_xsl": { "type": "string" },
                        "payment_address": { "type": ["string", "null"] },
                        "payment_addr_hash": { "type": ["string", "null"] },
                        "payment_addr_version": { "type": ["integer", "null"] },
                        "payment_uri": { "type": ["string", "null"] },
                        "default_payment_method": { "type": "string", "enum": ["ecash", "onchain"] },
                        "ecash_enabled": { "type": "boolean" },
                        "onchain_enabled": { "type": "boolean" },
                        "paid_method": { "type": ["string", "null"], "enum": ["ecash", "onchain", null] },
                        "ecash": { "type": ["object", "null"] },
                        "metadata": { "type": "object" },
                        "checkout_url": { "type": "string" },
                        "confirmations": { "type": "integer" },
                        "required_confirmations": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": 12,
                            "default": 0,
                            "description": "Minimum confirmations required to settle (default 0 for instant 0-conf settlement backed by FSS-RBF and double-spend proofs; automatically raised to >=1 if a double-spend proof is detected)."
                        },
                        "status": { "type": "string", "enum": ["new", "processing", "settled", "expired", "invalid"] },
                        "status_reason": { "type": ["string", "null"] },
                        "double_spend_detected": { "type": "boolean" },
                        "overpaid": { "type": "boolean" },
                        "redirect_url": { "type": ["string", "null"] },
                        "expires_at": { "type": "string", "format": "date-time" },
                        "paid_at": { "type": ["string", "null"], "format": "date-time" },
                        "settled_at": { "type": ["string", "null"], "format": "date-time" },
                        "created_at": { "type": "string", "format": "date-time" },
                        "updated_at": { "type": "string", "format": "date-time" },
                        "payments": { "type": "array", "items": { "type": "object" } }
                    }
                }
            }
        },
        "paths": {
            "/healthz": {
                "get": { "summary": "Liveness check", "responses": { "200": { "description": "OK" } } }
            },
            "/api/v1/health": {
                "get": { "summary": "Server and Scruple node health", "responses": { "200": { "description": "Health status" } } }
            },
            "/api/v1/checkout/{invoice_id}": {
                "get": {
                    "summary": "Public hosted checkout payload (ecash + on-chain details)",
                    "parameters": [{ "name": "invoice_id", "in": "path", "required": true, "schema": { "type": "string" } }],
                    "responses": { "200": { "description": "Checkout invoice details" }, "404": { "description": "Not found" } }
                }
            },
            "/api/v1/checkout/{invoice_id}/ecash": {
                "post": {
                    "summary": "Submit a SIP-0002 scashA... bearer token to settle an invoice instantly",
                    "parameters": [{ "name": "invoice_id", "in": "path", "required": true, "schema": { "type": "string" } }],
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "required": ["token"],
                                    "properties": { "token": { "type": "string" } }
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": { "description": "Invoice settled instantly via ecash with receipt" },
                        "400": { "description": "Invalid token, untrusted mint, locked token, or underpayment" },
                        "409": { "description": "Token already spent/pending, invoice expired/not payable, or ECASH_CONFLICT_AFTER_SWAP" }
                    }
                }
            },
            "/api/v1/checkout/{invoice_id}/events": {
                "get": {
                    "summary": "Real-time Server-Sent Events (SSE) checkout updates",
                    "parameters": [{ "name": "invoice_id", "in": "path", "required": true, "schema": { "type": "string" } }],
                    "responses": { "200": { "description": "text/event-stream" } }
                }
            },
            "/api/v1/stores/{store_id}": {
                "get": {
                    "summary": "Get store metadata and wallet mode summary (address_pool, static_address, or hot_wallet)",
                    "security": [{ "BearerAuth": [] }],
                    "parameters": [{ "name": "store_id", "in": "path", "required": true, "schema": { "type": "string" } }],
                    "responses": { "200": { "description": "Store metadata" } }
                }
            },
            "/api/v1/stores/{store_id}/invoices": {
                "get": {
                    "summary": "List invoices for a store",
                    "security": [{ "BearerAuth": [] }],
                    "parameters": [
                        { "name": "store_id", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "status", "in": "query", "schema": { "type": "string" } },
                        { "name": "order_id", "in": "query", "schema": { "type": "string" } },
                        { "name": "limit", "in": "query", "schema": { "type": "integer", "default": 50 } },
                        { "name": "offset", "in": "query", "schema": { "type": "integer", "default": 0 } }
                    ],
                    "responses": { "200": { "description": "Paginated invoices list" } }
                },
                "post": {
                    "summary": "Create a new Scruple invoice",
                    "security": [{ "BearerAuth": [] }],
                    "parameters": [{ "name": "store_id", "in": "path", "required": true, "schema": { "type": "string" } }],
                    "requestBody": {
                        "required": true,
                        "content": { "application/json": { "schema": { "$ref": "#/components/schemas/CreateInvoiceRequest" } } }
                    },
                    "responses": {
                        "201": { "description": "Created invoice", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/InvoiceResponse" } } } },
                        "409": { "description": "Address pool exhausted or static address amount conflict" }
                    }
                }
            },
            "/api/v1/stores/{store_id}/invoices/{invoice_id}": {
                "get": {
                    "summary": "Get invoice details and payments",
                    "security": [{ "BearerAuth": [] }],
                    "parameters": [
                        { "name": "store_id", "in": "path", "required": true, "schema": { "type": "string" } },
                        { "name": "invoice_id", "in": "path", "required": true, "schema": { "type": "string" } }
                    ],
                    "responses": { "200": { "description": "Invoice details" }, "404": { "description": "Not found" } }
                }
            },
            "/api/v1/stores/{store_id}/webhooks": {
                "get": { "summary": "List store webhooks", "security": [{ "BearerAuth": [] }], "responses": { "200": { "description": "Webhooks list" } } },
                "post": { "summary": "Create a webhook endpoint", "security": [{ "BearerAuth": [] }], "responses": { "201": { "description": "Webhook created with signing secret" } } }
            },
            "/api/v1/stores/{store_id}/webhooks/{webhook_id}": {
                "patch": { "summary": "Update webhook endpoint", "security": [{ "BearerAuth": [] }], "responses": { "200": { "description": "Updated webhook" } } },
                "delete": { "summary": "Delete webhook endpoint", "security": [{ "BearerAuth": [] }], "responses": { "204": { "description": "Deleted" } } }
            },
            "/api/v1/stores/{store_id}/webhooks/{webhook_id}/rotate-secret": {
                "post": { "summary": "Rotate webhook HMAC secret", "security": [{ "BearerAuth": [] }], "responses": { "200": { "description": "Webhook with new secret" } } }
            },
            "/api/v1/stores/{store_id}/webhooks/{webhook_id}/deliveries": {
                "get": { "summary": "List webhook delivery history", "security": [{ "BearerAuth": [] }], "responses": { "200": { "description": "Delivery records" } } }
            },
            "/api/v1/stores/{store_id}/webhooks/{webhook_id}/test": {
                "post": { "summary": "Send a signed webhook.test event", "security": [{ "BearerAuth": [] }], "responses": { "200": { "description": "Delivery attempt record" } } }
            },
            "/api/v1/stores/{store_id}/webhooks/deliveries/{delivery_id}/redeliver": {
                "post": { "summary": "Redeliver a webhook payload", "security": [{ "BearerAuth": [] }], "responses": { "200": { "description": "New delivery record" } } }
            },
            "/mcp": {
                "post": {
                    "summary": "Streamable HTTP Model Context Protocol (MCP) JSON-RPC 2.0 endpoint",
                    "security": [{ "BearerAuth": [] }],
                    "responses": { "200": { "description": "JSON-RPC 2.0 response" }, "202": { "description": "Notification accepted" } }
                }
            }
        }
    }))
}

pub async fn api_docs_html() -> Html<&'static str> {
    Html(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>ScruplePay API Documentation</title>
<style>
  body { font-family: ui-sans-serif, system-ui, -apple-system, sans-serif; max-width: 920px; margin: 2rem auto; padding: 0 1.25rem; color: #0f172a; background: #f8fafc; line-height: 1.5; }
  h1, h2 { color: #0f172a; }
  code, pre { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; background: #e2e8f0; border-radius: 4px; }
  code { padding: 0.1rem 0.35rem; font-size: 0.9em; }
  pre { padding: 0.9rem 1rem; overflow-x: auto; background: #0f172a; color: #f8fafc; }
  .card { background: #fff; border: 1px solid #cbd5e1; border-radius: 8px; padding: 1rem 1.25rem; margin-bottom: 1rem; }
  .method { display: inline-block; font-weight: 700; font-size: 0.78rem; padding: 0.15rem 0.45rem; border-radius: 4px; margin-right: 0.5rem; }
  .GET { background: #dbeafe; color: #1d4ed8; }
  .POST { background: #dcfce7; color: #15803d; }
  .PATCH { background: #fef3c7; color: #b45309; }
  .DELETE { background: #fee2e2; color: #b91c1c; }
</style>
</head>
<body>
  <h1>ScruplePay API</h1>
  <p>Non-custodial payment processor API for <strong>Scruple (XSL / &#x2108;)</strong>. Machine-readable OpenAPI 3.1 schema: <a href="/api/v1/openapi.json"><code>/api/v1/openapi.json</code></a>.</p>
  <div class="card">
    <h2>Authentication</h2>
    <p>Send <code>Authorization: Bearer sp_&lt;token&gt;</code> scoped to your store. Available scopes: <code>store:read</code>, <code>invoices:read</code>, <code>invoices:write</code>, <code>webhooks:manage</code>, <code>mcp:access</code>.</p>
  </div>
  <div class="card">
    <h2>Core Endpoints</h2>
    <p><span class="method GET">GET</span><code>/api/v1/health</code> — Server &amp; Scruple node status</p>
    <p><span class="method GET">GET</span><code>/api/v1/stores/{store_id}</code> — Store metadata &amp; pool availability</p>
    <p><span class="method POST">POST</span><code>/api/v1/stores/{store_id}/invoices</code> — Create invoice (ecash default &ge; 2 grains; on-chain &ge; 5,000 grains)</p>
    <p><span class="method GET">GET</span><code>/api/v1/stores/{store_id}/invoices</code> — List invoices</p>
    <p><span class="method GET">GET</span><code>/api/v1/stores/{store_id}/invoices/{invoice_id}</code> — Invoice details &amp; payments</p>
    <p><span class="method GET">GET</span><code>/api/v1/checkout/{invoice_id}</code> — Public checkout payload (ecash + on-chain)</p>
    <p><span class="method POST">POST</span><code>/api/v1/checkout/{invoice_id}/ecash</code> — Pay invoice instantly with a <code>scashA...</code> ecash bearer token</p>
    <p><span class="method GET">GET</span><code>/api/v1/checkout/{invoice_id}/events</code> — Public SSE real-time stream</p>
    <p><span class="method POST">POST</span><code>/api/v1/stores/{store_id}/webhooks</code> — Create HMAC-SHA256 webhook</p>
    <p><span class="method POST">POST</span><code>/mcp</code> — Streamable HTTP MCP JSON-RPC 2.0 server</p>
  </div>
  <div class="card">
    <h2>Webhook Signature Verification</h2>
    <p>Verify <code>X-ScruplePay-Sig: sha256=&lt;hex&gt;</code> by computing <code>HMAC-SHA256(secret, "{X-ScruplePay-Timestamp}.{raw_body}")</code> and comparing in constant time.</p>
  </div>
</body>
</html>"#,
    )
}
