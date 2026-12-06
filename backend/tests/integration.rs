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
use scruplepay::auth::totp::{compute_totp_code, current_time_step, decode_totp_secret};
use scruplepay::config::AppConfig;
use scruplepay::core::watcher::PaymentWatcher;
use scruplepay::db::{init_pool, repo};
use scruplepay::error::AppResult;
use scruplepay::scruple::address::format_bech32m_address;
use scruplepay::traits::ScrupleGateway;
use scruplepay::types::{
    AddressHistoryItem, AddressHistoryOutput, DoubleSpendProof, MempoolStats, NodeConnectionConfig,
    NodeMode, NodeStatus, NodeUtxo, Outpoint, ScrupleNetwork, SubmitTxResult, ADDR_VERSION_V1,
    ADDR_VERSION_V2, MIN_RELAY_FEE_PER_BYTE,
};
use scruplepay::webhooks::signing::verify_webhook_signature;

struct MockGatewayState {
    network: ScrupleNetwork,
    seen_hashes: HashSet<String>,
    history: Vec<AddressHistoryItem>,
    dsproofs: Vec<DoubleSpendProof>,
    utxos: Vec<NodeUtxo>,
    submitted_txs: Vec<(String, bool)>,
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
                utxos: Vec::new(),
                submitted_txs: Vec::new(),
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

    fn set_utxos(&self, utxos: Vec<NodeUtxo>) {
        self.inner.lock().unwrap().utxos = utxos;
    }

