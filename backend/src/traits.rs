use std::collections::HashSet;

use async_trait::async_trait;

use crate::error::AppResult;
use crate::types::{
    AddressHistoryItem, DoubleSpendProof, MempoolStats, NodeConnectionConfig, NodeStatus, NodeUtxo,
    ScrupleNetwork, SubmitTxResult,
};

/// Boundary trait between `backend-core` and `backend-scruple`.
///
/// `backend-scruple` provides the production implementation backed by Scruple's
/// custom HTTP/1.1 JSON-RPC interface (`.cookie` auto-reload on 401, `Content-Length`,
/// `Connection: close`, batched `<= 1,000` address queries).
/// `backend-core` uses this trait everywhere and can supply mocks in unit/integration tests.
#[async_trait]
pub trait ScrupleGateway: Send + Sync {
    /// Fetch live node health, sync state, height, network, and mempool/dsproof stats.
    async fn get_node_status(&self) -> NodeStatus;

    /// Return the currently configured connection parameters (without exposing secrets).
    async fn current_network(&self) -> ScrupleNetwork;

    /// Reconfigure node RPC endpoint/auth live (e.g., from Admin UI) and test connectivity.
    async fn update_connection(&self, config: NodeConnectionConfig) -> AppResult<NodeStatus>;

    /// Query `seen_addresses` (chunked `<= 1,000` per RPC call) and return the subset of
    /// 64-hex `addr_hash`es that have ever appeared on-chain or in the mempool.
    async fn seen_addresses(&self, addr_hashes: &[String]) -> AppResult<HashSet<String>>;

    /// Query `address_history` (`include_mempool: true`, chunked `<= 1,000` per RPC call)
    /// for all given 64-hex `addr_hash`es.
    async fn address_history(
        &self,
        addr_hashes: &[String],
        include_mempool: bool,
    ) -> AppResult<Vec<AddressHistoryItem>>;

    /// Query active 0-conf double-spend fraud proofs via `dsproofs`.
    async fn dsproofs(&self) -> AppResult<Vec<DoubleSpendProof>>;

    /// Query confirmed UTXOs (`utxos` RPC, chunked `<= 1,000` per RPC call) for the given
    /// 64-hex `addr_hash`es.
    async fn utxos(&self, addr_hashes: &[String]) -> AppResult<Vec<NodeUtxo>>;

    /// Query `mempool` RPC and compute current congestion & recommended fee rate
    /// (`>= MIN_RELAY_FEE_PER_BYTE`).
    async fn mempool_fee_rate(&self) -> AppResult<MempoolStats>;

    /// Broadcast a signed canonical transaction hex string via `submit_tx` RPC.
    /// `fast_fluff = false` originates via Dandelion++ stem phase; `true` fluffs immediately.
    async fn submit_tx(&self, tx_hex: &str, fast_fluff: bool) -> AppResult<SubmitTxResult>;
}
