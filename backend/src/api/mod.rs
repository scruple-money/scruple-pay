//! Axum HTTP router: public checkout + SSE, Merchant REST API + OpenAPI, Admin API, MCP, and SPA fallback.
//! Owned by `backend-core` in Phase 2.

use std::sync::Arc;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::config::AppConfig;
use crate::traits::ScrupleGateway;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: SqlitePool,
    pub scruple: Arc<dyn ScrupleGateway>,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/health", get(health))
        .with_state(state)
}

async fn health(State(state): State<AppState>) -> Json<Value> {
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
