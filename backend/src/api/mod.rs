//! Axum HTTP router: public checkout + SSE, Merchant REST API + OpenAPI, Admin API, MCP, and SPA fallback.

pub mod admin;
pub mod extractors;
pub mod merchant;
pub mod public;

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::Request;
use axum::http::header::{HeaderName, HeaderValue};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde_json::json;
use sqlx::SqlitePool;
use tower::ServiceExt;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::auth::rate_limit::RateLimiters;
use crate::config::AppConfig;
use crate::core::events::CheckoutEventBus;
use crate::core::wallet::{InvoiceLocks, StoreLocks};
use crate::ecash::{EcashGateway, ScrupleEcashService};
use crate::mcp;
use crate::traits::ScrupleGateway;
use crate::webhooks::dispatcher::WebhookDispatcher;

const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024; // 1 MiB

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: SqlitePool,
    pub scruple: Arc<dyn ScrupleGateway>,
    pub ecash: Arc<dyn EcashGateway>,
    pub event_bus: CheckoutEventBus,
    pub webhooks: WebhookDispatcher,
    pub rate_limiters: RateLimiters,
    pub store_locks: StoreLocks,
    pub invoice_locks: InvoiceLocks,
}

impl AppState {
    pub fn new(config: Arc<AppConfig>, db: SqlitePool, scruple: Arc<dyn ScrupleGateway>) -> Self {
        let ecash: Arc<dyn EcashGateway> = Arc::new(ScrupleEcashService::new(
            config.data_dir.clone(),
            config.master_key,
            config.allow_local_mints,
        ));
        Self::with_ecash(config, db, scruple, ecash)
    }

    pub fn with_ecash(
        config: Arc<AppConfig>,
        db: SqlitePool,
        scruple: Arc<dyn ScrupleGateway>,
        ecash: Arc<dyn EcashGateway>,
    ) -> Self {
        let webhooks = WebhookDispatcher::new(db.clone(), config.clone());
        Self {
            config,
            db,
            scruple,
            ecash,
            event_bus: CheckoutEventBus::default(),
            webhooks,
            rate_limiters: RateLimiters::default(),
            store_locks: StoreLocks::default(),
            invoice_locks: InvoiceLocks::default(),
        }
    }
}

