use std::sync::Arc;

use anyhow::Result;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

use scruplepay::api::{build_router, AppState};
use scruplepay::config::AppConfig;
use scruplepay::db::init_pool;
use scruplepay::scruple::build_gateway;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("scruplepay=info,tower_http=info")),
        )
        .init();

    let config = Arc::new(AppConfig::from_env()?);
    let db = init_pool(&config.database_url).await?;
    let scruple = build_gateway(config.default_node.clone());

    let state = AppState {
        config: config.clone(),
        db,
        scruple,
    };

    let router = build_router(state);
    let listener = TcpListener::bind(config.bind_addr).await?;
    tracing::info!(addr = %config.bind_addr, "ScruplePay listening");
    axum::serve(listener, router).await?;
    Ok(())
}