    fn submitted_txs(&self) -> Vec<(String, bool)> {
        self.inner.lock().unwrap().submitted_txs.clone()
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
        let wanted: HashSet<String> = addr_hashes.iter().map(|h| h.to_ascii_lowercase()).collect();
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

    async fn utxos(&self, addr_hashes: &[String]) -> AppResult<Vec<NodeUtxo>> {
        let wanted: HashSet<String> = addr_hashes.iter().map(|h| h.to_ascii_lowercase()).collect();
        let g = self.inner.lock().unwrap();
        Ok(g.utxos
            .iter()
            .filter(|u| wanted.contains(&u.addr_hash.to_ascii_lowercase()))
            .cloned()
            .collect())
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
        self.inner
            .lock()
            .unwrap()
            .submitted_txs
            .push((tx_hex.to_string(), fast_fluff));
        Ok(SubmitTxResult {
            txid: String::new(), // lets wallet service preserve exact canonical txid from tx builder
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
        std::fs::write(
            static_dir.join("index.html"),
            "<html><body>SPA</body></html>",
        )
        .unwrap();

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
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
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
                .body(Body::from(
                    json!({ "amount_grains": 50_000_000 }).to_string(),
                ))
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
                .body(Body::from(
                    json!({ "amount_xsl": "2.50000001" }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
}

#[tokio::test]
async fn test_watcher_transitions_dsproof_blocking_and_expiry() {
    let h = TestHarness::new(false).await;
    let (cookie, csrf, store_id) = h.bootstrap_admin().await;

    let (addr0, hash0) = devnet_addr(0x50, ADDR_VERSION_V1);
    let (addr1, hash1) = devnet_addr(0x51, ADDR_VERSION_V1);
    let (addr2, hash2) = devnet_addr(0x52, ADDR_VERSION_V1);
    let (addr3, hash3) = devnet_addr(0x53, ADDR_VERSION_V1);

    // Verify bootstrapped store defaults to required_confirmations = 0
    let (status, _, initial_store) = h
        .send(
            Request::builder()
                .uri(format!("/api/admin/stores/{store_id}"))
                .header(COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        initial_store["required_confirmations"], 0,
        "bootstrapped store must default to 0 confirmations"
    );

    // Verify newly created store via POST /api/admin/stores also defaults to required_confirmations = 0
    let (status, _, extra_store) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/stores")
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "name": "Zero Conf Default Store" }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(
        extra_store["required_confirmations"], 0,
        "newly created store must default to 0 confirmations"
    );

    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/addresses"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "addresses": [&addr0, &addr1, &addr2, &addr3] }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    // 1. Default 0-conf instant settlement on clean mempool payment
    let (status, _, inv0) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "0.75" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(inv0["required_confirmations"], 0);
    let inv0_id = inv0["id"].as_str().unwrap().to_string();

    h.gateway.set_history(vec![AddressHistoryItem {
        txid: "tx_zero_conf_clean".to_string(),
        direction: "receive".to_string(),
        amount: 75_000_000,
        fee: 500,
        block_height: None,
        timestamp: None,
        confirmations: 0,
        coinbase: false,
        wallet_outputs: vec![AddressHistoryOutput {
            out_index: 0,
            addr_hash: hash0,
            amount: 75_000_000,
        }],
    }]);

    let watcher = h.watcher();
    watcher.tick().await.unwrap();

    let (status, _, chk0) = h
        .send(
            Request::builder()
                .uri(format!("/api/v1/checkout/{inv0_id}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        chk0["status"], "settled",
        "clean 0-conf mempool payment must settle immediately by default"
    );
    assert_eq!(chk0["required_confirmations"], 0);
    assert_eq!(chk0["received_grains"], 75_000_000);
    assert_eq!(chk0["confirmed_grains"], 75_000_000);
    assert_eq!(chk0["double_spend_detected"], false);
    assert!(chk0["paid_at"].is_string());
    assert!(chk0["settled_at"].is_string());

    // 2. 0-conf double-spend blocking STILL blocks settlement on default 0-conf store!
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
    assert_eq!(inv2["required_confirmations"], 0);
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
            addr_hash: hash1.clone(),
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
    assert_eq!(
        chk2["status"], "processing",
        "0-conf dsproof MUST block settlement"
    );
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
            addr_hash: hash1,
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

    // 3. Explicit 1-conf invoice: new -> processing -> settled
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!("/api/admin/stores/{store_id}"))
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "required_confirmations": 1 }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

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
    assert_eq!(inv1["required_confirmations"], 1);
    let inv1_id = inv1["id"].as_str().unwrap().to_string();

    // Mempool tx arrives (0 confs) -> processing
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
            addr_hash: hash2.clone(),
            amount: 100_000_000,
        }],
    }]);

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
            addr_hash: hash2,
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

    // 4. Expiry and late-payment grace window (expired -> invalid paid_after_expiry)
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
    assert_eq!(
        req_headers.get("x-scruplepay-event").unwrap(),
        "webhook.test"
    );
    assert_eq!(
        req_headers
            .get("x-scruplepay-delivery")
            .unwrap()
            .to_str()
            .unwrap(),
        delivery_id
    );
    let ts: i64 = req_headers
        .get("x-scruplepay-timestamp")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let sig = req_headers
        .get("x-scruplepay-sig")
        .unwrap()
        .to_str()
        .unwrap();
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
    assert!(second_text.contains("\"status\":\"settled\""));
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
        .send(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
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
    assert_eq!(
        body["components"]["schemas"]["InvoiceResponse"]["properties"]["required_confirmations"]
            ["default"],
        0
    );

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
        statuses
            .iter()
            .filter(|&&s| s == StatusCode::CREATED)
            .count(),
        1,
        "exactly one concurrent setup call must succeed: {statuses:?}"
    );
    assert_eq!(
        statuses
            .iter()
            .filter(|&&s| s == StatusCode::FORBIDDEN)
            .count(),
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
                .body(Body::from(
                    json!({ "addresses": [&addr1, &addr2] }).to_string(),
                ))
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

#[tokio::test]
async fn test_totp_2fa_full_lifecycle_replay_protection_and_recovery_codes() {
    let h = TestHarness::new(false).await;
    let (cookie, csrf, _store_id) = h.bootstrap_admin().await;

    // 1. Initial 2FA status is disabled
    let (status, _, status_body) = h
        .send(
            Request::builder()
                .uri("/api/admin/account/2fa")
                .header(COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(status_body["totp_enabled"], false);
    assert_eq!(status_body["remaining_recovery_codes"], 0);
    assert_eq!(status_body["has_pending_setup"], false);

    // Enabling before setup fails with 400 TOTP_NOT_PENDING
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/account/2fa/enable")
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "code": "123456" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "TOTP_NOT_PENDING");

    // 2. Start 2FA setup
    let (status, _, setup_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/account/2fa/setup")
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "2fa setup failed: {setup_body}");
    let secret_b32 = setup_body["secret_base32"].as_str().unwrap().to_string();
    let otpauth_uri = setup_body["otpauth_uri"].as_str().unwrap();
    assert!(otpauth_uri.starts_with("otpauth://totp/ScruplePay:admin@example.com?secret="));
    assert_eq!(setup_body["digits"], 6);
    assert_eq!(setup_body["period_secs"], 30);

    // Wrong 6-digit code fails with 401 TOTP_INVALID
    let secret_bytes = decode_totp_secret(&secret_b32).unwrap();
    let step_now = current_time_step();
    let code_now = compute_totp_code(&secret_bytes, step_now).unwrap();
    let bad_code = if code_now == "000000" {
        "999999"
    } else {
        "000000"
    };

    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/account/2fa/enable")
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "code": bad_code }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "TOTP_INVALID");

    // 3. Confirm 2FA with valid current TOTP code -> returns 10 recovery codes ONCE
    let (status, _, enable_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/account/2fa/enable")
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "code": code_now }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "2fa enable failed: {enable_body}");
    assert_eq!(enable_body["totp_enabled"], true);
    let recovery_codes: Vec<String> = enable_body["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(recovery_codes.len(), 10);

    // /api/admin/auth/me reflects totp_enabled = true and recovery_codes_remaining = 10
    let (status, _, me_body) = h
        .send(
            Request::builder()
                .uri("/api/admin/auth/me")
                .header(COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(me_body["user"]["totp_enabled"], true);
    assert_eq!(me_body["recovery_codes_remaining"], 10);

    // Calling setup when already enabled -> 409 TOTP_ALREADY_ENABLED
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/account/2fa/setup")
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "TOTP_ALREADY_ENABLED");

    // 4. Login now issues 2FA challenge with NO session cookie
    let (status, login_headers, login_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login")
                .header("x-forwarded-for", "198.51.100.1")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "admin@example.com",
                        "password": "super-secure-password-123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(login_body["requires_2fa"], true);
    assert_eq!(login_body["expires_in_secs"], 300);
    assert!(
        extract_cookie_pair(&login_headers).is_none(),
        "2FA-enabled login must NOT set session cookie before 2FA verification"
    );
    let challenge1 = login_body["challenge_token"].as_str().unwrap().to_string();

    // 5. Anti-replay: re-submitting `code_now` (same step as enable) MUST be rejected!
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login/2fa")
                .header("x-forwarded-for", "198.51.100.1")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "challenge_token": challenge1, "code": code_now }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "TOTP_INVALID");

    // 6. Submitting step_now + 1 (within ±1 drift window) succeeds and sets session cookie!
    let code_next = compute_totp_code(&secret_bytes, step_now + 1).unwrap();
    let (status, login2fa_headers, login2fa_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login/2fa")
                .header("x-forwarded-for", "198.51.100.1")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "challenge_token": challenge1, "code": code_next }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "login/2fa failed: {login2fa_body}");
    assert!(extract_cookie_pair(&login2fa_headers).is_some());
    assert_eq!(login2fa_body["used_recovery_code"], false);
    assert_eq!(login2fa_body["remaining_recovery_codes"], 10);

    // Reusing the same challenge token fails with 401 AUTH_CHALLENGE_EXPIRED
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login/2fa")
                .header("x-forwarded-for", "198.51.100.1")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "challenge_token": challenge1, "code": code_next }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "AUTH_CHALLENGE_EXPIRED");

