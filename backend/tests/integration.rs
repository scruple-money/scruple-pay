use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, SET_COOKIE};
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::routing::post;
use axum::Router;
use chrono::{Duration, Utc};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

use scruplepay::api::{build_router, AppState};
use scruplepay::config::AppConfig;
use scruplepay::core::watcher::PaymentWatcher;
use scruplepay::db::{init_pool, repo};
use scruplepay::error::AppResult;
use scruplepay::scruple::address::format_bech32m_address;
use scruplepay::traits::ScrupleGateway;
use scruplepay::types::{
    AddressHistoryItem, AddressHistoryOutput, DoubleSpendProof, MempoolStats, NodeConnectionConfig,
    NodeMode, NodeStatus, NodeUtxo, ScrupleNetwork, SubmitTxResult, ADDR_VERSION_V1,
    ADDR_VERSION_V2, MIN_RELAY_FEE_PER_BYTE,
};
use scruplepay::webhooks::signing::verify_webhook_signature;

struct MockGatewayState {
    network: ScrupleNetwork,
    seen_hashes: HashSet<String>,
    history: Vec<AddressHistoryItem>,
    dsproofs: Vec<DoubleSpendProof>,
    height: u64,
}

impl Default for MockScrupleGateway {
    fn default() -> Self {
        Self::new(ScrupleNetwork::Devnet)
    }
}

struct MockScrupleGateway {
    inner: Mutex<MockGatewayState>,
}

impl MockScrupleGateway {
    fn new(network: ScrupleNetwork) -> Self {
        Self {
            inner: Mutex::new(MockGatewayState {
                network,
                seen_hashes: HashSet::new(),
                history: Vec::new(),
                dsproofs: Vec::new(),
                height: 100,
            }),
        }
    }

    fn mark_seen(&self, addr_hash: &str) {
        self.inner
            .lock()
            .unwrap()
            .seen_hashes
            .insert(addr_hash.to_ascii_lowercase());
    }

    fn set_history(&self, items: Vec<AddressHistoryItem>) {
        self.inner.lock().unwrap().history = items;
    }

    fn set_dsproofs(&self, proofs: Vec<DoubleSpendProof>) {
        self.inner.lock().unwrap().dsproofs = proofs;
    }
}

#[async_trait]
impl ScrupleGateway for MockScrupleGateway {
    async fn get_node_status(&self) -> NodeStatus {
        let g = self.inner.lock().unwrap();
        NodeStatus {
            connected: true,
            synced: true,
            network: g.network.as_str().to_string(),
            height: g.height,
            header_height: g.height,
            tip_hash: "aa".repeat(32),
            mempool_len: 1,
            mempool_bytes: 512,
            utxo_count: 50,
            connected_peers: 4,
            txindex: true,
            dust_floor: 5_000,
            block_reward: 100_000_000,
            coinbase_maturity: 2,
            dsproof_count: g.dsproofs.len(),
            clock_skew_warnings: 0,
            pruned_below_height: 0,
            last_error: None,
        }
    }

    async fn current_network(&self) -> ScrupleNetwork {
        self.inner.lock().unwrap().network
    }

    async fn update_connection(&self, config: NodeConnectionConfig) -> AppResult<NodeStatus> {
        {
            let mut g = self.inner.lock().unwrap();
            g.network = config.network;
        }
        Ok(self.get_node_status().await)
    }

    async fn seen_addresses(&self, addr_hashes: &[String]) -> AppResult<HashSet<String>> {
        let g = self.inner.lock().unwrap();
        Ok(addr_hashes
            .iter()
            .filter(|h| g.seen_hashes.contains(&h.to_ascii_lowercase()))
            .map(|h| h.to_ascii_lowercase())
            .collect())
    }

    async fn address_history(
        &self,
        addr_hashes: &[String],
        include_mempool: bool,
    ) -> AppResult<Vec<AddressHistoryItem>> {
        let wanted: HashSet<String> = addr_hashes
            .iter()
            .map(|h| h.to_ascii_lowercase())
            .collect();
        let g = self.inner.lock().unwrap();
        Ok(g.history
            .iter()
            .filter(|item| {
                (include_mempool || item.confirmations > 0)
                    && item
                        .wallet_outputs
                        .iter()
                        .any(|o| wanted.contains(&o.addr_hash.to_ascii_lowercase()))
            })
            .cloned()
            .collect())
    }

