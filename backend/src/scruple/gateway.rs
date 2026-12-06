//! Production `ScrupleGateway` implementation backed by Scruple's HTTP/1.1 JSON-RPC daemon.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::RwLock;

use crate::error::{AppError, AppResult};
use crate::scruple::rpc::{normalize_rpc_url, ScrupleRpcClient};
use crate::traits::ScrupleGateway;
use crate::types::{
    AddressHistoryItem, AddressHistoryOutput, DoubleSpendProof, MempoolStats,
    NodeConnectionConfig, NodeStatus, NodeUtxo, ScrupleNetwork, SubmitTxResult, DUST_FLOOR_GRAINS,
    GRAINS_PER_XSL,
};

/// Maximum number of address hashes accepted per Scruple `seen_addresses` / `address_history` call
/// (`MAX_ADDR_HASH_FILTER` in upstream `scruple/src/rpc.rs`).
pub const MAX_ADDR_HASH_FILTER: usize = 1_000;

/// Maximum page size allowed by Scruple `address_history` (`MAX_ADDRESS_HISTORY_LIMIT`).
pub const MAX_ADDRESS_HISTORY_LIMIT: usize = 1_000;

/// Safety bound on pagination iterations per address-hash chunk.
const MAX_HISTORY_PAGES_PER_CHUNK: usize = 100;

#[derive(Debug, Deserialize)]
struct WireChainInfo {
    height: u64,
    header_height: u64,
    tip_hash: String,
    mempool_len: usize,
    mempool_bytes: usize,
    utxo_count: usize,
    pruned_below_height: u64,
    connected_peers: usize,
    #[serde(default)]
    network: String,
    #[serde(default)]
    coinbase_maturity: u64,
    #[serde(default)]
    block_reward: u64,
    #[serde(default)]
    dust_floor: u64,
    #[serde(default)]
    txindex: bool,
    #[serde(default)]
    clock_skew_warnings: u64,
    #[serde(default)]
    dsproof_count: usize,
}

#[derive(Debug, Deserialize)]
struct WireHistoryOutput {
    out_index: u32,
    addr_hash: String,
    amount: u64,
}

#[derive(Debug, Deserialize)]
struct WireAddressHistoryEntry {
    txid: String,
    direction: String,
    amount: i64,
    fee: u64,
    block_height: Option<u64>,
    timestamp: Option<u64>,
    confirmations: u64,
    coinbase: bool,
    #[serde(default)]
    wallet_outputs: Vec<WireHistoryOutput>,
}

struct GatewayInner {
    config: NodeConnectionConfig,
    client: Arc<ScrupleRpcClient>,
}

pub struct RpcScrupleGateway {
    inner: RwLock<GatewayInner>,
    timeouts: Option<(Duration, Duration)>,
}

impl RpcScrupleGateway {
    pub fn new(config: NodeConnectionConfig) -> Self {
        let client = Arc::new(ScrupleRpcClient::new(config.clone()));
        Self {
            inner: RwLock::new(GatewayInner { config, client }),
            timeouts: None,
        }
    }