    // 7. Recovery code login succeeds once and cannot be reused
    let (_, _, login2) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login")
                .header("x-forwarded-for", "198.51.100.2")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "admin@example.com",
                        "password": "super-secure-password-123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    let challenge2 = login2["challenge_token"].as_str().unwrap().to_string();

    let (status, rc_headers, rc_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login/2fa")
                .header("x-forwarded-for", "198.51.100.2")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "challenge_token": challenge2,
                        "code": recovery_codes[0].to_lowercase()
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "recovery code login failed: {rc_body}"
    );
    assert!(extract_cookie_pair(&rc_headers).is_some());
    assert_eq!(rc_body["used_recovery_code"], true);
    assert_eq!(rc_body["remaining_recovery_codes"], 9);

    // Reusing the same recovery code on a new challenge MUST fail (attempt 1 of 5)
    let (_, _, login3) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login")
                .header("x-forwarded-for", "198.51.100.3")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "admin@example.com",
                        "password": "super-secure-password-123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    let challenge3 = login3["challenge_token"].as_str().unwrap().to_string();

    for attempt_idx in 0..5 {
        let ip = format!("198.51.100.{}", 30 + attempt_idx);
        let (status, _, err) = h
            .send(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/admin/auth/login/2fa")
                    .header("x-forwarded-for", ip)
                    .header(CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "challenge_token": challenge3, "code": recovery_codes[0] })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(err["error"]["code"], "TOTP_INVALID");
    }

