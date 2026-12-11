//! SIP-0002 post-quantum eCash gateway trait, validation helpers, and `scruple-cash-wallet` service.

pub mod service;
pub mod validation;

use std::collections::HashMap;
use std::fmt;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::AppResult;
use crate::types::ScrupleNetwork;

pub use service::ScrupleEcashService;
pub use validation::{
    parse_federation_id_hex, prevalidate_bearer_token, validate_mint_url,
    validate_mint_url_and_resolve, validate_quote_id,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EcashMeltSpeed {
    #[default]
    Batched,
    Immediate,
}

#[derive(Clone)]
pub struct JoinMintResult {
    pub federation_id: String,
    pub network: String,
    pub status: String,
    pub swap_fee_grains: u64,
    pub min_melt_fee_reserve_grains: u64,
    pub reserves_healthy: Option<bool>,
    pub initialized_mnemonic: Option<String>,
}

impl fmt::Debug for JoinMintResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinMintResult")
            .field("federation_id", &self.federation_id)
            .field("network", &self.network)
            .field("status", &self.status)
            .field("swap_fee_grains", &self.swap_fee_grains)
            .field(
                "min_melt_fee_reserve_grains",
                &self.min_melt_fee_reserve_grains,
            )
            .field("reserves_healthy", &self.reserves_healthy)
            .field(
                "initialized_mnemonic",
                &self.initialized_mnemonic.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct SyncMintResult {
    pub status: String,
    pub swap_fee_grains: u64,
    pub min_melt_fee_reserve_grains: u64,
    pub reserves_healthy: Option<bool>,
}

#[derive(Debug, Clone, Default)]
pub struct EcashFederationWalletStats {
    pub federation_id: String,
    pub balance_grains: u64,
    pub unspent_note_count: usize,
    pub max_single_send_grains: u64,
    pub retired_tree_grains: u64,
    pub notes_needing_consolidation: usize,
}

#[derive(Debug, Clone, Default)]
pub struct StoreEcashWalletStats {
    pub initialized: bool,
    pub by_federation: HashMap<String, EcashFederationWalletStats>,
}

#[derive(Debug, Clone)]
pub struct EcashReceiveResult {
    pub federation_id: String,
    pub request_id: String,
    pub out_tree_id: u32,
    pub leaf_index: u32,
    pub gross_grains: u64,
    pub fee_grains: u64,
    pub net_grains: u64,
}

#[derive(Clone)]
pub struct EcashSendResult {
    pub token: String,
    pub federation_id: String,
    pub request_id: String,
    pub amount_grains: u64,
    pub fee_grains: u64,
    pub change_grains: u64,
}

impl fmt::Debug for EcashSendResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashSendResult")
            .field("token", &"[REDACTED]")
            .field("federation_id", &self.federation_id)
            .field("request_id", &self.request_id)
            .field("amount_grains", &self.amount_grains)
            .field("fee_grains", &self.fee_grains)
            .field("change_grains", &self.change_grains)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct EcashMeltResult {
    pub quote_id: String,
    pub request_id: String,
    pub status: String,
    pub federation_id: String,
    pub amount_grains: u64,
    pub fee_reserve_grains: u64,
    pub l1_txid: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EcashMeltPollResult {
    pub status: String,
    pub l1_txid: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EcashMintQuoteResult {
    pub quote_id: String,
    pub address: String,
    pub amount_grains: u64,
    pub state: String,
    pub required_confirmations: u64,
    pub expiry_unix: u64,
}

#[derive(Debug, Clone)]
pub struct EcashMintClaimResult {
    pub federation_id: String,
    pub quote_id: String,
    pub state: String,
    pub minted_grains: u64,
}

#[derive(Debug, Clone)]
pub struct EcashConsolidateResult {
    pub federation_id: String,
    pub inputs_merged: usize,
    pub fee_grains: u64,
    pub output_grains: u64,
    pub request_id: String,
}

#[derive(Debug, Clone)]
pub struct EcashMigrateResult {
    pub federation_id: String,
    pub migrated_notes: usize,
    pub migrated_grains: u64,
    pub fee_grains: u64,
}

/// Abstract SIP-0002 ecash wallet gateway allowing deterministic mocking in fast tests
/// alongside full `scruple-cash-wallet` + live `scruple-mint` E2E execution.
#[async_trait]
pub trait EcashGateway: Send + Sync {
    async fn is_initialized(&self, store_id: &str) -> bool;

    async fn init_wallet(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        mnemonic: Option<&str>,
    ) -> AppResult<Option<String>>;

    async fn join_federation(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        urls: &[String],
        soft_cap_grains: u64,
    ) -> AppResult<JoinMintResult>;

    async fn sync_federation(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
    ) -> AppResult<SyncMintResult>;

    async fn set_soft_balance_cap(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        cap_grains: u64,
    ) -> AppResult<()>;

    async fn remove_federation(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
    ) -> AppResult<()>;

    async fn wallet_stats(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
    ) -> AppResult<StoreEcashWalletStats>;

    async fn receive_token(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        allowed_federation_id: &str,
        token_str: &str,
        min_net_grains: Option<u64>,
    ) -> AppResult<EcashReceiveResult>;

    async fn send_token(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        amount_grains: u64,
        memo: &str,
    ) -> AppResult<EcashSendResult>;

    async fn melt(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        address: &str,
        amount_grains: u64,
        speed: EcashMeltSpeed,
    ) -> AppResult<EcashMeltResult>;

    async fn poll_melt(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        quote_id: &str,
    ) -> AppResult<EcashMeltPollResult>;

    async fn mint_quote(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        amount_grains: u64,
    ) -> AppResult<EcashMintQuoteResult>;

    async fn mint_claim(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        quote_id: &str,
    ) -> AppResult<EcashMintClaimResult>;

    async fn consolidate_notes(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
    ) -> AppResult<EcashConsolidateResult>;

    async fn migrate_retired_notes(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
    ) -> AppResult<EcashMigrateResult>;

    async fn recover_pending_for_store(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
    ) -> AppResult<()>;
}