    pub fn with_timeouts(
        config: NodeConnectionConfig,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Self {
        let client = Arc::new(ScrupleRpcClient::with_timeouts(
            config.clone(),
            connect_timeout,
            request_timeout,
        ));
        Self {
            inner: RwLock::new(GatewayInner { config, client }),
            timeouts: Some((connect_timeout, request_timeout)),
        }
    }

    async fn snapshot(&self) -> (Arc<ScrupleRpcClient>, ScrupleNetwork) {
        let guard = self.inner.read().await;
        (Arc::clone(&guard.client), guard.config.network)
    }

    fn build_client(&self, config: NodeConnectionConfig) -> Arc<ScrupleRpcClient> {
        match self.timeouts {
            Some((connect, request)) => {
                Arc::new(ScrupleRpcClient::with_timeouts(config, connect, request))
            }
            None => Arc::new(ScrupleRpcClient::new(config)),
        }
    }
}

/// Normalize, validate (64 lowercase hex chars), and deduplicate `addr_hash`es while preserving
/// deterministic order.
fn normalize_and_dedup_addr_hashes(addr_hashes: &[String]) -> AppResult<Vec<String>> {
    let mut seen = HashSet::with_capacity(addr_hashes.len());
    let mut unique = Vec::with_capacity(addr_hashes.len());
    for raw in addr_hashes {
        let trimmed = raw.trim();
        if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(AppError::bad_request(
                "INVALID_ADDR_HASH",
                format!(
                    "invalid Scruple addr_hash (expected 64 hex chars, got length {})",
                    trimmed.len()
                ),
            ));
        }
        let lower = trimmed.to_ascii_lowercase();
        if seen.insert(lower.clone()) {
            unique.push(lower);
        }
    }
    Ok(unique)
}

#[async_trait]
impl ScrupleGateway for RpcScrupleGateway {
    async fn get_node_status(&self) -> NodeStatus {
        let (client, configured_network) = self.snapshot().await;
        match client.call::<WireChainInfo>("info", json!({})).await {
            Ok(info) => {
                let reported_network = if info.network.trim().is_empty() {
                    configured_network.as_str().to_string()
                } else {
                    info.network.trim().to_ascii_lowercase()
                };

                let synced = if reported_network == "devnet" {
                    info.height >= info.header_height
                } else {
                    info.header_height > 0 && info.height >= info.header_height
                };

                let last_error = if reported_network != configured_network.as_str() {
                    Some(format!(
                        "network mismatch: node reports '{reported_network}', but ScruplePay is configured for '{}'",
                        configured_network.as_str()
                    ))
                } else {
                    None
                };

                NodeStatus {
                    connected: true,
                    synced,
                    network: reported_network,
                    height: info.height,
                    header_height: info.header_height,
                    tip_hash: info.tip_hash.to_ascii_lowercase(),
                    mempool_len: info.mempool_len,
                    mempool_bytes: info.mempool_bytes,
                    utxo_count: info.utxo_count,
                    connected_peers: info.connected_peers,
                    txindex: info.txindex,
                    dust_floor: if info.dust_floor == 0 {
                        DUST_FLOOR_GRAINS
                    } else {
                        info.dust_floor
                    },
                    block_reward: if info.block_reward == 0 {
                        GRAINS_PER_XSL
                    } else {
                        info.block_reward
                    },
                    coinbase_maturity: info.coinbase_maturity,
                    dsproof_count: info.dsproof_count,
                    clock_skew_warnings: info.clock_skew_warnings,
                    pruned_below_height: info.pruned_below_height,
                    last_error,
                }
            }
            Err(err) => NodeStatus::disconnected(configured_network, err.to_string()),
        }
    }

    async fn current_network(&self) -> ScrupleNetwork {
        self.inner.read().await.config.network
    }

    async fn update_connection(&self, config: NodeConnectionConfig) -> AppResult<NodeStatus> {
        let _ = normalize_rpc_url(&config.rpc_url)?;
        let new_client = self.build_client(config.clone());
        {
            let mut guard = self.inner.write().await;
            guard.config = config;
            guard.client = new_client;
        }
        Ok(self.get_node_status().await)
    }

    async fn seen_addresses(&self, addr_hashes: &[String]) -> AppResult<HashSet<String>> {
        let unique = normalize_and_dedup_addr_hashes(addr_hashes)?;
        if unique.is_empty() {
            return Ok(HashSet::new());
        }

        let (client, _) = self.snapshot().await;
        let mut result = HashSet::new();

        for chunk in unique.chunks(MAX_ADDR_HASH_FILTER) {
            let batch: Vec<String> = client
                .call("seen_addresses", json!({ "addr_hashes": chunk }))
                .await?;
            for h in batch {
                result.insert(h.trim().to_ascii_lowercase());
            }
        }

        Ok(result)
    }