    // 6th attempt on the same challenge MUST fail with AUTH_CHALLENGE_EXPIRED (max 5 attempts)
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login/2fa")
                .header("x-forwarded-for", "198.51.100.39")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "challenge_token": challenge3, "code": recovery_codes[1] }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "AUTH_CHALLENGE_EXPIRED");

    // 8. Regenerate recovery codes requires live TOTP (rejects recovery code)
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/account/2fa/recovery-codes/regenerate")
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "password": "super-secure-password-123",
                        "code": recovery_codes[1]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "TOTP_REQUIRED");

    // 9. Disable 2FA with valid password + unused recovery code
    let (status, _, disable_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/account/2fa/disable")
                .header(COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "password": "super-secure-password-123",
                        "code": recovery_codes[1]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "disable 2fa failed: {disable_body}");
    assert_eq!(disable_body["totp_enabled"], false);

    // Direct login now succeeds without 2FA challenge
    let (status, direct_headers, direct_body) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login")
                .header("x-forwarded-for", "198.51.100.4")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "admin@example.com",
                        "password": "super-secure-password-123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(direct_body["requires_2fa"], false);
    assert!(extract_cookie_pair(&direct_headers).is_some());
}

#[tokio::test]
async fn test_hot_wallet_lifecycle_hd_invoices_2fa_enforced_send_and_import() {
    let h = TestHarness::new(false).await;
    let (owner_cookie, owner_csrf, store_id) = h.bootstrap_admin().await;

    // Create a non-owner manager user on this store to verify Owner-only enforcement.
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/users")
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "manager@example.com",
                        "name": "Store Manager",
                        "password": "manager-secure-password-123",
                        "role": "user"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/members"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": "manager@example.com", "role": "manager" }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);

    let (status, mgr_headers, mgr_login) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/auth/login")
                .header("x-forwarded-for", "198.51.100.10")
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "manager@example.com",
                        "password": "manager-secure-password-123"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let mgr_cookie = extract_cookie_pair(&mgr_headers).unwrap();
    let mgr_csrf = mgr_login["csrf_token"].as_str().unwrap().to_string();

    // 1. Switching to hot_wallet before initialization fails with 400 HOT_WALLET_NOT_INITIALIZED
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::PUT)
                .uri(format!("/api/admin/stores/{store_id}/wallet"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "wallet_mode": "hot_wallet" }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "HOT_WALLET_NOT_INITIALIZED");

    // 2. Non-owner manager cannot create hot wallet -> 403
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/hot/create"))
                .header(COOKIE, &mgr_cookie)
                .header("x-csrf-token", &mgr_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "activate": true }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. Owner creates hot wallet -> returns 24-word BIP-39 mnemonic ONCE
    let (status, _, created_hw) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/hot/create"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "activate": true }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "hot create failed: {created_hw}"
    );
    let mnemonic = created_hw["mnemonic"].as_str().unwrap().to_string();
    assert_eq!(mnemonic.split_whitespace().count(), 24);
    let first_addr = created_hw["first_address"].as_str().unwrap().to_string();
    let first_hash = created_hw["addr_hash"].as_str().unwrap().to_string();
    assert!(first_addr.starts_with("dxsl1p"));
    assert_eq!(created_hw["wallet_mode"], "hot_wallet");
    assert_eq!(created_hw["mnemonic_backed_up"], false);

    // Confirm backup
    let (status, _, backup_res) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/api/admin/stores/{store_id}/wallet/hot/confirm-backup"
                ))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(backup_res["mnemonic_backed_up"], true);

    // 4. Automatic HD invoice address allocation (no manual address imports!)
    let (status, _, inv1) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "1.5" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "hot invoice 1 failed: {inv1}");
    assert_eq!(inv1["payment_address"], first_addr);

    let (status, _, inv2) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/v1/stores/{store_id}/invoices"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "amount_xsl": "2.0" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "hot invoice 2 failed: {inv2}");
    let inv2_addr = inv2["payment_address"].as_str().unwrap().to_string();
    let inv2_hash = inv2["payment_addr_hash"].as_str().unwrap().to_string();
    assert_ne!(inv2_addr, first_addr);
    assert!(inv2_addr.starts_with("dxsl1p"));

    // Generate manual receive address -> hd_index 4
    let (status, _, rec_gen) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/receive"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "label": "Treasury" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "receive gen failed: {rec_gen}");
    assert_eq!(rec_gen["hd_index"], 4);
    assert_eq!(rec_gen["label"], "Treasury");
    assert!(rec_gen["payment_uri"]
        .as_str()
        .unwrap()
        .starts_with("scruple:dxsl1p"));

    // 5. Seed mock UTXOs (1 mature 5 XSL on index 0, 1 immature 1 XSL coinbase on index 2)
    h.gateway.set_utxos(vec![
        NodeUtxo {
            outpoint: Outpoint {
                height: 50,
                tx_index: 0,
                out_index: 0,
            },
            txid: "11".repeat(32),
            addr_version: ADDR_VERSION_V1,
            addr_hash: first_hash.clone(),
            amount: 500_000_000,
            is_coinbase: false,
            mature: true,
        },
        NodeUtxo {
            outpoint: Outpoint {
                height: 100,
                tx_index: 0,
                out_index: 0,
            },
            txid: "22".repeat(32),
            addr_version: ADDR_VERSION_V1,
            addr_hash: inv2_hash.clone(),
            amount: 100_000_000,
            is_coinbase: true,
            mature: false,
        },
    ]);

    let (status, _, bal) = h
        .send(
            Request::builder()
                .uri(format!("/api/admin/stores/{store_id}/wallet/balance"))
                .header(COOKIE, &owner_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "balance failed: {bal}");
    assert_eq!(bal["can_send"], true);
    assert_eq!(bal["confirmed_spendable_grains"], 500_000_000);
    assert_eq!(bal["immature_grains"], 100_000_000);
    assert_eq!(bal["spendable_utxo_count"], 1);
    assert_eq!(bal["utxo_count"], 2);

    let (recipient_addr, recipient_hash) = devnet_addr(0xAB, ADDR_VERSION_V1);

    // Fee estimate works cleanly
    let (status, _, est) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/estimate-fee"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "recipient_address": recipient_addr,
                        "amount_xsl": "1.25",
                        "fee_rate_grains_per_byte": 2
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "estimate-fee failed: {est}");
    assert!(est["tx_bytes"].as_u64().unwrap() > 260);
    assert_eq!(est["has_change"], true);
    assert!(est["max_sendable_grains"].as_u64().unwrap() > 499_000_000);

    // 6. Send Security Gates:
    // Gate A: Manager cannot send -> 403
    let (status, _, _) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/send"))
                .header(COOKIE, &mgr_cookie)
                .header("x-csrf-token", &mgr_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "recipient_address": recipient_addr,
                        "amount_xsl": "1.25",
                        "totp_code": "123456"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Gate B: Owner without 2FA enabled -> 403 TOTP_SETUP_REQUIRED
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/send"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "recipient_address": recipient_addr,
                        "amount_xsl": "1.25",
                        "totp_code": "123456"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(err["error"]["code"], "TOTP_SETUP_REQUIRED");

    // Enable 2FA for Owner
    let (_, _, setup2fa) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/account/2fa/setup")
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
    let secret_b32 = setup2fa["secret_base32"].as_str().unwrap().to_string();
    let secret_bytes = decode_totp_secret(&secret_b32).unwrap();
    let step_now = current_time_step();
    let code_enable = compute_totp_code(&secret_bytes, step_now).unwrap();

    let (status, _, enable2fa) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/account/2fa/enable")
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "code": code_enable }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let recovery_code_0 = enable2fa["recovery_codes"][0].as_str().unwrap().to_string();

    // Gate C: Recovery code MUST NOT bypass live TOTP on send -> 400 TOTP_REQUIRED
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/send"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "recipient_address": recipient_addr,
                        "amount_xsl": "1.25",
                        "totp_code": recovery_code_0
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "TOTP_REQUIRED");

    // Gate D: Replayed TOTP code (same step used to enable 2FA) -> 401 TOTP_INVALID
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/send"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "recipient_address": recipient_addr,
                        "amount_xsl": "1.25",
                        "totp_code": code_enable
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(err["error"]["code"], "TOTP_INVALID");

    // 7. Valid live TOTP code (step_now + 1) -> signs with real SQIsign Level 1 and broadcasts!
    let code_send = compute_totp_code(&secret_bytes, step_now + 1).unwrap();
    let (status, _, send_res) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/send"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "recipient_address": recipient_addr,
                        "amount_xsl": "1.25",
                        "fee_rate_grains_per_byte": 2,
                        "fast_fluff": true,
                        "note": "Cold vault sweep",
                        "totp_code": code_send
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "hot send failed: {send_res}");
    let broadcast_txid = send_res["txid"].as_str().unwrap().to_string();
    assert_eq!(broadcast_txid.len(), 64);
    assert_eq!(send_res["amount_grains"], 125_000_000);
    assert_eq!(send_res["fast_fluff"], true);
    let fee_paid = send_res["fee_grains"].as_u64().unwrap();
    let change_ret = send_res["change_grains"].as_u64().unwrap();
    assert_eq!(125_000_000 + fee_paid + change_ret, 500_000_000);

    let submitted = h.gateway.submitted_txs();
    assert_eq!(submitted.len(), 1);
    assert!(
        submitted[0].1,
        "fast_fluff flag must propagate to submit_tx"
    );

    // Balance now locks the spent UTXO and reflects pending outgoing + pending change
    let (_, _, bal_after) = h
        .send(
            Request::builder()
                .uri(format!("/api/admin/stores/{store_id}/wallet/balance"))
                .header(COOKIE, &owner_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(bal_after["confirmed_spendable_grains"], 0);
    assert_eq!(bal_after["pending_outgoing_grains"], 125_000_000 + fee_paid);
    assert_eq!(bal_after["unconfirmed_incoming_grains"], change_ret);

    // Transaction history includes the outgoing broadcast with note & recipient
    let (status, _, tx_list) = h
        .send(
            Request::builder()
                .uri(format!("/api/admin/stores/{store_id}/wallet/transactions"))
                .header(COOKIE, &owner_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let tx_items = tx_list["items"].as_array().unwrap();
    assert_eq!(tx_items.len(), 1);
    assert_eq!(tx_items[0]["txid"], broadcast_txid);
    assert_eq!(tx_items[0]["direction"], "send");
    assert_eq!(tx_items[0]["amount_grains"], -125_000_000);
    assert_eq!(tx_items[0]["note"], "Cold vault sweep");
    assert_eq!(tx_items[0]["status"], "pending");

    // Before PaymentWatcher::tick() runs, if the broadcast is already confirmed on-chain
    // and the change UTXO is in `utxos`, balance must NOT double-count change or inflate pending_outgoing!
    let change_row = repo::list_hot_wallet_addresses(&h.state.db, &store_id, Some(true))
        .await
        .unwrap()
        .pop()
        .expect("change address cached");
    h.gateway.set_utxos(vec![NodeUtxo {
        outpoint: Outpoint {
            height: 101,
            tx_index: 1,
            out_index: 1,
        },
        txid: broadcast_txid.clone(),
        addr_version: ADDR_VERSION_V1,
        addr_hash: change_row.addr_hash.clone(),
        amount: change_ret,
        is_coinbase: false,
        mature: true,
    }]);
    h.gateway.set_history(vec![AddressHistoryItem {
        txid: broadcast_txid.clone(),
        direction: "send".to_string(),
        amount: -125_000_000,
        fee: fee_paid,
        block_height: Some(101),
        timestamp: Some(Utc::now().timestamp() as u64),
        confirmations: 1,
        coinbase: false,
        wallet_outputs: vec![
            AddressHistoryOutput {
                out_index: 0,
                addr_hash: recipient_hash,
                amount: 125_000_000,
            },
            AddressHistoryOutput {
                out_index: 1,
                addr_hash: change_row.addr_hash.clone(),
                amount: change_ret,
            },
        ],
    }]);

    let (_, _, bal_confirmed_pre_tick) = h
        .send(
            Request::builder()
                .uri(format!("/api/admin/stores/{store_id}/wallet/balance"))
                .header(COOKIE, &owner_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(
        bal_confirmed_pre_tick["confirmed_spendable_grains"],
        change_ret
    );
    assert_eq!(bal_confirmed_pre_tick["pending_outgoing_grains"], 0);
    assert_eq!(bal_confirmed_pre_tick["unconfirmed_incoming_grains"], 0);
    assert_eq!(bal_confirmed_pre_tick["total_grains"], change_ret);

    // Send Max fee estimate & Send Max sweep using `send_max: true`
    let (status, _, max_est) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store_id}/wallet/estimate-fee"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "recipient_address": recipient_addr,
                        "send_max": true,
                        "fee_rate_grains_per_byte": 1
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "send_max estimate failed: {max_est}"
    );
    assert_eq!(max_est["has_change"], false);
    assert_eq!(max_est["change_grains"], 0);
    assert_eq!(
        max_est["max_sendable_grains"].as_u64().unwrap() + max_est["fee_grains"].as_u64().unwrap(),
        change_ret
    );

    // PaymentWatcher confirms the pending broadcast once node reports confirmations >= 1
    h.watcher().tick().await.unwrap();

    let pending_left = repo::list_pending_wallet_broadcasts(&h.state.db, Some(&store_id))
        .await
        .unwrap();
    assert!(
        pending_left.is_empty(),
        "watcher must mark confirmed wallet_broadcasts as confirmed"
    );

    // 8. Hot Wallet Import + Gap Scan on a second store
    let (status, _, store2) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri("/api/admin/stores")
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "name": "Restored Store" }).to_string()))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED);
    let store2_id = store2["id"].as_str().unwrap().to_string();

    // Invalid mnemonic rejected with 400 INVALID_MNEMONIC
    let (status, _, err) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store2_id}/wallet/hot/import"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "mnemonic": "not a valid bip39 phrase at all" }).to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"]["code"], "INVALID_MNEMONIC");

    // Mark receive indices 0 and 2 as seen on-chain -> gap scan must restore both & advance next_receive_index to 4!
    h.gateway.mark_seen(&first_hash);
    h.gateway.mark_seen(&inv2_hash);

    let (status, _, imp) = h
        .send(
            Request::builder()
                .method(Method::POST)
                .uri(format!("/api/admin/stores/{store2_id}/wallet/hot/import"))
                .header(COOKIE, &owner_cookie)
                .header("x-csrf-token", &owner_csrf)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "mnemonic": mnemonic,
                        "activate": true,
                        "gap_limit": 5
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "hot import failed: {imp}");
    assert_eq!(imp["first_address"], first_addr);
    assert_eq!(imp["discovered_receive_count"], 2);
    assert_eq!(imp["discovered_change_count"], 0);
    assert_eq!(imp["mnemonic_backed_up"], true);

    let (_, _, w2) = h
        .send(
            Request::builder()
                .uri(format!("/api/admin/stores/{store2_id}/wallet"))
                .header(COOKIE, &owner_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
    assert_eq!(w2["wallet_mode"], "hot_wallet");
    assert_eq!(w2["hot_wallet_initialized"], true);
    assert_eq!(w2["hot_wallet_next_receive_index"], 4);
}