    async fn dsproofs(&self) -> AppResult<Vec<DoubleSpendProof>> {
        Ok(self.inner.lock().unwrap().dsproofs.clone())
    }

    async fn utxos(&self, _addr_hashes: &[String]) -> AppResult<Vec<NodeUtxo>> {
        Ok(Vec::new())
    }

    async fn mempool_fee_rate(&self) -> AppResult<MempoolStats> {
        Ok(MempoolStats {
            tx_count: 1,
            total_bytes: 512,
            min_fee_per_byte: MIN_RELAY_FEE_PER_BYTE,
            recommended_fee_per_byte: MIN_RELAY_FEE_PER_BYTE,
        })
    }

    async fn submit_tx(&self, tx_hex: &str, fast_fluff: bool) -> AppResult<SubmitTxResult> {
        Ok(SubmitTxResult {
            txid: "bb".repeat(32),
            fee: (tx_hex.len() / 2) as u64,
            bytes: tx_hex.len() / 2,
            fast_fluff,
        })
    }
}

struct TestHarness {
    _tmp: TempDir,
    state: AppState,
    router: Router,
    gateway: Arc<MockScrupleGateway>,
}

impl TestHarness {
    async fn new(allow_local_webhooks: bool) -> Self {
        let tmp = TempDir::new().unwrap();
        let db_path = tmp.path().join("test.db");
        let static_dir = tmp.path().join("static");
        std::fs::create_dir_all(&static_dir).unwrap();
        std::fs::write(static_dir.join("index.html"), "<html><body>SPA</body></html>").unwrap();

        let db_url = format!("sqlite://{}?mode=rwc", db_path.display());
        let db = init_pool(&db_url).await.unwrap();
        let gateway = Arc::new(MockScrupleGateway::new(ScrupleNetwork::Devnet));

        let config = Arc::new(AppConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            public_url: "http://localhost:8080".to_string(),
            data_dir: tmp.path().to_path_buf(),
            database_url: db_url,
            static_dir,
            master_key: [0x5Au8; 32],
            secure_cookies: false,
            allow_local_webhooks,
            default_node: NodeConnectionConfig {
                mode: NodeMode::Embedded,
                rpc_url: "http://127.0.0.1:18332".to_string(),
                cookie_path: None,
                rpc_token: None,
                network: ScrupleNetwork::Devnet,
            },
            poll_interval_ms: 1000,
            webhook_poll_interval_ms: 1000,
        });

        let state = AppState::new(config, db, gateway.clone());
        let router = build_router(state.clone());

        Self {
            _tmp: tmp,
            state,
            router,
            gateway,
        }
    }

    fn watcher(&self) -> PaymentWatcher {
        PaymentWatcher::new(
            self.state.db.clone(),
            self.state.config.clone(),
            self.state.scruple.clone(),
            self.state.event_bus.clone(),
            self.state.webhooks.clone(),
        )
    }

    async fn send(&self, req: Request<Body>) -> (StatusCode, HeaderMap, Value) {
        let resp = self.router.clone().oneshot(req).await.unwrap();
        let status = resp.status();
        let headers = resp.headers().clone();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
        };
        (status, headers, json)
    }

    async fn bootstrap_admin(&self) -> (String, String, String) {
        let req = Request::builder()
            .method(Method::POST)
            .uri("/api/admin/setup")
            .header(CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "email": "admin@example.com",
                    "name": "Admin User",
                    "password": "super-secure-password-123",
                    "store_name": "Acme Scruple Shop"
                })
                .to_string(),
            ))
            .unwrap();
        let (status, headers, body) = self.send(req).await;
        assert_eq!(status, StatusCode::CREATED, "setup failed: {body}");

        let cookie = extract_cookie_pair(&headers).expect("session cookie missing");
        let csrf = body["csrf_token"].as_str().unwrap().to_string();
        let store_id = body["store"]["id"].as_str().unwrap().to_string();
        (cookie, csrf, store_id)
    }
}

fn extract_cookie_pair(headers: &HeaderMap) -> Option<String> {
    headers
        .get(SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.split(';').next())
        .map(ToOwned::to_owned)
}

fn devnet_addr(seed_byte: u8, version: u8) -> (String, String) {
    let hash = [seed_byte; 32];
    let bech32m = format_bech32m_address(ScrupleNetwork::Devnet, version, &hash);
    (bech32m, hex::encode(hash))
}

