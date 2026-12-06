//! Production `ScrupleGateway` implementation.
//! Owned by `backend-scruple` in Phase 2.

use std::collections::HashSet;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::RwLock;

use crate::error::{AppError, AppResult};
use crate::traits::ScrupleGateway;
use crate::types::{
    AddressHistoryItem, DoubleSpendProof, NodeConnectionConfig, NodeStatus, ScrupleNetwork,
};

pub struct RpcScrupleGateway {
    config: Arc<RwLock<NodeConnectionConfig>>,
}

impl RpcScrupleGateway {
    pub fn new(config: NodeConnectionConfig) -> Self {
        Self {
            config: Arc::new(RwLock::new(config)),
        }
    }
}

#[async_trait]
impl ScrupleGateway for RpcScrupleGateway {
    async fn get_node_status(&self) -> NodeStatus {
        let cfg = self.config.read().await;
        NodeStatus::disconnected(cfg.network, "Scruple RPC gateway stub (Phase 1)")
    }

    async fn current_network(&self) -> ScrupleNetwork {
        self.config.read().await.network
    }

    async fn update_connection(&self, config: NodeConnectionConfig) -> AppResult<NodeStatus> {
        let mut guard = self.config.write().await;
        *guard = config;
        let network = guard.network;
        drop(guard);
        Ok(NodeStatus::disconnected(
            network,
            "Scruple RPC gateway stub (Phase 1)",
        ))
    }

    async fn seen_addresses(&self, _addr_hashes: &[String]) -> AppResult<HashSet<String>> {
        Err(AppError::service_unavailable(
            "NODE_UNAVAILABLE",
            "Scruple RPC gateway not yet implemented",
        ))
    }

    async fn address_history(
        &self,
        _addr_hashes: &[String],
        _include_mempool: bool,
    ) -> AppResult<Vec<AddressHistoryItem>> {
        Err(AppError::service_unavailable(
            "NODE_UNAVAILABLE",
            "Scruple RPC gateway not yet implemented",
        ))
    }

    async fn dsproofs(&self) -> AppResult<Vec<DoubleSpendProof>> {
        Err(AppError::service_unavailable(
            "NODE_UNAVAILABLE",
            "Scruple RPC gateway not yet implemented",
        ))
    }
}