    async fn address_history(
        &self,
        addr_hashes: &[String],
        include_mempool: bool,
    ) -> AppResult<Vec<AddressHistoryItem>> {
        let unique = normalize_and_dedup_addr_hashes(addr_hashes)?;
        if unique.is_empty() {
            return Ok(Vec::new());
        }

        let (client, _) = self.snapshot().await;
        let mut items: Vec<AddressHistoryItem> = Vec::new();
        let mut by_txid: HashMap<String, usize> = HashMap::new();

        for chunk in unique.chunks(MAX_ADDR_HASH_FILTER) {
            let mut offset: usize = 0;

            for _page_idx in 0..MAX_HISTORY_PAGES_PER_CHUNK {
                let page: Vec<WireAddressHistoryEntry> = client
                    .call(
                        "address_history",
                        json!({
                            "addr_hashes": chunk,
                            "include_mempool": include_mempool,
                            "limit": MAX_ADDRESS_HISTORY_LIMIT,
                            "offset": offset,
                        }),
                    )
                    .await?;

                let page_len = page.len();
                for entry in page {
                    let txid = entry.txid.trim().to_ascii_lowercase();
                    let mapped_outputs: Vec<AddressHistoryOutput> = entry
                        .wallet_outputs
                        .into_iter()
                        .map(|o| AddressHistoryOutput {
                            out_index: o.out_index,
                            addr_hash: o.addr_hash.trim().to_ascii_lowercase(),
                            amount: o.amount,
                        })
                        .collect();

                    if let Some(&existing_idx) = by_txid.get(&txid) {
                        let existing = &mut items[existing_idx];
                        if entry.confirmations > existing.confirmations {
                            existing.confirmations = entry.confirmations;
                        }
                        if existing.block_height.is_none() && entry.block_height.is_some() {
                            existing.block_height = entry.block_height;
                        }
                        if existing.timestamp.is_none() && entry.timestamp.is_some() {
                            existing.timestamp = entry.timestamp;
                        }
                        for out in mapped_outputs {
                            if !existing.wallet_outputs.iter().any(|e| {
                                e.out_index == out.out_index && e.addr_hash == out.addr_hash
                            }) {
                                existing.wallet_outputs.push(out);
                            }
                        }
                    } else {
                        let idx = items.len();
                        by_txid.insert(txid.clone(), idx);
                        items.push(AddressHistoryItem {
                            txid,
                            direction: entry.direction,
                            amount: entry.amount,
                            fee: entry.fee,
                            block_height: entry.block_height,
                            timestamp: entry.timestamp,
                            confirmations: entry.confirmations,
                            coinbase: entry.coinbase,
                            wallet_outputs: mapped_outputs,
                        });
                    }
                }

                if page_len < MAX_ADDRESS_HISTORY_LIMIT {
                    break;
                }
                offset += page_len;
            }
        }

        // Preserve Scruple's ordering across merged chunks: mempool entries first (block_height: None),
        // then confirmed blocks newest-to-oldest (highest block_height first), tie-broken by txid.
        items.sort_by(|a, b| match (a.block_height, b.block_height) {
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (Some(ha), Some(hb)) => hb.cmp(&ha).then_with(|| a.txid.cmp(&b.txid)),
            (None, None) => a.txid.cmp(&b.txid),
        });

        Ok(items)
    }

    async fn dsproofs(&self) -> AppResult<Vec<DoubleSpendProof>> {
        let (client, _) = self.snapshot().await;
        let proofs: Vec<DoubleSpendProof> = client.call("dsproofs", json!({})).await?;
        Ok(proofs
            .into_iter()
            .map(|p| DoubleSpendProof {
                outpoint: p.outpoint,
                original_txid: p.original_txid.trim().to_ascii_lowercase(),
                conflicting_txid: p.conflicting_txid.trim().to_ascii_lowercase(),
            })
            .collect())
    }