#[tokio::test]
async fn test_bootstrap_auth_csrf_and_multi_user_isolation() {
    let h = TestHarness::new(false).await;

    // 1. Bootstrap status reports needs_setup = true
    let (status, headers, body) = h
        .send(
            Request::builder()
                .uri("/api/admin/bootstrap-status")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["needs_setup"], true);
    assert_eq!(
        headers.get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert_eq!(headers.get("x-frame-options").unwrap(), "DENY");
    assert!(headers.get("content-security-policy").is_some());

    // 2. Complete initial setup
    let (admin_cookie, admin_csrf, store_id) = h.bootstrap_admin().await;

    // Second setup attempt must be rejected with 403
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/setup")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "attacker@example.com",
                        "name": "Attacker",
                        "password": "another-secure-password"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. CSRF enforcement on mutating admin routes
    let (status, _, body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/users")
                .header(COOKIE, &admin_cookie)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "merchant@example.com",
                        "name": "Merchant",
                        "password": "merchant-secure-password",
                        "role": "user"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "INVALID_CSRF_TOKEN");

    // With valid CSRF token, create regular user
    let (status, _, user_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/users")
                .header(COOKIE, &admin_cookie)
                .header("x-csrf-token", &admin_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "merchant@example.com",
                        "name": "Merchant",
                        "password": "merchant-secure-password",
                        "role": "user"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(user_body["role"], "user");

    // 4. Login as regular user and verify store isolation
    let (status, user_headers, login_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "merchant@example.com",
                        "password": "merchant-secure-password"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let user_cookie = extract_cookie_pair(&user_headers).unwrap();
    let user_csrf = login_body["csrf_token"].as_str().unwrap().to_string();

    // Non-admin cannot list global users or access admin's store
    let (status, _, _) = h
        .send(
            Request::builder()
                .uri("/api/admin/users")
                .header(COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, _) = h
        .send(
            Request::builder()
                .uri(format!("/api/admin/stores/{store_id}"))
                .header(COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Admin adds regular user as viewer
    let (status, _, member_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/members"))
                .header(COOKIE, &admin_cookie)
                .header("x-csrf-token", &admin_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": "merchant@example.com", "role": "viewer" }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(member_body["role"], "viewer");

    // Viewer can read store, cannot update store
    let (status, _, _) = h
        .send(
            Request::builder()
                .uri(format!("/api/admin/stores/{store_id}"))
                .header(COOKIE, &user_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/admin/stores/{store_id}"))
                .header(COOKIE, &user_cookie)
                .header("x-csrf-token", &user_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "name": "Hijacked" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn test_address_pool_static_address_and_api_key_scopes() {
    let h = TestHarness::new(false).await;
    let (cookie, csrf, store_id) = h.bootstrap_admin().await;

    let (addr1, _hash1) = devnet_addr(0x11, ADDR_VERSION_V1);
    let (addr2, hash2) = devnet_addr(0x22, ADDR_VERSION_V1);
    let (addr_used, hash_used) = devnet_addr(0x33, ADDR_VERSION_V1);
    let (addr_v2_multisig, _hash_v2) = devnet_addr(0x44, ADDR_VERSION_V2);

    // Mark addr_used as seen on-chain
    h.gateway.mark_seen(&hash_used);

    // Bulk import addresses
    let (status, _, import_res) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/addresses"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "addresses": [&addr1, &addr2, &addr1, &addr_used, "not-a-valid-address"],
                        "label": "Cold batch 1"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "import failed: {import_res}");
    assert_eq!(import_res["imported"], 2);
    assert_eq!(import_res["skipped_duplicate"], 1);
    assert_eq!(import_res["skipped_used_on_chain"], 1);
    assert_eq!(import_res["invalid"].as_array().unwrap().len(), 1);

    // Create a read-only API key and a write API key
    let (status, _, ro_key) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/api-keys"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "label": "RO", "scopes": ["invoices:read"] }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let ro_token = ro_key["token"].as_str().unwrap().to_string();

    let (status, _, rw_key) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/api-keys"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "label": "RW", "scopes": ["store:read", "invoices:read", "invoices:write"] })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let rw_token = rw_key["token"].as_str().unwrap().to_string();

    // Read-only key cannot create invoice
    let (status, _, err_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(AUTHORIZATION, format!("Bearer {ro_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "1.5" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(err_body["error"]["code"], "INSUFFICIENT_SCOPE");

    // Dust floor rejection (< 5,000 grains)
    let (status, _, err_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(AUTHORIZATION, format!("Bearer {rw_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_grains": 4999 }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err_body["error"]["code"], "AMOUNT_BELOW_DUST_FLOOR");

    // Create 2 invoices consuming the 2 pool addresses
    let (status, _, inv1) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(AUTHORIZATION, format!("Bearer {rw_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "amount_xsl": "1.5", "order_id": "ORD-1" }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(inv1["amount_grains"], 150_000_000);
    assert_eq!(inv1["payment_address"], addr1);
    assert_eq!(inv1["payment_uri"], format!("scruple:{addr1}?amount=1.5"));

    let (status, _, inv2) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(AUTHORIZATION, format!("Bearer {rw_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_grains": 50_000_000 }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(inv2["payment_addr_hash"], hash2);

    // Third invoice must fail with 409 ADDRESS_POOL_EXHAUSTED
    let (status, _, exhausted) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(AUTHORIZATION, format!("Bearer {rw_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "0.25" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(exhausted["error"]["code"], "ADDRESS_POOL_EXHAUSTED");

    // Switch store to static_address mode using a v2 native multisig address
    let (status, _, wallet_res) = h
        .send(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/admin/stores/{store_id}/wallet"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "wallet_mode": "static_address",
                        "static_address": &addr_v2_multisig
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "wallet switch failed: {wallet_res}");
    assert_eq!(wallet_res["wallet_mode"], "static_address");
    assert_eq!(wallet_res["static_addr_version"], 2);

    // Create static invoice of 2.5 XSL
    let (status, _, static_inv1) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(AUTHORIZATION, format!("Bearer {rw_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "2.5" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(static_inv1["payment_address"], addr_v2_multisig);
    assert_eq!(static_inv1["payment_addr_version"], 2);

    // Concurrent identical amount on static address -> 409 STATIC_ADDRESS_AMOUNT_CONFLICT
    let (status, _, conflict) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(AUTHORIZATION, format!("Bearer {rw_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "2.5" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["error"]["code"], "STATIC_ADDRESS_AMOUNT_CONFLICT");

    // Different amount succeeds
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(AUTHORIZATION, format!("Bearer {rw_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "2.50000001" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn test_watcher_transitions_dsproof_blocking_and_expiry() {
    let h = TestHarness::new(false).await;
    let (cookie, csrf, store_id) = h.bootstrap_admin().await;

    let (addr1, hash1) = devnet_addr(0x51, ADDR_VERSION_V1);
    let (addr2, hash2) = devnet_addr(0x52, ADDR_VERSION_V1);
    let (addr3, hash3) = devnet_addr(0x53, ADDR_VERSION_V1);

    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/addresses"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "addresses": [&addr1, &addr2, &addr3] }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // 1. Standard 1-conf invoice: new -> processing -> settled
    let (status, _, inv1) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "1" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let inv1_id = inv1["id"].as_str().unwrap().to_string();

    // Mempool tx arrives (0 confs)
    h.gateway.set_history(vec![AddressHistoryItem {
        txid: "tx_norm_1".to_string(),
        direction: "receive".to_string(),
        amount: 100_000_000,
        fee: 500,
        block_height: None,
        timestamp: None,
        confirmations: 0,
        coinbase: false,
        wallet_outputs: vec![AddressHistoryOutput {
            out_index: 0,
            addr_hash: hash1.clone(),
            amount: 100_000_000,
        }],
    }]);

    let watcher = h.watcher();
    watcher.tick().await.unwrap();

    let (status, _, chk1) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv1_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(chk1["status"], "processing");
    assert_eq!(chk1["received_grains"], 100_000_000);
    assert_eq!(chk1["confirmed_grains"], 0);

    // Block confirms tx (1 conf) -> settled
    h.gateway.set_history(vec![AddressHistoryItem {
        txid: "tx_norm_1".to_string(),
        direction: "receive".to_string(),
        amount: 100_000_000,
        fee: 500,
        block_height: Some(101),
        timestamp: Some(Utc::now().timestamp() as u64),
        confirmations: 1,
        coinbase: false,
        wallet_outputs: vec![AddressHistoryOutput {
            out_index: 0,
            addr_hash: hash1.clone(),
            amount: 100_000_000,
        }],
    }]);
    watcher.tick().await.unwrap();

    let (_, _, chk1_settled) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv1_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(chk1_settled["status"], "settled");
    assert_eq!(chk1_settled["confirmed_grains"], 100_000_000);
    assert!(chk1_settled["settled_at"].is_string());

    // 2. 0-conf double-spend blocking!
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/admin/stores/{store_id}"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "required_confirmations": 0 }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, inv2) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "0.5" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let inv2_id = inv2["id"].as_str().unwrap().to_string();

    h.gateway.set_history(vec![AddressHistoryItem {
        txid: "tx_ds_orig".to_string(),
        direction: "receive".to_string(),
        amount: 50_000_000,
        fee: 500,
        block_height: None,
        timestamp: None,
        confirmations: 0,
        coinbase: false,
        wallet_outputs: vec![AddressHistoryOutput {
            out_index: 0,
            addr_hash: hash2.clone(),
            amount: 50_000_000,
        }],
    }]);
    h.gateway.set_dsproofs(vec![DoubleSpendProof {
        outpoint: "100:0:0".to_string(),
        original_txid: "tx_ds_orig".to_string(),
        conflicting_txid: "tx_ds_evil".to_string(),
    }]);

    watcher.tick().await.unwrap();

    let (_, _, chk2) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv2_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(chk2["status"], "processing", "0-conf dsproof MUST block settlement");
    assert_eq!(chk2["double_spend_detected"], true);
    assert_eq!(chk2["status_reason"], "double_spend_detected");

    // Once mined (1 confirmation), it can settle cleanly
    h.gateway.set_history(vec![AddressHistoryItem {
        txid: "tx_ds_orig".to_string(),
        direction: "receive".to_string(),
        amount: 50_000_000,
        fee: 500,
        block_height: Some(102),
        timestamp: Some(Utc::now().timestamp() as u64),
        confirmations: 1,
        coinbase: false,
        wallet_outputs: vec![AddressHistoryOutput {
            out_index: 0,
            addr_hash: hash2.clone(),
            amount: 50_000_000,
        }],
    }]);
    h.gateway.set_dsproofs(vec![]);
    watcher.tick().await.unwrap();

    let (_, _, chk2_after) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv2_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(chk2_after["status"], "settled");

    // 3. Expiry and late-payment grace window (expired -> invalid paid_after_expiry)
    let (status, _, inv3) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "0.2" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let inv3_id = inv3["id"].as_str().unwrap().to_string();

    // Force expires_at to 1 minute ago
    let past = repo::format_rfc3339(Utc::now() - Duration::seconds(60));
    sqlx::query("UPDATE invoices SET expires_at = ? WHERE id = ?")
        .bind(&past)
        .bind(&inv3_id)
        .execute(&h.state.db)
        .await
        .unwrap();

    watcher.tick().await.unwrap();
    let (_, _, chk3_exp) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv3_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(chk3_exp["status"], "expired");

    // Late payment arrives within 15-min grace window
    h.gateway.set_history(vec![AddressHistoryItem {
        txid: "tx_late_1".to_string(),
        direction: "receive".to_string(),
        amount: 20_000_000,
        fee: 500,
        block_height: None,
        timestamp: None,
        confirmations: 0,
        coinbase: false,
        wallet_outputs: vec![AddressHistoryOutput {
            out_index: 0,
            addr_hash: hash3,
            amount: 20_000_000,
        }],
    }]);
    watcher.tick().await.unwrap();

    let (_, _, chk3_late) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv3_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(chk3_late["status"], "invalid");
    assert_eq!(chk3_late["status_reason"], "paid_after_expiry");
}

#[tokio::test]
async fn test_webhooks_hmac_signing_delivery_and_ssrf_rejection() {
    // 1. SSRF rejection when allow_local_webhooks = false
    let h_strict = TestHarness::new(false).await;
    let (cookie_s, csrf_s, store_s) = h_strict.bootstrap_admin().await;

    for blocked_url in [
        "http://127.0.0.1:9999/hook",
        "http://localhost:9999/hook",
        "http://169.254.169.254/latest/meta-data/",
        "http://10.0.0.5/internal",
        "http://[::1]:9999/hook",
    ] {
        let (status, _, body) = h_strict
            .send(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/api/v1/stores/{store_s}/webhooks"))
                    .header(COOKIE, &cookie_s)
                    .header("x-csrf-token", &csrf_s)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "url": blocked_url,
                            "events": ["invoice.settled"]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "expected SSRF block for {blocked_url}, got {body}"
        );
        assert_eq!(body["error"]["code"], "INVALID_WEBHOOK_URL");
    }

    // 2. Real signed delivery with allow_local_webhooks = true
    let received: Arc<Mutex<Vec<(HeaderMap, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let received_clone = received.clone();

    let receiver_app = Router::new().route(
        "/hook",
        post(move |headers: HeaderMap, body: String| {
            let captured = received_clone.clone();
            async move {
                captured.lock().unwrap().push((headers, body));
                (StatusCode::OK, "ok")
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hook_addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, receiver_app).await;
    });

    let h = TestHarness::new(true).await;
    let (cookie, csrf, store_id) = h.bootstrap_admin().await;

    let (status, _, wh) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/webhooks"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "url": format!("http://{hook_addr}/hook"),
                        "events": ["invoice.settled", "webhook.test"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let wh_id = wh["id"].as_str().unwrap().to_string();
    let wh_secret = wh["secret"].as_str().unwrap().to_string();
    assert!(wh_secret.starts_with("whsec_"));

    // Send test event
    let (status, _, delivery) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/webhooks/{wh_id}/test"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(delivery["status"], "succeeded");
    assert_eq!(delivery["http_status"], 200);
    let delivery_id = delivery["id"].as_str().unwrap().to_string();

    // Verify captured HMAC-SHA256 signature
    let captured = received.lock().unwrap().clone();
    assert_eq!(captured.len(), 1);
    let (req_headers, raw_body) = &captured[0];
    assert_eq!(req_headers.get("x-scruplepay-event").unwrap(), "webhook.test");
    assert_eq!(
        req_headers.get("x-scruplepay-delivery").unwrap().to_str().unwrap(),
        delivery_id
    );
    let ts: i64 = req_headers
        .get("x-scruplepay-timestamp")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let sig = req_headers.get("x-scruplepay-sig").unwrap().to_str().unwrap();
    assert!(verify_webhook_signature(&wh_secret, ts, raw_body, sig));

    // Redeliver succeeds
    let (status, _, redeliv) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/v1/stores/{store_id}/webhooks/deliveries/{delivery_id}/redeliver"
                ))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(redeliv["status"], "succeeded");
    assert_eq!(received.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn test_checkout_sse_stream_emits_initial_and_live_updates() {
    let h = TestHarness::new(false).await;
    let (cookie, csrf, store_id) = h.bootstrap_admin().await;
    let (addr1, hash1) = devnet_addr(0x71, ADDR_VERSION_V1);

    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/addresses"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "addresses": [&addr1] }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, inv) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "0.5" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let inv_id = inv["id"].as_str().unwrap().to_string();

    // Serve router on an ephemeral TCP port and open an HTTP SSE client
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = h.router.clone();
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let client = reqwest::Client::new();
    let mut resp = client
        .get(format!("http://{addr}/api/v1/checkout/{inv_id}/events"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    // Read initial snapshot event
    let first_chunk = tokio::time::timeout(std::time::Duration::from_secs(3), resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let first_text = String::from_utf8_lossy(&first_chunk);
    assert!(first_text.contains("event: invoice"));
    assert!(first_text.contains("\"status\":\"new\""));

    // Trigger payment in watcher -> live SSE update should push immediately
    h.gateway.set_history(vec![AddressHistoryItem {
        txid: "tx_sse_1".to_string(),
        direction: "receive".to_string(),
        amount: 50_000_000,
        fee: 300,
        block_height: None,
        timestamp: None,
        confirmations: 0,
        coinbase: false,
        wallet_outputs: vec![AddressHistoryOutput {
            out_index: 0,
            addr_hash: hash1,
            amount: 50_000_000,
        }],
    }]);
    h.watcher().tick().await.unwrap();

    let second_chunk = tokio::time::timeout(std::time::Duration::from_secs(3), resp.chunk())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let second_text = String::from_utf8_lossy(&second_chunk);
    assert!(second_text.contains("event: invoice"));
    assert!(second_text.contains("\"status\":\"processing\""));
}

#[tokio::test]
async fn test_mcp_streamable_http_and_tools() {
    let h = TestHarness::new(false).await;
    let (cookie, csrf, store_id) = h.bootstrap_admin().await;
    let (addr1, _) = devnet_addr(0x81, ADDR_VERSION_V1);

    // Import 1 address
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/addresses"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "addresses": [&addr1] }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // GET /mcp must return 405
    let (status, _, _) = h
        .send(Request::builder().uri("/mcp").body(Body::empty()).unwrap())
        .await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);

    // Create full-scope MCP key and a read-only MCP key
    let (_, _, full_key) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/api-keys"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "label": "MCP Agent",
                        "scopes": ["mcp:access", "store:read", "invoices:read", "invoices:write", "webhooks:manage"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    let mcp_token = full_key["token"].as_str().unwrap().to_string();

    let (_, _, ro_mcp_key) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/api-keys"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "label": "MCP RO",
                        "scopes": ["mcp:access", "store:read"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    let ro_mcp_token = ro_mcp_key["token"].as_str().unwrap().to_string();

    // initialize
    let (status, _, init_res) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(AUTHORIZATION, format!("Bearer {mcp_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "initialize",
                        "params": {}
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(init_res["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init_res["result"]["serverInfo"]["name"], "scruplepay");

    // notifications/initialized -> 202 Accepted
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(AUTHORIZATION, format!("Bearer {mcp_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "method": "notifications/initialized"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);

    // tools/list -> 8 tools
    let (status, _, tools_res) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(AUTHORIZATION, format!("Bearer {mcp_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 2,
                        "method": "tools/list"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tools_res["result"]["tools"].as_array().unwrap().len(), 8);

    // tools/call: create_invoice with read-only key -> JSON-RPC -32003 forbidden
    let (status, _, denied) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(AUTHORIZATION, format!("Bearer {ro_mcp_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 3,
                        "method": "tools/call",
                        "params": {
                            "name": "create_invoice",
                            "arguments": { "amount_xsl": "1" }
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(denied["error"]["code"], -32003);

    // tools/call: create_invoice with full key
    let (status, _, created) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(AUTHORIZATION, format!("Bearer {mcp_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 4,
                        "method": "tools/call",
                        "params": {
                            "name": "create_invoice",
                            "arguments": { "amount_xsl": "0.75", "order_id": "MCP-ORD-1" }
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["result"]["isError"], false);
    let created_inv_id = created["result"]["structuredContent"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    // tools/call: get_invoice & get_node_and_wallet_status
    let (status, _, fetched) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(AUTHORIZATION, format!("Bearer {mcp_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 5,
                        "method": "tools/call",
                        "params": {
                            "name": "get_invoice",
                            "arguments": { "invoice_id": created_inv_id }
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        fetched["result"]["structuredContent"]["order_id"],
        "MCP-ORD-1"
    );

    let (status, _, node_wallet) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/mcp")
                .header(AUTHORIZATION, format!("Bearer {mcp_token}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "jsonrpc": "2.0",
                        "id": 6,
                        "method": "tools/call",
                        "params": {
                            "name": "get_node_and_wallet_status",
                            "arguments": {}
                        }
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        node_wallet["result"]["structuredContent"]["node"]["connected"],
        true
    );
    assert_eq!(
        node_wallet["result"]["structuredContent"]["wallet"]["assigned_addresses"],
        1
    );
}

#[tokio::test]
async fn test_healthz_openapi_and_spa_fallback() {
    let h = TestHarness::new(false).await;

    let (status, _, body) = h
        .send(Request::builder().uri("/healthz").body(Body::empty()).unwrap())
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");

    let (status, _, body) = h
        .send(
            Request::builder()
                .uri("/api/v1/openapi.json")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["openapi"], "3.1.0");

    // Unknown /api/* returns JSON 404 (not SPA index.html)
    let (status, _, body) = h
        .send(
            Request::builder()
                .uri("/api/v1/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "NOT_FOUND");

    // Client-side SPA route falls back to index.html
    let (status, _, body) = h
        .send(
            Request::builder()
                .uri("/i/inv_fake_route")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.as_str().unwrap().contains("SPA"));
}

#[tokio::test]
async fn test_security_audit_regressions_tolerance_reorg_and_concurrent_setup() {
    // 1. Concurrent initial setup: only one caller can succeed (BEGIN IMMEDIATE).
    let h = TestHarness::new(false).await;
    let req1 = Request::builder()
        .method(Method::POST)
        .uri("/api/admin/setup")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "email": "first@example.com",
                "name": "First",
                "password": "first-secure-password-123"
            })
            .to_string(),
        ))
        .unwrap();
    let req2 = Request::builder()
        .method(Method::POST)
        .uri("/api/admin/setup")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "email": "second@example.com",
                "name": "Second",
                "password": "second-secure-password-123"
            })
            .to_string(),
        ))
        .unwrap();

    let (r1, r2) = tokio::join!(h.send(req1), h.send(req2));
    let statuses = [r1.0, r2.0];
    assert_eq!(
        statuses.iter().filter(|&&s| s == StatusCode::CREATED).count(),
        1,
        "exactly one concurrent setup call must succeed: {statuses:?}"
    );
    assert_eq!(
        statuses.iter().filter(|&&s| s == StatusCode::FORBIDDEN).count(),
        1,
        "second concurrent setup call must get 403: {statuses:?}"
    );

    let (cookie, csrf, store_id) = if r1.0 == StatusCode::CREATED {
        (
            extract_cookie_pair(&r1.1).unwrap(),
            r1.2["csrf_token"].as_str().unwrap().to_string(),
            r1.2["store"]["id"].as_str().unwrap().to_string(),
        )
    } else {
        (
            extract_cookie_pair(&r2.1).unwrap(),
            r2.2["csrf_token"].as_str().unwrap().to_string(),
            r2.2["store"]["id"].as_str().unwrap().to_string(),
        )
    };

    // 2. High underpayment_tolerance_grains >= amount_grains MUST NOT settle an unpaid invoice!
    let (addr1, hash1) = devnet_addr(0x91, ADDR_VERSION_V1);
    let (addr2, hash2) = devnet_addr(0x92, ADDR_VERSION_V1);
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/addresses"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "addresses": [&addr1, &addr2] }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/admin/stores/{store_id}"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "required_confirmations": 0,
                        "underpayment_tolerance_grains": 1_000_000_000
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, inv_unpaid) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_grains": 50_000 }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let inv_unpaid_id = inv_unpaid["id"].as_str().unwrap().to_string();

    let watcher = h.watcher();
    watcher.tick().await.unwrap();

    let (_, _, chk_unpaid) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv_unpaid_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(
        chk_unpaid["status"], "new",
        "unpaid invoice must never settle for free when tolerance >= amount"
    );
    assert_eq!(chk_unpaid["received_grains"], 0);

    // 3. Reorged-out confirmed payment on a 2-conf invoice is cleanly evicted + out_index present
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/admin/stores/{store_id}"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "required_confirmations": 2,
                        "underpayment_tolerance_grains": 0
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, inv_reorg) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "1" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let inv_reorg_id = inv_reorg["id"].as_str().unwrap().to_string();
    let _ = hash1;

    // 1-conf payment arrives (2 outputs in same tx -> tests out_index in CheckoutPaymentDto)
    h.gateway.set_history(vec![AddressHistoryItem {
        txid: "tx_reorg_1".to_string(),
        direction: "receive".to_string(),
        amount: 100_000_000,
        fee: 500,
        block_height: Some(105),
        timestamp: Some(Utc::now().timestamp() as u64),
        confirmations: 1,
        coinbase: false,
        wallet_outputs: vec![
            AddressHistoryOutput {
                out_index: 0,
                addr_hash: hash2.clone(),
                amount: 60_000_000,
            },
            AddressHistoryOutput {
                out_index: 1,
                addr_hash: hash2,
                amount: 40_000_000,
            },
        ],
    }]);
    watcher.tick().await.unwrap();

    let (_, _, chk_proc) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv_reorg_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(chk_proc["status"], "processing");
    assert_eq!(chk_proc["payments"].as_array().unwrap().len(), 2);
    assert_eq!(chk_proc["payments"][0]["out_index"], 0);
    assert_eq!(chk_proc["payments"][1]["out_index"], 1);

    // Block gets reorged out completely -> tx vanishes from address_history
    h.gateway.set_history(vec![]);
    watcher.tick().await.unwrap();

    let (_, _, chk_after_reorg) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv_reorg_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(chk_after_reorg["received_grains"], 0);
    assert_eq!(chk_after_reorg["confirmed_grains"], 0);
    assert_eq!(chk_after_reorg["payments"].as_array().unwrap().len(), 0);
}
