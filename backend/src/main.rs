use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use sqlx::SqlitePool;
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

use scruplepay::api::{build_router, AppState};
use scruplepay::auth::crypto::{decrypt_secret, encrypt_secret};
use scruplepay::config::AppConfig;
use scruplepay::core::watcher::PaymentWatcher;
use scruplepay::db::{init_pool, repo};
use scruplepay::ecash::ScrupleEcashService;
use scruplepay::scruple::build_gateway;
use scruplepay::types::{NodeConnectionConfig, NodeMode, ScrupleNetwork};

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

    let node_cfg = load_or_seed_node_config(&db, &config).await?;
    let active_network = node_cfg.network;
    let scruple = build_gateway(node_cfg);

    let ecash_service = Arc::new(ScrupleEcashService::new(
        config.data_dir.clone(),
        config.master_key,
        config.allow_local_mints,
    ));

    let state = AppState::with_ecash(
        config.clone(),
        db.clone(),
        scruple.clone(),
        ecash_service.clone(),
    );
    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);

    // Background payment watcher (on-chain + ecash expiry + pending ecash melts)
    let watcher = PaymentWatcher::new(
        db.clone(),
        config.clone(),
        scruple,
        state.event_bus.clone(),
        state.webhooks.clone(),
    )
    .with_ecash(ecash_service.clone())
    .with_invoice_locks(state.invoice_locks.clone());
    tokio::spawn(watcher.run_loop(shutdown_rx.clone()));

    // Background webhook retry worker
    tokio::spawn(state.webhooks.clone().run_loop(shutdown_rx.clone()));

    // Periodic expired session cleanup
    let cleanup_db = db.clone();
    let mut cleanup_shutdown = shutdown_rx.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(3600)) => {
                    if let Err(err) = repo::cleanup_expired_sessions(&cleanup_db).await {
                        tracing::warn!(error = %err, "expired session cleanup failed");
                    }
                }
                _ = cleanup_shutdown.changed() => {
                    if *cleanup_shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    });

    let router = build_router(state);
    let listener = TcpListener::bind(config.bind_addr).await?;
    tracing::info!(
        addr = %config.bind_addr,
        public_url = %config.public_url,
        "ScruplePay listening"
    );

    // Run startup ecash WAL recovery asynchronously AFTER server bind so a slow/unreachable
    // mint or large WAL can never block port binding or health checks.
    let recovery_service = ecash_service;
    tokio::spawn(async move {
        recovery_service
            .recover_all_existing_wallets(active_network)
            .await;
    });

    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let _ = tokio::signal::ctrl_c().await;
        tracing::info!("Shutdown signal received");
        let _ = shutdown_tx.send(true);
    })
    .await?;

    Ok(())
}

async fn load_or_seed_node_config(
    db: &SqlitePool,
    config: &AppConfig,
) -> Result<NodeConnectionConfig> {
    if let Some(row) = repo::get_node_settings(db).await? {
        let mode = row.mode.parse::<NodeMode>().unwrap_or(NodeMode::Embedded);
        let network = row
            .network
            .parse::<ScrupleNetwork>()
            .unwrap_or(config.default_node.network);
        let rpc_token = match row.rpc_token_encrypted.as_deref() {
            Some(enc) => Some(decrypt_secret(&config.master_key, enc)?),
            None => None,
        };
        return Ok(NodeConnectionConfig {
            mode,
            rpc_url: row.rpc_url,
            cookie_path: row.cookie_path.map(PathBuf::from),
            rpc_token,
            network,
        });
    }

    let enc_token = match config.default_node.rpc_token.as_deref() {
        Some(tok) => Some(encrypt_secret(&config.master_key, tok)?),
        None => None,
    };
    let cookie_str = config
        .default_node
        .cookie_path
        .as_ref()
        .map(|p| p.display().to_string());
    let _ = repo::upsert_node_settings(
        db,
        config.default_node.mode.as_str(),
        &config.default_node.rpc_url,
        cookie_str.as_deref(),
        enc_token.as_deref(),
        config.default_node.network.as_str(),
    )
    .await?;

    Ok(config.default_node.clone())
}
