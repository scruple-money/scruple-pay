//! Scruple custom HTTP/1.1 JSON-RPC client (Content-Length, Connection: close, `.cookie` reload).
//! Owned by `backend-scruple` in Phase 2.

use crate::types::NodeConnectionConfig;

#[derive(Debug, Clone)]
pub struct ScrupleRpcClient {
    pub config: NodeConnectionConfig,
}

impl ScrupleRpcClient {
    pub fn new(config: NodeConnectionConfig) -> Self {
        Self { config }
    }
}