    async fn utxos(&self, _addr_hashes: &[String]) -> AppResult<Vec<NodeUtxo>> {
        Err(AppError::service_unavailable(
            "NOT_IMPLEMENTED",
            "ScrupleGateway::utxos is scheduled for Phase B (scruple-tx)",
        ))
    }

    async fn mempool_fee_rate(&self) -> AppResult<MempoolStats> {
        Err(AppError::service_unavailable(
            "NOT_IMPLEMENTED",
            "ScrupleGateway::mempool_fee_rate is scheduled for Phase B (scruple-tx)",
        ))
    }

    async fn submit_tx(&self, _tx_hex: &str, _fast_fluff: bool) -> AppResult<SubmitTxResult> {
        Err(AppError::service_unavailable(
            "NOT_IMPLEMENTED",
            "ScrupleGateway::submit_tx is scheduled for Phase B (scruple-tx)",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    use crate::types::NodeMode;

    type MockHandler =
        Arc<dyn Fn(String, serde_json::Value) -> serde_json::Value + Send + Sync>;

    async fn spawn_mock_scruple_rpc(
        expected_cookie: &'static str,
        handler: MockHandler,
    ) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}");

        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut reader = BufReader::new(&mut socket);
                    let mut req_line = String::new();
                    if reader.read_line(&mut req_line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let mut content_len = 0usize;
                    let mut cookie = String::new();
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        if line == "\r\n" || line == "\n" {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse().unwrap_or(0);
                            } else if k.trim().eq_ignore_ascii_case("x-scruple-cookie") {
                                cookie = v.trim().to_string();
                            }
                        }
                    }
                    let mut body = vec![0u8; content_len];
                    if content_len > 0 && reader.read_exact(&mut body).await.is_err() {
                        return;
                    }

                    let (status, resp_json) = if cookie != expected_cookie {
                        (
                            "401 Unauthorized",
                            json!({"ok": false, "error": "unauthorized"}),
                        )
                    } else {
                        let req: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        let method = req["method"].as_str().unwrap_or("").to_string();
                        let params = req["params"].clone();
                        ("200 OK", handler(method, params))
                    };

                    let payload = serde_json::to_string(&resp_json).unwrap();
                    let http = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    );
                    let _ = socket.write_all(http.as_bytes()).await;
                    let _ = socket.flush().await;
                });
            }
        });

        (url, task)
    }

    fn make_hash(idx: usize) -> String {
        format!("{idx:064x}")
    }

    #[tokio::test]
    async fn node_status_connected_synced_mismatch_and_offline() {
        let cookie = "cccc1111cccc1111cccc1111cccc1111cccc1111cccc1111cccc1111cccc1111";
        let (url, handle) = spawn_mock_scruple_rpc(
            cookie,
            Arc::new(|method, _params| {
                assert_eq!(method, "info");
                json!({
                    "ok": true,
                    "result": {
                        "height": 420,
                        "header_height": 420,
                        "tip_hash": "aabbcc",
                        "genesis_hash": "001122",
                        "mempool_len": 3,
                        "mempool_bytes": 1500,
                        "utxo_count": 900,
                        "pruned_below_height": 0,
                        "next_target_bits": "0x1e0fffff",
                        "peers": ["1.2.3.4:18333"],
                        "connected_peers": 4,
                        "ban_count": 0,
                        "network": "mainnet",
                        "coinbase_maturity": 24,
                        "block_reward": 100000000,
                        "dust_floor": 5000,
                        "txindex": true,
                        "clock_skew_warnings": 0,
                        "dsproof_count": 1
                    }
                })
            }),
        )
        .await;

        let gw = RpcScrupleGateway::new(NodeConnectionConfig {
            mode: NodeMode::External,
            rpc_url: url.clone(),
            cookie_path: None,
            rpc_token: Some(cookie.to_string()),
            network: ScrupleNetwork::Mainnet,
        });

        let status = gw.get_node_status().await;
        assert!(status.connected);
        assert!(status.synced);
        assert_eq!(status.network, "mainnet");
        assert_eq!(status.height, 420);
        assert_eq!(status.header_height, 420);
        assert_eq!(status.connected_peers, 4);
        assert_eq!(status.mempool_len, 3);
        assert_eq!(status.dsproof_count, 1);
        assert!(status.txindex);
        assert!(status.last_error.is_none());

        // Live reconfigure to Testnet against the same mainnet mock reports mismatch warning
        let status2 = gw
            .update_connection(NodeConnectionConfig {
                mode: NodeMode::External,
                rpc_url: url,
                cookie_path: None,
                rpc_token: Some(cookie.to_string()),
                network: ScrupleNetwork::Testnet,
            })
            .await
            .unwrap();
        assert!(status2.connected);
        assert_eq!(gw.current_network().await, ScrupleNetwork::Testnet);
        assert!(status2
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("network mismatch"));

        // Invalid URL is rejected by update_connection
        assert!(gw
            .update_connection(NodeConnectionConfig {
                mode: NodeMode::External,
                rpc_url: "ftp://bad.invalid".to_string(),
                cookie_path: None,
                rpc_token: None,
                network: ScrupleNetwork::Testnet,
            })
            .await
            .is_err());

        // Offline node returns disconnected status cleanly without panicking
        handle.abort();
        let offline_gw = RpcScrupleGateway::with_timeouts(
            NodeConnectionConfig {
                mode: NodeMode::External,
                rpc_url: "http://127.0.0.1:1".to_string(),
                cookie_path: None,
                rpc_token: None,
                network: ScrupleNetwork::Devnet,
            },
            Duration::from_millis(300),
            Duration::from_millis(500),
        );
        let offline = offline_gw.get_node_status().await;
        assert!(!offline.connected);
        assert!(!offline.synced);
        assert_eq!(offline.network, "devnet");
        assert!(offline.last_error.is_some());
    }

    #[tokio::test]
    async fn seen_addresses_chunks_over_1000_hashes_and_merges() {
        let cookie = "dddd2222dddd2222dddd2222dddd2222dddd2222dddd2222dddd2222dddd2222";
        let batch_sizes = Arc::new(Mutex::new(Vec::<usize>::new()));
        let batch_sizes_clone = Arc::clone(&batch_sizes);

        let (url, handle) = spawn_mock_scruple_rpc(
            cookie,
            Arc::new(move |method, params| {
                assert_eq!(method, "seen_addresses");
                let hashes = params["addr_hashes"].as_array().unwrap();
                assert!(hashes.len() <= MAX_ADDR_HASH_FILTER);
                batch_sizes_clone.lock().unwrap().push(hashes.len());
                // Mark the first and last element of each batch as seen
                let mut seen = Vec::new();
                if let Some(first) = hashes.first().and_then(|v| v.as_str()) {
                    seen.push(first.to_string());
                }
                if let Some(last) = hashes.last().and_then(|v| v.as_str()) {
                    seen.push(last.to_string());
                }
                json!({ "ok": true, "result": seen })
            }),
        )
        .await;

        let gw = RpcScrupleGateway::new(NodeConnectionConfig {
            mode: NodeMode::External,
            rpc_url: url,
            cookie_path: None,
            rpc_token: Some(cookie.to_string()),
            network: ScrupleNetwork::Devnet,
        });

        // Empty input makes 0 RPC calls
        assert!(gw.seen_addresses(&[]).await.unwrap().is_empty());
        assert!(batch_sizes.lock().unwrap().is_empty());

        // 2,350 unique hashes + 5 duplicates -> 3 chunks of 1000, 1000, 350
        let mut inputs: Vec<String> = (0..2_350).map(make_hash).collect();
        inputs.push(make_hash(0).to_ascii_uppercase());
        inputs.push(make_hash(1));

        let seen = gw.seen_addresses(&inputs).await.unwrap();
        assert_eq!(*batch_sizes.lock().unwrap(), vec![1_000, 1_000, 350]);
        assert_eq!(seen.len(), 6);
        assert!(seen.contains(&make_hash(0)));
        assert!(seen.contains(&make_hash(999)));
        assert!(seen.contains(&make_hash(1_000)));
        assert!(seen.contains(&make_hash(1_999)));
        assert!(seen.contains(&make_hash(2_000)));
        assert!(seen.contains(&make_hash(2_349)));

        handle.abort();
    }

    #[tokio::test]
    async fn address_history_chunks_paginates_merges_and_dsproofs_maps() {
        let cookie = "eeee3333eeee3333eeee3333eeee3333eeee3333eeee3333eeee3333eeee3333";
        let shared_txid = make_hash(99_999);
        let mempool_txid = make_hash(88_888);
        let shared_txid_clone = shared_txid.clone();
        let mempool_txid_clone = mempool_txid.clone();
        let seen_chunks = Arc::new(Mutex::new(Vec::<(usize, usize)>::new()));
        let seen_chunks_clone = Arc::clone(&seen_chunks);

        let (url, handle) = spawn_mock_scruple_rpc(
            cookie,
            Arc::new(move |method, params| match method.as_str() {
                "address_history" => {
                    let hashes = params["addr_hashes"].as_array().unwrap();
                    let offset = params["offset"].as_u64().unwrap() as usize;
                    assert!(hashes.len() <= MAX_ADDR_HASH_FILTER);
                    assert_eq!(params["include_mempool"], true);
                    seen_chunks_clone.lock().unwrap().push((hashes.len(), offset));

                    let first_hash = hashes[0].as_str().unwrap();
                    if hashes.len() == 1_000 && offset == 0 {
                        // Return a full page (1000 items) to exercise pagination offset=1000
                        let mut page = Vec::with_capacity(1_000);
                        page.push(json!({
                            "txid": shared_txid_clone,
                            "direction": "received",
                            "amount": 50_000_000,
                            "fee": 400,
                            "block_height": 10,
                            "timestamp": 1796500000u64,
                            "confirmations": 5,
                            "coinbase": false,
                            "wallet_outputs": [{
                                "out_index": 0,
                                "addr_hash": first_hash,
                                "amount": 50_000_000
                            }],
                            "wallet_inputs": [],
                            "external_outputs": [],
                            "raw_hex": "deadbeef"
                        }));
                        for i in 1..1_000usize {
                            page.push(json!({
                                "txid": make_hash(50_000 + i),
                                "direction": "received",
                                "amount": 10_000,
                                "fee": 350,
                                "block_height": 9,
                                "timestamp": 1796499700u64,
                                "confirmations": 6,
                                "coinbase": false,
                                "wallet_outputs": [{
                                    "out_index": 0,
                                    "addr_hash": first_hash,
                                    "amount": 10_000
                                }]
                            }));
                        }
                        json!({ "ok": true, "result": page })
                    } else if hashes.len() == 1_000 && offset == 1_000 {
                        // Second page of first chunk: 1 mempool tx (terminates pagination)
                        json!({
                            "ok": true,
                            "result": [{
                                "txid": mempool_txid_clone,
                                "direction": "received",
                                "amount": 25_000_000,
                                "fee": 500,
                                "block_height": null,
                                "timestamp": null,
                                "confirmations": 0,
                                "coinbase": false,
                                "wallet_outputs": [{
                                    "out_index": 1,
                                    "addr_hash": first_hash,
                                    "amount": 25_000_000
                                }]
                            }]
                        })
                    } else {
                        // Second chunk (200 hashes): same shared_txid pays a second watched output
                        json!({
                            "ok": true,
                            "result": [{
                                "txid": shared_txid_clone,
                                "direction": "received",
                                "amount": 75_000_000,
                                "fee": 400,
                                "block_height": 10,
                                "timestamp": 1796500000u64,
                                "confirmations": 5,
                                "coinbase": false,
                                "wallet_outputs": [{
                                    "out_index": 1,
                                    "addr_hash": first_hash,
                                    "amount": 75_000_000
                                }]
                            }]
                        })
                    }
                }
                "dsproofs" => json!({
                    "ok": true,
                    "result": [{
                        "outpoint": "10:1:0",
                        "original_txid": mempool_txid_clone.to_ascii_uppercase(),
                        "conflicting_txid": make_hash(77_777)
                    }]
                }),
                other => panic!("unexpected RPC method {other}"),
            }),
        )
        .await;

        let gw = RpcScrupleGateway::new(NodeConnectionConfig {
            mode: NodeMode::External,
            rpc_url: url,
            cookie_path: None,
            rpc_token: Some(cookie.to_string()),
            network: ScrupleNetwork::Mainnet,
        });

        let hashes: Vec<String> = (0..1_200).map(make_hash).collect();
        let history = gw.address_history(&hashes, true).await.unwrap();

        // Verified chunking & pagination: (1000, 0), (1000, 1000), (200, 0)
        assert_eq!(
            *seen_chunks.lock().unwrap(),
            vec![(1_000, 0), (1_000, 1_000), (200, 0)]
        );
        // 1000 + 1 unique items (shared_txid merged across chunks)
        assert_eq!(history.len(), 1_001);
        // Mempool tx sorted first
        assert_eq!(history[0].txid, mempool_txid);
        assert_eq!(history[0].confirmations, 0);
        assert_eq!(history[0].block_height, None);

        // Next item is height 10 shared_txid with BOTH merged wallet_outputs
        assert_eq!(history[1].txid, shared_txid);
        assert_eq!(history[1].confirmations, 5);
        assert_eq!(history[1].wallet_outputs.len(), 2);
        assert_eq!(history[1].wallet_outputs[0].out_index, 0);
        assert_eq!(history[1].wallet_outputs[0].addr_hash, make_hash(0));
        assert_eq!(history[1].wallet_outputs[1].out_index, 1);
        assert_eq!(history[1].wallet_outputs[1].addr_hash, make_hash(1_000));

        // Verify dsproofs mapping & lowercase normalization
        let proofs = gw.dsproofs().await.unwrap();
        assert_eq!(proofs.len(), 1);
        assert_eq!(proofs[0].outpoint, "10:1:0");
        assert_eq!(proofs[0].original_txid, mempool_txid);
        assert_eq!(proofs[0].conflicting_txid, make_hash(77_777));

        handle.abort();
    }

    struct ChildGuard(std::process::Child);

    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[tokio::test]
    #[ignore = "requires local /home/barry/Projects/scruple/target/release/scruple binary"]
    async fn live_devnet_node_smoke_test_including_cookie_rotation() {
        use crate::scruple::address::format_bech32m_address;
        use crate::types::ADDR_VERSION_V1;
        use std::path::Path;
        use std::process::{Command, Stdio};

        let bin = Path::new("/home/barry/Projects/scruple/target/release/scruple");
        assert!(bin.exists(), "scruple binary not found at {}", bin.display());

        let data_dir = tempfile::tempdir().unwrap();
        let cookie_path = data_dir.path().join(".cookie");

        // Grab an ephemeral free localhost port for RPC
        let rpc_port = {
            let sock = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            sock.local_addr().unwrap().port()
        };
        let rpc_bind = format!("127.0.0.1:{rpc_port}");
        let rpc_url = format!("http://{rpc_bind}");

        let spawn_node = |dir: &Path, rpc: &str| -> ChildGuard {
            let child = Command::new(bin)
                .args([
                    "node",
                    "--network",
                    "devnet",
                    "--data-dir",
                    dir.to_str().unwrap(),
                    "--no-listen",
                    "--no-dns-seeds",
                    "--txindex",
                    "--rpc",
                    rpc,
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("failed to spawn scruple devnet node");
            ChildGuard(child)
        };

        let mut node = spawn_node(data_dir.path(), &rpc_bind);

        let gw = RpcScrupleGateway::new(NodeConnectionConfig {
            mode: NodeMode::Embedded,
            rpc_url: rpc_url.clone(),
            cookie_path: Some(cookie_path.clone()),
            rpc_token: None,
            network: ScrupleNetwork::Devnet,
        });

        // Wait for node startup & cookie creation
        let mut ready = None;
        for _ in 0..50 {
            if cookie_path.exists() {
                let st = gw.get_node_status().await;
                if st.connected {
                    ready = Some(st);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let status0 = ready.expect("devnet scruple node failed to become ready in time");
        assert!(status0.connected);
        assert!(status0.synced);
        assert_eq!(status0.network, "devnet");
        assert_eq!(status0.height, 0);
        assert!(status0.txindex);
        assert!(status0.last_error.is_none());

        // Generate a devnet Bech32m address with our encoder and verify seen_addresses is empty
        let target_hash = [0x42u8; 32];
        let target_hash_hex = hex::encode(target_hash);
        let target_addr = format_bech32m_address(ScrupleNetwork::Devnet, ADDR_VERSION_V1, &target_hash);
        assert!(gw
            .seen_addresses(std::slice::from_ref(&target_hash_hex))
            .await
            .unwrap()
            .is_empty());

        // Mine 1 devnet block to our Bech32m address (validates both Bech32m codec and RPC protocol)
        let rpc_client = gw.snapshot().await.0;
        let mine_res: serde_json::Value = rpc_client
            .call(
                "mine",
                json!({
                    "address": target_addr,
                    "blocks": 1,
                    "threads": 2
                }),
            )
            .await
            .expect("devnet mine RPC failed");
        assert_eq!(mine_res["mined"].as_array().unwrap().len(), 1);

        let status1 = gw.get_node_status().await;
        assert_eq!(status1.height, 1);
        assert_eq!(status1.header_height, 1);

        // seen_addresses must now include target_hash_hex
        let seen = gw
            .seen_addresses(std::slice::from_ref(&target_hash_hex))
            .await
            .unwrap();
        assert!(seen.contains(&target_hash_hex));

        // address_history must return the 1 XSL coinbase output to target_hash_hex
        let history = gw
            .address_history(std::slice::from_ref(&target_hash_hex), true)
            .await
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].block_height, Some(1));
        assert_eq!(history[0].confirmations, 1);
        assert!(history[0].coinbase);
        assert_eq!(history[0].wallet_outputs.len(), 1);
        assert_eq!(history[0].wallet_outputs[0].addr_hash, target_hash_hex);
        assert_eq!(history[0].wallet_outputs[0].amount, GRAINS_PER_XSL);

        // dsproofs must succeed and be empty
        assert!(gw.dsproofs().await.unwrap().is_empty());

        // Restart node so .cookie rotates on disk, and verify SAME gateway auto-reloads on 401!
        let old_cookie = std::fs::read_to_string(&cookie_path).unwrap();
        drop(node);
        tokio::time::sleep(Duration::from_millis(250)).await;
        node = spawn_node(data_dir.path(), &rpc_bind);

        let mut rotated_ok = false;
        for _ in 0..50 {
            if let Ok(cur) = std::fs::read_to_string(&cookie_path) {
                if !cur.trim().is_empty() && cur != old_cookie {
                    let st = gw.get_node_status().await;
                    if st.connected && st.height == 1 {
                        rotated_ok = true;
                        break;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        drop(node);
        assert!(
            rotated_ok,
            "gateway failed to auto-reload rotated .cookie after real scruple node restart"
        );
    }
}