pub fn build_router(state: AppState) -> Router {
    let static_dir = state.config.static_dir.clone();

    let router = Router::new()
        // Liveness & Health & Docs
        .route("/healthz", get(public::healthz))
        .route("/api/v1/health", get(public::v1_health))
        .route("/api/v1/openapi.json", get(public::openapi_json))
        .route("/api/docs", get(public::api_docs_html))
        // Public Hosted Checkout API & SSE
        .route("/api/v1/checkout/{invoice_id}", get(public::get_checkout))
        .route(
            "/api/v1/checkout/{invoice_id}/ecash",
            post(public::pay_checkout_ecash),
        )
        .route(
            "/api/v1/checkout/{invoice_id}/events",
            get(public::checkout_events_sse),
        )
        // Merchant REST API (/api/v1/stores/*)
        .route("/api/v1/stores/{store_id}", get(merchant::get_store))
        .route(
            "/api/v1/stores/{store_id}/invoices",
            get(merchant::list_store_invoices).post(merchant::create_store_invoice),
        )
        .route(
            "/api/v1/stores/{store_id}/invoices/{invoice_id}",
            get(merchant::get_store_invoice),
        )
        .route(
            "/api/v1/stores/{store_id}/webhooks",
            get(merchant::list_webhooks).post(merchant::create_webhook),
        )
        .route(
            "/api/v1/stores/{store_id}/webhooks/{webhook_id}",
            patch(merchant::update_webhook).delete(merchant::delete_webhook),
        )
        .route(
            "/api/v1/stores/{store_id}/webhooks/{webhook_id}/rotate-secret",
            post(merchant::rotate_webhook_secret),
        )
        .route(
            "/api/v1/stores/{store_id}/webhooks/{webhook_id}/deliveries",
            get(merchant::list_webhook_deliveries),
        )
        .route(
            "/api/v1/stores/{store_id}/webhooks/{webhook_id}/test",
            post(merchant::test_webhook),
        )
        .route(
            "/api/v1/stores/{store_id}/webhooks/deliveries/{delivery_id}/redeliver",
            post(merchant::redeliver_webhook),
        )
        // Admin Bootstrap & Auth & Account 2FA
        .route("/api/admin/bootstrap-status", get(admin::bootstrap_status))
        .route("/api/admin/setup", post(admin::initial_setup))
        .route("/api/admin/auth/login", post(admin::login))
        .route("/api/admin/auth/login/2fa", post(admin::login_2fa))
        .route("/api/admin/auth/logout", post(admin::logout))
        .route("/api/admin/auth/me", get(admin::auth_me))
        .route("/api/admin/account/2fa", get(admin::get_account_2fa))
        .route(
            "/api/admin/account/2fa/setup",
            post(admin::setup_account_2fa),
        )
        .route(
            "/api/admin/account/2fa/enable",
            post(admin::enable_account_2fa),
        )
        .route(
            "/api/admin/account/2fa/disable",
            post(admin::disable_account_2fa),
        )
        .route(
            "/api/admin/account/2fa/recovery-codes/regenerate",
            post(admin::regenerate_recovery_codes),
        )
        // Admin Users
        .route(
            "/api/admin/users",
            get(admin::list_users).post(admin::create_user),
        )
        .route(
            "/api/admin/users/{user_id}",
            patch(admin::update_user).delete(admin::delete_user),
        )
        // Admin Stores & Members & Stats
        .route(
            "/api/admin/stores",
            get(admin::list_stores).post(admin::create_store),
        )
        .route(
            "/api/admin/stores/{store_id}",
            get(admin::get_store)
                .patch(admin::update_store)
                .delete(admin::delete_store),
        )
        .route(
            "/api/admin/stores/{store_id}/stats",
            get(admin::store_stats),
        )
        .route(
            "/api/admin/stores/{store_id}/members",
            get(admin::list_store_members).post(admin::add_store_member),
        )
        .route(
            "/api/admin/stores/{store_id}/members/{user_id}",
            delete(admin::remove_store_member),
        )
        // Admin Invoice Invalidation
        .route(
            "/api/admin/stores/{store_id}/invoices/{invoice_id}/invalidate",
            post(admin::admin_invalidate_invoice),
        )
        .route(
            "/api/admin/stores/{store_id}/invoices/{invoice_id}/mark-invalid",
            post(admin::admin_invalidate_invoice),
        )
        // Admin Wallet Management (Watch-Only & Optional Hot Wallet)
        .route(
            "/api/admin/stores/{store_id}/wallet",
            get(admin::get_wallet).put(admin::update_wallet),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/addresses",
            post(admin::bulk_import_addresses),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/addresses/{address_id}",
            delete(admin::delete_pool_address),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/hot/create",
            post(admin::create_hot_wallet),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/hot/import",
            post(admin::import_hot_wallet),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/hot/confirm-backup",
            post(admin::confirm_hot_wallet_backup),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/balance",
            get(admin::get_wallet_balance),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/receive",
            get(admin::get_wallet_receive).post(admin::generate_wallet_receive),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/transactions",
            get(admin::get_wallet_transactions),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/estimate-fee",
            post(admin::estimate_wallet_fee),
        )
        .route(
            "/api/admin/stores/{store_id}/wallet/send",
            post(admin::send_wallet_funds),
        )
        // Admin SIP-0002 Ecash Wallet & Mint Management
        .route(
            "/api/admin/stores/{store_id}/ecash",
            get(admin::get_ecash_overview),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/init",
            post(admin::init_ecash_wallet),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/mints",
            post(admin::add_ecash_mint),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/mints/{federation_id}",
            patch(admin::update_ecash_mint).delete(admin::delete_ecash_mint),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/mints/{federation_id}/sync",
            post(admin::sync_ecash_mint),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/receive",
            post(admin::receive_ecash),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/send",
            post(admin::send_ecash),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/melt",
            post(admin::melt_ecash),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/mint-quote",
            post(admin::create_ecash_mint_quote),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/mint-claim",
            post(admin::claim_ecash_mint),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/consolidate",
            post(admin::consolidate_ecash),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/migrate",
            post(admin::migrate_ecash),
        )
        .route(
            "/api/admin/stores/{store_id}/ecash/transactions",
            get(admin::list_ecash_transactions),
        )
        // Admin API Keys
        .route(
            "/api/admin/stores/{store_id}/api-keys",
            get(admin::list_api_keys).post(admin::create_api_key),
        )
        .route(
            "/api/admin/stores/{store_id}/api-keys/{key_id}",
            delete(admin::revoke_api_key),
        )
        // Admin Node Status & Live Connection Settings
        .route("/api/admin/node/status", get(admin::get_node_status))
        .route(
            "/api/admin/node/settings",
            get(admin::get_node_settings).put(admin::update_node_settings),
        )
        // Streamable HTTP MCP JSON-RPC 2.0 Server
        .route("/mcp", post(mcp::handle_mcp_post).get(mcp::handle_mcp_get))
        // Static Svelte SPA fallback (never hijacks /api/*, /mcp, or /healthz)
        .fallback(move |req: Request| spa_fallback(static_dir.clone(), req))
        .with_state(state);

    router
        .layer(middleware::from_fn(security_headers_middleware))
        .layer(RequestBodyLimitLayer::new(MAX_REQUEST_BODY_BYTES))
        .layer(TraceLayer::new_for_http())
}

async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("strict-origin-when-cross-origin"),
    );
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https: http:; connect-src 'self'; font-src 'self' data:; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
        ),
    );
    resp
}

async fn spa_fallback(static_dir: PathBuf, req: Request) -> Response {
    let path = req.uri().path();
    // Never hijack API, MCP, or health endpoints with index.html.
    if path == "/api"
        || path.starts_with("/api/")
        || path == "/mcp"
        || path.starts_with("/mcp/")
        || path == "/healthz"
    {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": {
                    "code": "NOT_FOUND",
                    "message": "Endpoint not found"
                }
            })),
        )
            .into_response();
    }

    let index_path = static_dir.join("index.html");
    if !index_path.exists() {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({
                "error": {
                    "code": "FRONTEND_NOT_BUILT",
                    "message": "Frontend static bundle not found at SCRUPLEPAY_STATIC_DIR"
                }
            })),
        )
            .into_response();
    }

    let service = ServeDir::new(&static_dir).fallback(ServeFile::new(index_path));
    match service.oneshot(req).await {
        Ok(resp) => resp.into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("static file error: {err}"),
        )
            .into_response(),
    }
}
