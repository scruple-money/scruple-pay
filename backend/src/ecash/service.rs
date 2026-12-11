//! Production `EcashGateway` backed by `scruple-cash-wallet::Wallet` with per-store encrypted
//! `<data_dir>/ecash/<store_id>/wallet.json`, serialized per-store init/wallet locks, bounded STARK
//! proving concurrency, pre-lock `/v1/checkstate` + subtree verification, SSRF-hardened guardian
//! URL sanitization, WAL-backed 4-input STARK consolidation, and expired-melt note recovery.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use reqwest::Client;
use scruple_cash_core::{
    compute_commitment, compute_note_id, compute_swap_bind_digest, derive_note_secret,
    encrypt_recovery_hint, merkle_leaf_hash, mnemonic_to_master_seed, parse_mnemonic_24,
    CheckStateRequest, CheckStateResponse, FederationInfo, FederationStatus, Hash32, MeltSpeed,
    MeltState, MerkleSubtreeResponse, MintQuoteState, Network, NullifierState, SwapRequest,
    BEARER_LOCK_HASH, MAX_SWAP_INPUTS,
};
use scruple_cash_wallet::{
    verify_merkle_root_response, verify_swap_response, Wallet, WalletError, WalletNote,
    WalletNoteState, WalletStore, SUBTREE_BUCKET_SIZE, WALLET_STATE_FILE,
};
use scruple_cash_zk::{
    prove_swap_melt, InputNoteWitness, OutputNoteWitness, SwapMeltPublicInputs, SwapMeltWitness,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, RwLock, Semaphore};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::ecash::validation::{
    build_ssrf_safe_mint_client, validate_mint_url_and_resolve, validate_quote_id,
    ValidatedBearerToken,
};
use crate::ecash::{
    parse_federation_id_hex, prevalidate_bearer_token, EcashConsolidateResult,
    EcashFederationWalletStats, EcashGateway, EcashMeltPollResult, EcashMeltResult, EcashMeltSpeed,
    EcashMigrateResult, EcashMintClaimResult, EcashMintQuoteResult, EcashReceiveResult,
    EcashSendResult, JoinMintResult, StoreEcashWalletStats, SyncMintResult,
};
use crate::error::{AppError, AppResult};
use crate::types::{ScrupleNetwork, DEFAULT_MERCHANT_SOFT_CAP_GRAINS, DUST_FLOOR_GRAINS};

const WALLET_KEY_DOMAIN: &str = "scruplepay-ecash-wallet-key-v1";
const SUBTREE_SYNC_MAX_ATTEMPTS: usize = 4;
const CONSOLIDATE_WAL_FILE: &str = "consolidate_wal.json";
/// Maximum concurrent STARK proving operations across all stores to bound CPU saturation.
pub const MAX_CONCURRENT_STARK_PROOFS: usize = 4;

/// Write-ahead log persisted before submitting a 4-input consolidation `POST /v1/swap` so a
/// crash or dropped HTTP response never orphans the consolidated output note.
/// Contains NO plaintext secrets: the output secret is deterministically re-derived from the
/// encrypted wallet's mnemonic + `(out_tree_id, hd_counter)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct ConsolidateWalRecord {
    request_id: String,
    fed_id_hex: String,
    in_tree_id: u32,
    out_tree_id: u32,
    hd_counter: u32,
    out_amount: u64,
    input_note_ids: Vec<String>,
    swap_request: SwapRequest,
}

#[derive(Clone)]
pub struct ScrupleEcashService {
    data_dir: PathBuf,
    master_key: [u8; 32],
    allow_local_mints: bool,
    wallets: Arc<RwLock<HashMap<String, Arc<AsyncMutex<Wallet>>>>>,
    init_locks: Arc<AsyncMutex<HashMap<String, Weak<AsyncMutex<()>>>>>,
    stark_semaphore: Arc<Semaphore>,
}

impl ScrupleEcashService {
    pub fn new(data_dir: PathBuf, master_key: [u8; 32], allow_local_mints: bool) -> Self {
        Self {
            data_dir,
            master_key,
            allow_local_mints,
            wallets: Arc::new(RwLock::new(HashMap::new())),
            init_locks: Arc::new(AsyncMutex::new(HashMap::new())),
            stark_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_STARK_PROOFS)),
        }
    }

    fn ecash_root_dir(&self) -> PathBuf {
        self.data_dir.join("ecash")
    }

    fn store_wallet_dir(&self, store_id: &str) -> PathBuf {
        self.ecash_root_dir().join(store_id)
    }

    fn store_wallet_file(&self, store_id: &str) -> PathBuf {
        self.store_wallet_dir(store_id).join(WALLET_STATE_FILE)
    }

    fn store_consolidate_wal_file(&self, store_id: &str) -> PathBuf {
        self.store_wallet_dir(store_id).join(CONSOLIDATE_WAL_FILE)
    }

    /// Acquire a per-store async init/open lock with automatic eviction when unreferenced.
    async fn lock_store_init(&self, store_id: &str) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut map = self.init_locks.lock().await;
            map.retain(|_, weak| weak.strong_count() > 0);
            if let Some(existing) = map.get(store_id).and_then(Weak::upgrade) {
                existing
            } else {
                let fresh = Arc::new(AsyncMutex::new(()));
                map.insert(store_id.to_string(), Arc::downgrade(&fresh));
                fresh
            }
        };
        mutex.lock_owned().await
    }

    /// Derive a high-entropy per-store passphrase from `master_key` and `store_id`.
    fn derive_store_passphrase(&self, store_id: &str) -> Zeroizing<String> {
        let mut hasher = blake3::Hasher::new_keyed(&self.master_key);
        hasher.update(WALLET_KEY_DOMAIN.as_bytes());
        hasher.update(b":");
        hasher.update(store_id.as_bytes());
        let digest = hasher.finalize();
        Zeroizing::new(hex::encode(digest.as_bytes()))
    }

    /// Offload Argon2id encryption + `fsync` of `wallet.json` onto a blocking thread so
    /// Tokio async workers are never stalled.
    async fn save_wallet_blocking(&self, store_id: &str, wallet: &Wallet) -> AppResult<()> {
        let dir = self.store_wallet_dir(store_id);
        let root = self.ecash_root_dir();
        let passphrase = (*self.derive_store_passphrase(store_id)).clone();
        let data_clone = wallet.data().clone();
        tokio::task::spawn_blocking(move || {
            ensure_private_dir(&root)?;
            ensure_private_dir(&dir)?;
            let store = WalletStore::new(&dir, Some(passphrase));
            store.save(&data_clone).map_err(map_wallet_error)
        })
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("ecash wallet save task failed: {e}")))?
    }

    /// Recover any interrupted WAL operations across all existing store wallets on startup.
    /// Designed to run in a background `tokio::spawn` task AFTER `TcpListener::bind`.
    pub async fn recover_all_existing_wallets(&self, network: ScrupleNetwork) {
        let ecash_root = self.ecash_root_dir();
        let Ok(entries) = std::fs::read_dir(&ecash_root) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join(WALLET_STATE_FILE).exists() {
                if let Some(store_id) = entry.file_name().to_str() {
                    if let Err(err) = self.recover_pending_for_store(store_id, network).await {
                        tracing::warn!(
                            store_id = %store_id,
                            error = %err,
                            "startup ecash WAL recovery failed for store"
                        );
                    }
                }
            }
        }
    }

    /// Open a store wallet (serialized by per-store `init_locks`, without running duplicate
    /// `recover_pending()` on open — recovery is executed once via `recover_pending_for_store`).
    async fn get_or_open_wallet(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
    ) -> AppResult<Arc<AsyncMutex<Wallet>>> {
        if let Some(w) = self.wallets.read().await.get(store_id).cloned() {
            return Ok(w);
        }

        let _init_guard = self.lock_store_init(store_id).await;
        self.get_or_open_wallet_locked(store_id, network).await
    }

    async fn get_or_open_wallet_locked(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
    ) -> AppResult<Arc<AsyncMutex<Wallet>>> {
        if let Some(w) = self.wallets.read().await.get(store_id).cloned() {
            return Ok(w);
        }

        let wallet_dir = self.store_wallet_dir(store_id);
        let store_check = WalletStore::new(&wallet_dir, None);
        if !store_check.exists() {
            return Err(AppError::bad_request(
                "ECASH_WALLET_NOT_INITIALIZED",
                "Store ecash wallet has not been initialized yet",
            ));
        }

        let passphrase = self.derive_store_passphrase(store_id);
        let cash_net = to_cash_network(network);
        let dir_clone = wallet_dir.clone();
        let pass_str = (*passphrase).clone();
        let wallet =
            tokio::task::spawn_blocking(move || Wallet::open(dir_clone, cash_net, Some(pass_str)))
                .await
                .map_err(|e| {
                    AppError::Internal(anyhow::anyhow!("ecash wallet open task failed: {e}"))
                })?
                .map_err(map_wallet_error)?;

        let arc = Arc::new(AsyncMutex::new(wallet));
        let mut map = self.wallets.write().await;
        let entry = map
            .entry(store_id.to_string())
            .or_insert_with(|| arc.clone())
            .clone();
        Ok(entry)
    }

    async fn init_wallet_locked(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        mnemonic: Option<&str>,
    ) -> AppResult<(Arc<AsyncMutex<Wallet>>, Option<String>)> {
        if self.wallets.read().await.contains_key(store_id)
            || self.store_wallet_file(store_id).exists()
        {
            return Err(AppError::conflict(
                "ECASH_WALLET_ALREADY_INITIALIZED",
                "Store ecash wallet is already initialized",
            ));
        }

        let root_dir = self.ecash_root_dir();
        let wallet_dir = self.store_wallet_dir(store_id);
        let passphrase = self.derive_store_passphrase(store_id);
        let cash_net = to_cash_network(network);
        let mnemonic_owned: Option<Zeroizing<String>> = mnemonic
            .map(|s| Zeroizing::new(s.trim().to_string()))
            .filter(|s| !s.is_empty());

        let (wallet, generated_mnemonic) = tokio::task::spawn_blocking(move || {
            ensure_private_dir(&root_dir).map_err(|e| WalletError::Storage(e.to_string()))?;
            ensure_private_dir(&wallet_dir).map_err(|e| WalletError::Storage(e.to_string()))?;
            if let Some(phrase) = mnemonic_owned {
                let w = Wallet::from_mnemonic(
                    wallet_dir,
                    cash_net,
                    phrase.as_str(),
                    Some((*passphrase).clone()),
                    Some(DEFAULT_MERCHANT_SOFT_CAP_GRAINS),
                )?;
                Ok::<_, WalletError>((w, None))
            } else {
                let (w, phrase) = Wallet::init(
                    wallet_dir,
                    cash_net,
                    Some((*passphrase).clone()),
                    Some(DEFAULT_MERCHANT_SOFT_CAP_GRAINS),
                )?;
                Ok::<_, WalletError>((w, Some(Zeroizing::new(phrase))))
            }
        })
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("ecash wallet init task failed: {e}")))?
        .map_err(map_wallet_error)?;

        let arc = Arc::new(AsyncMutex::new(wallet));
        let mut map = self.wallets.write().await;
        map.insert(store_id.to_string(), arc.clone());
        Ok((arc, generated_mnemonic.map(|z| (*z).clone())))
    }

    async fn ensure_wallet_initialized_locked(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
    ) -> AppResult<(Arc<AsyncMutex<Wallet>>, Option<String>)> {
        if self.store_wallet_file(store_id).exists()
            || self.wallets.read().await.contains_key(store_id)
        {
            let w = self.get_or_open_wallet_locked(store_id, network).await?;
            return Ok((w, None));
        }
        self.init_wallet_locked(store_id, network, None).await
    }

    /// Filter guardian URLs returned from untrusted `/v1/info` against SSRF rules + DNS resolution.
    async fn sanitize_guardian_urls(
        &self,
        urls: &[String],
        fallback_urls: &[String],
        network: ScrupleNetwork,
    ) -> AppResult<Vec<String>> {
        let mut safe = Vec::new();
        for raw in urls {
            match validate_mint_url_and_resolve(raw, network, self.allow_local_mints).await {
                Ok((clean, _)) => {
                    if !safe.iter().any(|u| u == &clean) {
                        safe.push(clean);
                    }
                }
                Err(reason) => {
                    tracing::warn!(
                        url = %raw,
                        reason = %reason,
                        "dropping disallowed guardian URL reported by mint /v1/info"
                    );
                }
            }
        }
        if safe.is_empty() {
            for raw in fallback_urls {
                if let Ok((clean, _)) =
                    validate_mint_url_and_resolve(raw, network, self.allow_local_mints).await
                {
                    if !safe.iter().any(|u| u == &clean) {
                        safe.push(clean);
                    }
                }
            }
        }
        if safe.is_empty() {
            return Err(AppError::bad_request(
                "INVALID_MINT_URL",
                "Mint federation has no guardian URLs permitted by SSRF policy",
            ));
        }
        Ok(safe)
    }

    async fn check_reserves_health(
        &self,
        urls: &[String],
        network: ScrupleNetwork,
    ) -> Option<bool> {
        #[derive(Deserialize)]
        struct ReservesResp {
            solvency: SolvencyPart,
        }
        #[derive(Deserialize)]
        struct SolvencyPart {
            is_solvent: bool,
            circuit_breaker_tripped: bool,
        }

        for base in urls {
            let Ok((client, clean_base)) =
                build_ssrf_safe_mint_client(base, network, self.allow_local_mints).await
            else {
                continue;
            };
            let url = format!("{}/v1/reserves", clean_base.trim_end_matches('/'));
            if let Ok(resp) = client.get(&url).send().await {
                if resp.status().is_success() {
                    if let Ok(parsed) = resp.json::<ReservesResp>().await {
                        return Some(
                            parsed.solvency.is_solvent && !parsed.solvency.circuit_breaker_tripped,
                        );
                    }
                }
            }
        }
        None
    }

    /// Pre-check token nullifiers (`/v1/checkstate`), leaf inclusion (`/v1/merkle/subtree`), and
    /// live mint swap fee (`/v1/info`) WITHOUT holding the per-store write `Mutex<Wallet>` so
    /// already-spent, pending, fabricated, or under-net tokens are rejected in milliseconds with
    /// ZERO STARK proving and ZERO `wallet.json` mutation!
    async fn precheck_token_against_mint(
        &self,
        urls: &[String],
        network: ScrupleNetwork,
        validated: &ValidatedBearerToken,
        min_net_grains: Option<u64>,
    ) -> AppResult<()> {
        let mut safe_clients: Vec<(Client, String)> = Vec::new();
        for base in urls {
            if let Ok(pair) =
                build_ssrf_safe_mint_client(base, network, self.allow_local_mints).await
            {
                safe_clients.push(pair);
            }
        }
        if safe_clients.is_empty() {
            return Err(AppError::service_unavailable(
                "ECASH_MINT_UNREACHABLE",
                "No allowed guardian URLs available for this mint",
            ));
        }

        // 1. Pre-check nullifier states via POST /v1/checkstate.
        let check_req = CheckStateRequest {
            tree_id: validated.tree_id,
            nullifiers: validated.nullifiers.clone(),
        };
        let mut check_resp_opt: Option<CheckStateResponse> = None;
        let mut active_client_idx = 0usize;
        for (idx, (client, base)) in safe_clients.iter().enumerate() {
            let url = format!("{base}/v1/checkstate");
            if let Ok(resp) = client.post(&url).json(&check_req).send().await {
                if resp.status().is_success() {
                    if let Ok(parsed) = resp.json::<CheckStateResponse>().await {
                        check_resp_opt = Some(parsed);
                        active_client_idx = idx;
                        break;
                    }
                }
            }
        }
        let check_resp = check_resp_opt.ok_or_else(|| {
            AppError::service_unavailable(
                "ECASH_MINT_UNREACHABLE",
                "Could not verify ecash token state with mint guardians",
            )
        })?;
        for st in &check_resp.states {
            match st {
                NullifierState::Unspent => {}
                NullifierState::Spent => {
                    return Err(AppError::conflict(
                        "ECASH_TOKEN_ALREADY_SPENT",
                        "This ecash token has already been spent",
                    ));
                }
                NullifierState::Pending => {
                    return Err(AppError::conflict(
                        "ECASH_TOKEN_PENDING",
                        "This ecash token is currently pending in another transaction",
                    ));
                }
                NullifierState::Pruned => {
                    return Err(AppError::bad_request(
                        "ECASH_INVALID_TOKEN",
                        "This ecash token belongs to a pruned commitment tree",
                    ));
                }
            }
        }

        let (ref client, ref base) = safe_clients[active_client_idx];

        // 2. Pre-check live swap_fee_grains via GET /v1/info when a minimum net credit is enforced.
        if let Some(min_net) = min_net_grains {
            let info_url = format!("{base}/v1/info");
            if let Ok(resp) = client.get(&info_url).send().await {
                if resp.status().is_success() {
                    if let Ok(info) = resp.json::<FederationInfo>().await {
                        let live_fee = info.fees.swap_fee_grains;
                        if i64::try_from(live_fee).is_err() {
                            return Err(AppError::bad_request(
                                "ECASH_ATTESTATION_FAILED",
                                "Mint reported invalid swap fee exceeding i64::MAX",
                            ));
                        }
                        if validated.total_in_grains <= live_fee
                            || validated.total_in_grains.saturating_sub(live_fee) < min_net
                        {
                            return Err(AppError::conflict(
                                "ECASH_MINT_FEE_CHANGED",
                                format!(
                                    "Mint swap fee ({live_fee} grains) exceeds allowed invoice fee policy; your token was NOT redeemed"
                                ),
                            ));
                        }
                    }
                }
            }
        }

        // 3. Pre-check leaf commitment inclusion in the 1,024-leaf subtree bucket so fabricated
        //    zero-cost tokens are rejected immediately with 400 ECASH_INVALID_TOKEN (no write lock,
        //    no Argon2id/fsync, no 4x mint amplification, no cached_subtrees poisoning!).
        let mut bucket_cache: HashMap<u32, MerkleSubtreeResponse> = HashMap::new();
        for &(leaf_index, expected_cm) in &validated.commitments {
            let bucket_index = leaf_index / SUBTREE_BUCKET_SIZE;
            let local_idx = (leaf_index % SUBTREE_BUCKET_SIZE) as usize;
            let subtree = if let Some(cached) = bucket_cache.get(&bucket_index) {
                cached
            } else {
                let sub_url = format!(
                    "{base}/v1/merkle/subtree/{}/{bucket_index}",
                    validated.tree_id
                );
                let resp = client.get(&sub_url).send().await.map_err(|e| {
                    AppError::service_unavailable(
                        "ECASH_MINT_UNREACHABLE",
                        format!("Failed to query mint Merkle subtree: {e}"),
                    )
                })?;
                if !resp.status().is_success() {
                    return Err(AppError::bad_request(
                        "ECASH_INVALID_TOKEN",
                        "Ecash note commitment does not exist in this mint's commitment tree",
                    ));
                }
                let parsed: MerkleSubtreeResponse = resp.json().await.map_err(|e| {
                    AppError::service_unavailable(
                        "ECASH_MINT_UNREACHABLE",
                        format!("Failed to decode mint Merkle subtree: {e}"),
                    )
                })?;
                bucket_cache.insert(bucket_index, parsed);
                bucket_cache.get(&bucket_index).unwrap()
            };

            let expected_leaf_hash = merkle_leaf_hash(&expected_cm);
            if subtree.leaves.get(local_idx) != Some(&expected_leaf_hash) {
                return Err(AppError::bad_request(
                    "ECASH_INVALID_TOKEN",
                    "Ecash note commitment does not match the mint's commitment tree",
                ));
            }
        }

        Ok(())
    }

    /// Recover any interrupted consolidation swap persisted in `consolidate_wal.json`.
    async fn recover_consolidate_wal(&self, store_id: &str, wallet: &mut Wallet) -> AppResult<()> {
        let wal_path = self.store_consolidate_wal_file(store_id);
        if !wal_path.exists() {
            return Ok(());
        }

        let raw = fs::read_to_string(&wal_path).map_err(|e| {
            AppError::Internal(anyhow::anyhow!(
                "failed to read consolidation WAL {}: {e}",
                wal_path.display()
            ))
        })?;
        let wal: ConsolidateWalRecord = match serde_json::from_str(&raw) {
            Ok(w) => w,
            Err(err) => {
                tracing::warn!(store_id = %store_id, error = %err, "removing corrupt consolidate WAL");
                let _ = fs::remove_file(&wal_path);
                return Ok(());
            }
        };

        let fed_id = parse_federation_id_hex(&wal.fed_id_hex)?;
        let Some(rec) = wallet.data().federations.get(&wal.fed_id_hex).cloned() else {
            let _ = fs::remove_file(&wal_path);
            return Ok(());
        };
        let client = wallet.client_for(&fed_id).map_err(map_wallet_error)?;

        match client.swap(&wal.swap_request).await {
            Ok(swap_resp) => {
                verify_swap_response(&rec.info, &swap_resp, 1).map_err(map_wallet_error)?;
                let out_leaf_index = *swap_resp.leaf_indices.first().ok_or_else(|| {
                    AppError::Internal(anyhow::anyhow!(
                        "recovered consolidation swap missing output leaf index"
                    ))
                })?;

                let mnemonic = parse_mnemonic_24(wallet.mnemonic()).map_err(|e| {
                    AppError::Internal(anyhow::anyhow!(
                        "failed to parse ecash wallet mnemonic during WAL recovery: {e}"
                    ))
                })?;
                let master_seed = mnemonic_to_master_seed(&mnemonic, "");
                let new_secret =
                    derive_note_secret(&master_seed, &fed_id, wal.out_tree_id, wal.hd_counter);

                let spent_ids: HashSet<&str> =
                    wal.input_note_ids.iter().map(String::as_str).collect();
                for n in &mut wallet.data_mut().notes {
                    if spent_ids.contains(n.id.as_str()) {
                        n.state = WalletNoteState::Spent;
                    }
                }
                let already_present = wallet.data().notes.iter().any(|n| {
                    n.fed_id == fed_id
                        && n.tree_id == wal.out_tree_id
                        && n.leaf_index == out_leaf_index
                });
                if !already_present {
                    wallet.data_mut().notes.push(WalletNote {
                        id: Uuid::new_v4().to_string(),
                        fed_id,
                        tree_id: wal.out_tree_id,
                        leaf_index: out_leaf_index,
                        amount: wal.out_amount,
                        lock_hash: BEARER_LOCK_HASH,
                        lock_desc: None,
                        secret: *new_secret,
                        hd_counter: Some(wal.hd_counter),
                        state: WalletNoteState::Unspent,
                        cached_path: None,
                        cached_anchor_root: None,
                    });
                }
                self.save_wallet_blocking(store_id, wallet).await?;
                let _ = fs::remove_file(&wal_path);
                tracing::info!(
                    store_id = %store_id,
                    request_id = %wal.request_id,
                    out_leaf_index,
                    "recovered interrupted ecash consolidation swap from WAL"
                );
            }
            Err(WalletError::Api {
                code: 4001 | 4002, ..
            })
            | Err(WalletError::Api {
                status: 400..=499, ..
            }) => {
                // Definitive rejection: swap did not commit under this request_id.
                let _ = wallet.sync_note_states(&fed_id).await;
                let _ = self.save_wallet_blocking(store_id, wallet).await;
                let _ = fs::remove_file(&wal_path);
            }
            Err(err) => {
                // Transient transport/5xx error: keep WAL for next recovery attempt.
                return Err(map_wallet_error(err));
            }
        }

        Ok(())
    }
}

#[async_trait]
impl EcashGateway for ScrupleEcashService {
    async fn is_initialized(&self, store_id: &str) -> bool {
        if self.wallets.read().await.contains_key(store_id) {
            return true;
        }
        self.store_wallet_file(store_id).exists()
    }

    async fn init_wallet(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        mnemonic: Option<&str>,
    ) -> AppResult<Option<String>> {
        let _init_guard = self.lock_store_init(store_id).await;
        let (_arc, generated) = self.init_wallet_locked(store_id, network, mnemonic).await?;
        Ok(generated)
    }

    async fn join_federation(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        urls: &[String],
        soft_cap_grains: u64,
    ) -> AppResult<JoinMintResult> {
        if i64::try_from(soft_cap_grains).is_err() {
            return Err(AppError::bad_request(
                "INVALID_SOFT_CAP",
                "soft_balance_cap_grains exceeds maximum supported integer grains",
            ));
        }

        // Validate syntax + DNS resolution on all user-supplied URLs BEFORE creating wallet.json!
        let mut validated_urls = Vec::with_capacity(urls.len());
        for raw in urls {
            let (clean, _) = validate_mint_url_and_resolve(raw, network, self.allow_local_mints)
                .await
                .map_err(|msg| AppError::bad_request("INVALID_MINT_URL", msg))?;
            if !validated_urls.iter().any(|u| u == &clean) {
                validated_urls.push(clean);
            }
        }
        if validated_urls.is_empty() {
            return Err(AppError::bad_request(
                "INVALID_MINT_URLS",
                "Provide at least one valid mint guardian URL",
            ));
        }

        // Hold per-store init lock across wallet creation + first federation join so a failure
        // rolls back cleanly and never leaks/loses the one-time 24-word mnemonic.
        let _init_guard = self.lock_store_init(store_id).await;
        let (wallet_arc, initialized_mnemonic) = self
            .ensure_wallet_initialized_locked(store_id, network)
            .await?;

        let join_res = {
            let mut wallet = wallet_arc.lock().await;
            wallet
                .join_federation(&validated_urls, Some(soft_cap_grains))
                .await
                .map_err(map_wallet_error)
        };

        let info = match join_res {
            Ok(info) => info,
            Err(err) => {
                if initialized_mnemonic.is_some() {
                    // Roll back the freshly created empty wallet so retry cleanly returns the mnemonic!
                    self.wallets.write().await.remove(store_id);
                    let _ = fs::remove_file(self.store_wallet_file(store_id));
                    let _ = fs::remove_file(
                        self.store_wallet_file(store_id).with_extension("json.tmp"),
                    );
                }
                return Err(err);
            }
        };

        let fed_id_hex = hex::encode(info.federation_id);

        // Validate mint fees fit in i64 before persisting.
        if i64::try_from(info.fees.swap_fee_grains).is_err()
            || i64::try_from(info.fees.min_melt_fee_reserve_grains).is_err()
        {
            if initialized_mnemonic.is_some() {
                self.wallets.write().await.remove(store_id);
                let _ = fs::remove_file(self.store_wallet_file(store_id));
            } else {
                let mut wallet = wallet_arc.lock().await;
                wallet.data_mut().federations.remove(&fed_id_hex);
                let _ = self.save_wallet_blocking(store_id, &wallet).await;
            }
            return Err(AppError::bad_request(
                "ECASH_ATTESTATION_FAILED",
                "Mint reported fee values exceeding i64::MAX",
            ));
        }

        // Sanitize guardian_urls merged from untrusted `/v1/info` against SSRF policy!
        let merged_urls = {
            let wallet = wallet_arc.lock().await;
            wallet
                .data()
                .federations
                .get(&fed_id_hex)
                .map(|r| r.guardian_urls.clone())
                .unwrap_or_else(|| validated_urls.clone())
        };
        let safe_urls = self
            .sanitize_guardian_urls(&merged_urls, &validated_urls, network)
            .await?;
        if safe_urls != merged_urls {
            let mut wallet = wallet_arc.lock().await;
            if let Some(rec) = wallet.data_mut().federations.get_mut(&fed_id_hex) {
                rec.guardian_urls = safe_urls.clone();
            }
            self.save_wallet_blocking(store_id, &wallet).await?;
        }

        let reserves_healthy = self.check_reserves_health(&safe_urls, network).await;

        Ok(JoinMintResult {
            federation_id: fed_id_hex,
            network: from_cash_network(info.network).as_str().to_string(),
            status: federation_status_str(info.status).to_string(),
            swap_fee_grains: info.fees.swap_fee_grains,
            min_melt_fee_reserve_grains: info.fees.min_melt_fee_reserve_grains,
            reserves_healthy,
            initialized_mnemonic,
        })
    }

    async fn sync_federation(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
    ) -> AppResult<SyncMintResult> {
        let fed_id = parse_federation_id_hex(federation_id)?;
        let fed_key = hex::encode(fed_id);
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;

        let (info, pre_urls, post_urls) = {
            let mut wallet = wallet_arc.lock().await;
            let pre_urls = wallet
                .data()
                .federations
                .get(&fed_key)
                .map(|r| r.guardian_urls.clone())
                .unwrap_or_default();
            let info = wallet
                .sync_federation(&fed_id)
                .await
                .map_err(map_wallet_error)?;
            let _ = wallet.sync_note_states(&fed_id).await;
            let post_urls = wallet
                .data()
                .federations
                .get(&fed_key)
                .map(|r| r.guardian_urls.clone())
                .unwrap_or_default();
            (info, pre_urls, post_urls)
        };

        if i64::try_from(info.fees.swap_fee_grains).is_err()
            || i64::try_from(info.fees.min_melt_fee_reserve_grains).is_err()
        {
            return Err(AppError::bad_request(
                "ECASH_ATTESTATION_FAILED",
                "Mint reported fee values exceeding i64::MAX",
            ));
        }

        // Re-validate guardian URLs after sync in case `/v1/info` attempted SSRF injection.
        let safe_urls = self
            .sanitize_guardian_urls(&post_urls, &pre_urls, network)
            .await?;
        if safe_urls != post_urls {
            let mut wallet = wallet_arc.lock().await;
            if let Some(rec) = wallet.data_mut().federations.get_mut(&fed_key) {
                rec.guardian_urls = safe_urls.clone();
            }
            self.save_wallet_blocking(store_id, &wallet).await?;
        }

        let reserves_healthy = self.check_reserves_health(&safe_urls, network).await;

        Ok(SyncMintResult {
            status: federation_status_str(info.status).to_string(),
            swap_fee_grains: info.fees.swap_fee_grains,
            min_melt_fee_reserve_grains: info.fees.min_melt_fee_reserve_grains,
            reserves_healthy,
        })
    }

    async fn set_soft_balance_cap(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        cap_grains: u64,
    ) -> AppResult<()> {
        if i64::try_from(cap_grains).is_err() {
            return Err(AppError::bad_request(
                "INVALID_SOFT_CAP",
                "soft_balance_cap_grains exceeds maximum supported integer grains",
            ));
        }
        let fed_id = parse_federation_id_hex(federation_id)?;
        let fed_key = hex::encode(fed_id);
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;
        let rec = wallet
            .data_mut()
            .federations
            .get_mut(&fed_key)
            .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Federation not joined"))?;
        rec.soft_balance_cap_grains = cap_grains;
        self.save_wallet_blocking(store_id, &wallet).await
    }

    async fn remove_federation(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
    ) -> AppResult<()> {
        if !self.is_initialized(store_id).await {
            return Ok(());
        }
        let fed_id = parse_federation_id_hex(federation_id)?;
        let fed_key = hex::encode(fed_id);
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;

        let bal = wallet.balance_for_federation(&fed_id);
        if bal > 0 {
            return Err(AppError::conflict(
                "ECASH_MINT_HAS_BALANCE",
                format!(
                    "Cannot remove mint with non-zero unspent balance ({bal} grains); send or melt funds first"
                ),
            ));
        }

        let has_pending = wallet.data().notes.iter().any(|n| {
            n.fed_id == fed_id
                && matches!(
                    n.state,
                    WalletNoteState::PendingSend { .. } | WalletNoteState::PendingMelt { .. }
                )
        });
        if has_pending {
            return Err(AppError::conflict(
                "ECASH_MINT_HAS_PENDING",
                "Cannot remove mint while sends or melts are pending",
            ));
        }

        wallet.data_mut().federations.remove(&fed_key);
        self.save_wallet_blocking(store_id, &wallet).await?;
        Ok(())
    }

    async fn wallet_stats(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
    ) -> AppResult<StoreEcashWalletStats> {
        if !self.is_initialized(store_id).await {
            return Ok(StoreEcashWalletStats {
                initialized: false,
                by_federation: HashMap::new(),
            });
        }

        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let wallet = wallet_arc.lock().await;
        let balances = wallet.balances();
        let data = wallet.data();

        let mut by_federation = HashMap::new();
        for b in balances {
            let swap_fee = data
                .federations
                .get(&b.federation_id)
                .map(|r| r.info.fees.swap_fee_grains)
                .unwrap_or(1);
            let mut by_tree: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
            for n in &data.notes {
                if hex::encode(n.fed_id) == b.federation_id
                    && n.state == WalletNoteState::Unspent
                    && n.lock_hash == BEARER_LOCK_HASH
                {
                    by_tree.entry(n.tree_id).or_default().push(n.amount);
                }
            }

            let mut max_gross_4 = 0u64;
            let mut needing_consolidation = 0usize;
            for amounts in by_tree.values_mut() {
                amounts.sort_by(|a, b| b.cmp(a));
                let top4: u64 = amounts.iter().take(MAX_SWAP_INPUTS).copied().sum();
                if top4 > max_gross_4 {
                    max_gross_4 = top4;
                }
                if amounts.len() > MAX_SWAP_INPUTS {
                    needing_consolidation += amounts.len() - MAX_SWAP_INPUTS;
                }
            }
            let max_single_send = max_gross_4.saturating_sub(swap_fee);

            by_federation.insert(
                b.federation_id.clone(),
                EcashFederationWalletStats {
                    federation_id: b.federation_id,
                    balance_grains: b.unspent_grains,
                    unspent_note_count: b.unspent_note_count,
                    max_single_send_grains: max_single_send,
                    retired_tree_grains: b.retired_tree_grains,
                    notes_needing_consolidation: needing_consolidation,
                },
            );
        }

        Ok(StoreEcashWalletStats {
            initialized: true,
            by_federation,
        })
    }

    async fn receive_token(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        allowed_federation_id: &str,
        token_str: &str,
        min_net_grains: Option<u64>,
    ) -> AppResult<EcashReceiveResult> {
        let validated = prevalidate_bearer_token(token_str)?;
        let allowed_fed_hex = hex::encode(parse_federation_id_hex(allowed_federation_id)?);
        if validated.fed_id_hex != allowed_fed_hex {
            return Err(AppError::bad_request(
                "ECASH_UNTRUSTED_MINT",
                "Ecash token belongs to a mint that is not trusted by this store",
            ));
        }

        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;

        // Briefly read allowlisted guardian URLs and verify federation membership WITHOUT holding
        // the per-store write lock across network pre-checks or STARK semaphore wait!
        let guardian_urls = {
            let wallet = wallet_arc.lock().await;
            let Some(rec) = wallet.data().federations.get(&validated.fed_id_hex) else {
                return Err(AppError::bad_request(
                    "ECASH_UNTRUSTED_MINT",
                    "Ecash token belongs to a federation not joined by this store's wallet",
                ));
            };
            rec.guardian_urls.clone()
        };

        // Pre-check `/v1/checkstate`, live `/v1/info` swap fee, and `/v1/merkle/subtree` inclusion
        // BEFORE acquiring the wallet write lock, allocating HD counters, saving wallet.json, or proving!
        self.precheck_token_against_mint(&guardian_urls, network, &validated, min_net_grains)
            .await?;

        // Bound concurrent STARK proving across all stores.
        let _prover_permit = self
            .stark_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| {
                AppError::service_unavailable("ECASH_PROVER_BUSY", "Ecash prover pool closed")
            })?;

        let mut wallet = wallet_arc.lock().await;

        // Defense-in-depth: re-verify federation is still joined under the lock.
        if !wallet
            .data()
            .federations
            .contains_key(&validated.fed_id_hex)
        {
            return Err(AppError::bad_request(
                "ECASH_UNTRUSTED_MINT",
                "Ecash token belongs to a federation not joined by this store's wallet",
            ));
        }

        let receive_res = wallet.receive(&validated.raw_token).await;
        let (note, swap_resp) = match receive_res {
            Ok(v) => v,
            Err(err) => {
                // Clean up any zombie `PendingReceiveRecord` on definitive mint rejection (`4001`/`4002`)
                // so rejected tokens NEVER bloat `wallet.json` or stall restarts!
                if matches!(
                    err,
                    WalletError::Api {
                        code: 4001 | 4002,
                        ..
                    }
                ) {
                    let pending_rx_key = format!(
                        "{}:{}:{}",
                        validated.fed_id_hex,
                        validated.tree_id,
                        hex::encode(validated.nullifiers[0])
                    );
                    if wallet
                        .data_mut()
                        .pending_receives
                        .remove(&pending_rx_key)
                        .is_some()
                    {
                        let _ = self.save_wallet_blocking(store_id, &wallet).await;
                    }
                }
                return Err(map_wallet_error(err));
            }
        };

        let gross_grains = validated.total_in_grains;
        let net_grains = note.amount;
        let fee_grains = gross_grains.saturating_sub(net_grains);

        Ok(EcashReceiveResult {
            federation_id: validated.fed_id_hex,
            request_id: swap_resp.request_id,
            out_tree_id: note.tree_id,
            leaf_index: note.leaf_index,
            gross_grains,
            fee_grains,
            net_grains,
        })
    }

    async fn send_token(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        amount_grains: u64,
        memo: &str,
    ) -> AppResult<EcashSendResult> {
        if amount_grains == 0 {
            return Err(AppError::bad_request(
                "INVALID_AMOUNT",
                "Send amount must be at least 1 grain",
            ));
        }
        if i64::try_from(amount_grains).is_err() {
            return Err(AppError::bad_request(
                "AMOUNT_TOO_LARGE",
                "Send amount exceeds maximum supported integer grains",
            ));
        }
        let fed_id = parse_federation_id_hex(federation_id)?;
        let fed_key = hex::encode(fed_id);
        let _prover_permit = self
            .stark_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| {
                AppError::service_unavailable("ECASH_PROVER_BUSY", "Ecash prover pool closed")
            })?;
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;

        let res = wallet
            .send(&fed_id, amount_grains, memo)
            .await
            .map_err(map_wallet_error)?;

        Ok(EcashSendResult {
            token: res.token,
            federation_id: fed_key,
            request_id: res.swap.request_id,
            amount_grains: res.amount_grains,
            fee_grains: res.fee_grains,
            change_grains: res.change_grains,
        })
    }

    async fn melt(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        address: &str,
        amount_grains: u64,
        speed: EcashMeltSpeed,
    ) -> AppResult<EcashMeltResult> {
        if amount_grains < DUST_FLOOR_GRAINS {
            return Err(AppError::bad_request(
                "AMOUNT_BELOW_DUST",
                format!("Melt amount must be at least {DUST_FLOOR_GRAINS} grains (0.00005 XSL)"),
            ));
        }
        if i64::try_from(amount_grains).is_err() {
            return Err(AppError::bad_request(
                "AMOUNT_TOO_LARGE",
                "Melt amount exceeds maximum supported integer grains",
            ));
        }

        let fed_id = parse_federation_id_hex(federation_id)?;
        let fed_key = hex::encode(fed_id);
        let _prover_permit = self
            .stark_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| {
                AppError::service_unavailable("ECASH_PROVER_BUSY", "Ecash prover pool closed")
            })?;
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;

        let cash_speed = match speed {
            EcashMeltSpeed::Batched => MeltSpeed::Batched,
            EcashMeltSpeed::Immediate => MeltSpeed::Immediate,
        };

        // Enable Path-B refund note so failed/timed-out L1 melts return ecash cleanly.
        let sub = wallet
            .melt(&fed_id, address, amount_grains, cash_speed, true)
            .await
            .map_err(map_wallet_error)?;

        Ok(EcashMeltResult {
            quote_id: sub.quote.quote_id,
            request_id: sub.response.request_id,
            status: melt_state_str(sub.response.state).to_string(),
            federation_id: fed_key,
            amount_grains: sub.quote.amount_grains,
            fee_reserve_grains: sub.quote.fee_reserve_grains,
            l1_txid: sub.response.l1_txid.map(hex::encode),
        })
    }

    async fn poll_melt(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        quote_id: &str,
    ) -> AppResult<EcashMeltPollResult> {
        let quote_id = validate_quote_id(quote_id)?;
        let fed_id = parse_federation_id_hex(federation_id)?;
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;

        let q = wallet
            .poll_melt(&fed_id, quote_id)
            .await
            .map_err(map_wallet_error)?;

        // When a melt quote expires, upstream `Wallet::poll_melt` leaves inputs in `PendingMelt`.
        // Verify input nullifiers against `/v1/checkstate` and restore unspent notes (or mark spent)
        // so inputs are never stranded out of balance or blocking `delete_mint`!
        if q.state == MeltState::Expired {
            if let Some(rec) = wallet.data().pending_melts.get(quote_id).cloned() {
                let ids: HashSet<&str> = rec.input_note_ids.iter().map(String::as_str).collect();
                let mut check_indices: Vec<(usize, Hash32)> = Vec::new();
                for (idx, n) in wallet.data().notes.iter().enumerate() {
                    if (ids.contains(n.id.as_str())
                        || matches!(&n.state, WalletNoteState::PendingMelt { quote_id: qid } if qid == quote_id))
                        && matches!(n.state, WalletNoteState::PendingMelt { .. })
                    {
                        if let Ok(nf) = n.nullifier() {
                            check_indices.push((idx, nf));
                        }
                    }
                }
                if !check_indices.is_empty() {
                    if let Ok(client) = wallet.client_for(&fed_id) {
                        let req = CheckStateRequest {
                            tree_id: rec.in_tree_id,
                            nullifiers: check_indices.iter().map(|(_, nf)| *nf).collect(),
                        };
                        if let Ok(resp) = client.check_state(&req, None).await {
                            let mut changed = false;
                            for ((note_idx, _), st) in check_indices.iter().zip(resp.states.iter())
                            {
                                if let Some(note) = wallet.data_mut().notes.get_mut(*note_idx) {
                                    match st {
                                        NullifierState::Unspent => {
                                            note.state = WalletNoteState::Unspent;
                                            changed = true;
                                        }
                                        NullifierState::Spent => {
                                            note.state = WalletNoteState::Spent;
                                            changed = true;
                                        }
                                        NullifierState::Pending | NullifierState::Pruned => {}
                                    }
                                }
                            }
                            if changed {
                                self.save_wallet_blocking(store_id, &wallet).await?;
                            }
                        }
                    }
                }
            }
        }

        Ok(EcashMeltPollResult {
            status: melt_state_str(q.state).to_string(),
            l1_txid: q.l1_txid.map(hex::encode),
        })
    }

    async fn mint_quote(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        amount_grains: u64,
    ) -> AppResult<EcashMintQuoteResult> {
        if amount_grains < DUST_FLOOR_GRAINS {
            return Err(AppError::bad_request(
                "AMOUNT_BELOW_DUST",
                format!("Mint amount must be at least {DUST_FLOOR_GRAINS} grains (0.00005 XSL)"),
            ));
        }
        if i64::try_from(amount_grains).is_err() {
            return Err(AppError::bad_request(
                "AMOUNT_TOO_LARGE",
                "Mint amount exceeds maximum supported integer grains",
            ));
        }

        let fed_id = parse_federation_id_hex(federation_id)?;
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;

        let q = wallet
            .mint_quote(&fed_id, amount_grains)
            .await
            .map_err(map_wallet_error)?;

        Ok(EcashMintQuoteResult {
            quote_id: q.quote_id,
            address: q.address,
            amount_grains: q.amount_grains,
            state: mint_quote_state_str(q.state).to_string(),
            required_confirmations: q.required_confirmations,
            expiry_unix: q.expiry_unix,
        })
    }

    async fn mint_claim(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
        quote_id: &str,
    ) -> AppResult<EcashMintClaimResult> {
        let quote_id = validate_quote_id(quote_id)?;
        let fed_id = parse_federation_id_hex(federation_id)?;
        let fed_key = hex::encode(fed_id);
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;

        let q = wallet
            .poll_mint_quote(&fed_id, quote_id)
            .await
            .map_err(map_wallet_error)?;

        if q.state != MintQuoteState::Paid {
            return Ok(EcashMintClaimResult {
                federation_id: fed_key,
                quote_id: quote_id.to_string(),
                state: mint_quote_state_str(q.state).to_string(),
                minted_grains: 0,
            });
        }

        let (note, _resp) = wallet
            .mint(&fed_id, quote_id)
            .await
            .map_err(map_wallet_error)?;

        Ok(EcashMintClaimResult {
            federation_id: fed_key,
            quote_id: quote_id.to_string(),
            state: "issued".to_string(),
            minted_grains: note.amount,
        })
    }

    async fn consolidate_notes(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
    ) -> AppResult<EcashConsolidateResult> {
        let fed_id = parse_federation_id_hex(federation_id)?;
        let fed_key = hex::encode(fed_id);
        let _prover_permit = self
            .stark_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| {
                AppError::service_unavailable("ECASH_PROVER_BUSY", "Ecash prover pool closed")
            })?;
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;

        // First recover any previously interrupted consolidation WAL for this store.
        self.recover_consolidate_wal(store_id, &mut wallet).await?;

        wallet
            .sync_note_states(&fed_id)
            .await
            .map_err(map_wallet_error)?;
        let info = wallet
            .sync_federation(&fed_id)
            .await
            .map_err(map_wallet_error)?;
        let swap_fee = info.fees.swap_fee_grains;
        let out_tree_id = info.trees.active_tree_id;

        // Group unspent bearer notes by tree_id; pick the tree with the most notes (>= 2).
        let mut by_tree: BTreeMap<u32, Vec<WalletNote>> = BTreeMap::new();
        for n in &wallet.data().notes {
            if n.fed_id == fed_id
                && n.state == WalletNoteState::Unspent
                && n.lock_hash == BEARER_LOCK_HASH
            {
                by_tree.entry(n.tree_id).or_default().push(n.clone());
            }
        }

        let Some((in_tree_id, pool)) = by_tree
            .into_iter()
            .filter(|(_, notes)| notes.len() >= 2)
            .max_by_key(|(_, notes)| notes.len())
        else {
            return Err(AppError::bad_request(
                "ECASH_NOTHING_TO_CONSOLIDATE",
                "At least 2 unspent bearer notes in the same commitment tree are required to consolidate",
            ));
        };

        let batch = select_consolidation_batch(&pool, swap_fee).ok_or_else(|| {
            AppError::bad_request(
                "ECASH_NOTHING_TO_CONSOLIDATE",
                "Selected notes are too small to cover the mint swap fee",
            )
        })?;
        let total_in: u64 = batch.iter().map(|n| n.amount).sum();
        let out_amount = total_in - swap_fee;
        let inputs_merged = batch.len();

        let client = wallet.client_for(&fed_id).map_err(map_wallet_error)?;
        let (input_witnesses, nullifiers, in_lock_hashes, anchor_root) =
            prepare_consolidation_witnesses(&mut wallet, &fed_id, in_tree_id, &batch).await?;

        // Derive HD output note deterministically from the wallet mnemonic.
        let mnemonic = parse_mnemonic_24(wallet.mnemonic()).map_err(|e| {
            AppError::Internal(anyhow::anyhow!(
                "failed to parse ecash wallet mnemonic: {e}"
            ))
        })?;
        let master_seed = mnemonic_to_master_seed(&mnemonic, "");

        let counter = wallet
            .data_mut()
            .counters
            .allocate_next(&fed_id, out_tree_id)
            .map_err(|e| {
                AppError::Internal(anyhow::anyhow!("HD counter allocation failed: {e}"))
            })?;
        // Persist incremented counter BEFORE proving/submitting so monotonic counter never reuses.
        self.save_wallet_blocking(store_id, &wallet).await?;

        let new_secret = derive_note_secret(&master_seed, &fed_id, out_tree_id, counter);
        let new_note_id = compute_note_id(&new_secret);
        let new_cm = compute_commitment(
            &fed_id,
            out_tree_id,
            out_amount,
            &BEARER_LOCK_HASH,
            &new_note_id,
        )
        .map_err(|e| AppError::Internal(anyhow::anyhow!("commitment computation failed: {e}")))?;
        let hint =
            encrypt_recovery_hint(&new_secret, out_amount, &BEARER_LOCK_HASH).map_err(|e| {
                AppError::Internal(anyhow::anyhow!("recovery hint encryption failed: {e}"))
            })?;

        let request_id = format!("consolidate_{}", Uuid::new_v4().simple());
        let recovery_hints = vec![hint];
        let bind_digest = compute_swap_bind_digest(&request_id, &recovery_hints);

        let pub_inputs = SwapMeltPublicInputs {
            federation_id: fed_id,
            in_tree_id,
            out_tree_id,
            anchor_root,
            nullifiers: nullifiers.clone(),
            out_commitments: vec![new_cm],
            in_lock_hashes: in_lock_hashes.clone(),
            melt_amount: 0,
            fee: swap_fee,
            bind_digest,
        };
        let witness = SwapMeltWitness {
            inputs: input_witnesses,
            outputs: vec![OutputNoteWitness {
                out_note_id: new_note_id,
                out_amount,
                out_lock_hash: BEARER_LOCK_HASH,
            }],
        };

        let proof = tokio::task::spawn_blocking(move || prove_swap_melt(&pub_inputs, &witness))
            .await
            .map_err(|e| AppError::Internal(anyhow::anyhow!("STARK prover join error: {e}")))?
            .map_err(|e| AppError::Internal(anyhow::anyhow!("STARK proving failed: {e}")))?;

        let swap_req = SwapRequest {
            request_id: request_id.clone(),
            in_tree_id,
            out_tree_id,
            anchor_root,
            nullifiers,
            out_commitments: vec![new_cm],
            in_lock_hashes,
            fee: swap_fee,
            bind_digest,
            stark_proof_b64: BASE64_STANDARD.encode(proof.as_bytes()),
            lock_witnesses: Vec::new(),
            recovery_hints,
        };

        // Persist WAL record with `fsync` BEFORE submitting `client.swap()` so a crash or dropped
        // HTTP response after mint commit is cleanly recovered on restart!
        let wal_path = self.store_consolidate_wal_file(store_id);
        let wal_record = ConsolidateWalRecord {
            request_id: request_id.clone(),
            fed_id_hex: fed_key.clone(),
            in_tree_id,
            out_tree_id,
            hd_counter: counter,
            out_amount,
            input_note_ids: batch.iter().map(|n| n.id.clone()).collect(),
            swap_request: swap_req.clone(),
        };
        write_wal_atomic(&wal_path, &wal_record)?;

        let swap_resp = match client.swap(&swap_req).await {
            Ok(r) => r,
            Err(err) => {
                if matches!(
                    err,
                    WalletError::Api {
                        status: 400..=499,
                        ..
                    }
                ) {
                    let _ = fs::remove_file(&wal_path);
                }
                return Err(map_wallet_error(err));
            }
        };
        verify_swap_response(&info, &swap_resp, 1).map_err(map_wallet_error)?;

        let out_leaf_index = *swap_resp.leaf_indices.first().ok_or_else(|| {
            AppError::Internal(anyhow::anyhow!("swap response missing output leaf index"))
        })?;

        let spent_ids: HashSet<&str> = batch.iter().map(|n| n.id.as_str()).collect();
        for n in &mut wallet.data_mut().notes {
            if spent_ids.contains(n.id.as_str()) {
                n.state = WalletNoteState::Spent;
            }
        }
        wallet.data_mut().notes.push(WalletNote {
            id: Uuid::new_v4().to_string(),
            fed_id,
            tree_id: out_tree_id,
            leaf_index: out_leaf_index,
            amount: out_amount,
            lock_hash: BEARER_LOCK_HASH,
            lock_desc: None,
            secret: *new_secret,
            hd_counter: Some(counter),
            state: WalletNoteState::Unspent,
            cached_path: None,
            cached_anchor_root: None,
        });
        self.save_wallet_blocking(store_id, &wallet).await?;
        let _ = fs::remove_file(&wal_path);

        Ok(EcashConsolidateResult {
            federation_id: fed_key,
            inputs_merged,
            fee_grains: swap_fee,
            output_grains: out_amount,
            request_id: swap_resp.request_id,
        })
    }

    async fn migrate_retired_notes(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
        federation_id: &str,
    ) -> AppResult<EcashMigrateResult> {
        let fed_id = parse_federation_id_hex(federation_id)?;
        let fed_key = hex::encode(fed_id);
        let _prover_permit = self
            .stark_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| {
                AppError::service_unavailable("ECASH_PROVER_BUSY", "Ecash prover pool closed")
            })?;
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;

        let before_total = wallet.balance_for_federation(&fed_id);
        let before_retired: u64 = wallet
            .balances()
            .into_iter()
            .find(|b| b.federation_id == fed_key)
            .map(|b| b.retired_tree_grains)
            .unwrap_or(0);

        let migrated_notes = wallet
            .migrate_retired_notes(&fed_id)
            .await
            .map_err(map_wallet_error)?;

        let after_total = wallet.balance_for_federation(&fed_id);
        let after_retired: u64 = wallet
            .balances()
            .into_iter()
            .find(|b| b.federation_id == fed_key)
            .map(|b| b.retired_tree_grains)
            .unwrap_or(0);

        let migrated_grains = before_retired.saturating_sub(after_retired);
        let fee_grains = before_total.saturating_sub(after_total);

        Ok(EcashMigrateResult {
            federation_id: fed_key,
            migrated_notes,
            migrated_grains,
            fee_grains,
        })
    }

    async fn recover_pending_for_store(
        &self,
        store_id: &str,
        network: ScrupleNetwork,
    ) -> AppResult<()> {
        if !self.is_initialized(store_id).await {
            return Ok(());
        }
        let wallet_arc = self.get_or_open_wallet(store_id, network).await?;
        let mut wallet = wallet_arc.lock().await;
        let _summary = wallet.recover_pending().await.map_err(map_wallet_error)?;
        self.recover_consolidate_wal(store_id, &mut wallet).await?;
        Ok(())
    }
}

/// Select up to `MAX_SWAP_INPUTS` notes from `pool` (all same tree) for consolidation:
/// 1. Prefer the smallest `MAX_SWAP_INPUTS` notes (sweeps dust first).
/// 2. If their sum `<= swap_fee`, try 1 largest + up to 3 smallest.
/// 3. If still `<= swap_fee`, try the top `MAX_SWAP_INPUTS` largest notes before giving up.
fn select_consolidation_batch(pool: &[WalletNote], swap_fee: u64) -> Option<Vec<WalletNote>> {
    if pool.len() < 2 {
        return None;
    }

    // Attempt 1: smallest notes first.
    let mut asc = pool.to_vec();
    asc.sort_by_key(|n| n.amount);
    let smallest_batch: Vec<WalletNote> = asc.iter().take(MAX_SWAP_INPUTS).cloned().collect();
    if smallest_batch.len() >= 2 && smallest_batch.iter().map(|n| n.amount).sum::<u64>() > swap_fee
    {
        return Some(smallest_batch);
    }

    // Attempt 2: 1 largest + smallest remaining.
    let mut desc = pool.to_vec();
    desc.sort_by_key(|n| std::cmp::Reverse(n.amount));
    let mut mixed_pool = desc.clone();
    let mut mixed_batch = Vec::with_capacity(MAX_SWAP_INPUTS);
    mixed_batch.push(mixed_pool.remove(0));
    while mixed_batch.len() < MAX_SWAP_INPUTS && !mixed_pool.is_empty() {
        mixed_batch.push(mixed_pool.pop().unwrap());
    }
    if mixed_batch.len() >= 2 && mixed_batch.iter().map(|n| n.amount).sum::<u64>() > swap_fee {
        return Some(mixed_batch);
    }

    // Attempt 3: top MAX_SWAP_INPUTS largest notes (covers e.g. [1,1,1,1,4,4] with swap_fee = 8).
    let largest_batch: Vec<WalletNote> = desc.into_iter().take(MAX_SWAP_INPUTS).collect();
    if largest_batch.len() >= 2 && largest_batch.iter().map(|n| n.amount).sum::<u64>() > swap_fee {
        return Some(largest_batch);
    }

    None
}

fn ensure_private_dir(path: &Path) -> AppResult<()> {
    fs::create_dir_all(path).map_err(|e| {
        AppError::Internal(anyhow::anyhow!(
            "failed to create ecash directory {}: {e}",
            path.display()
        ))
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn write_wal_atomic(path: &Path, record: &ConsolidateWalRecord) -> AppResult<()> {
    let bytes = serde_json::to_vec_pretty(record)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("serialize consolidate WAL: {e}")))?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut opts = OpenOptions::new();
        opts.create(true).write(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp).map_err(|e| {
            AppError::Internal(anyhow::anyhow!(
                "failed to open consolidate WAL tmp {}: {e}",
                tmp.display()
            ))
        })?;
        f.write_all(&bytes)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("write consolidate WAL: {e}")))?;
        f.sync_all()
            .map_err(|e| AppError::Internal(anyhow::anyhow!("fsync consolidate WAL: {e}")))?;
    }
    fs::rename(&tmp, path)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("rename consolidate WAL: {e}")))?;
    #[cfg(unix)]
    if let Some(parent) = path.parent() {
        if let Ok(dir_fd) = File::open(parent) {
            let _ = dir_fd.sync_all();
        }
    }
    Ok(())
}

async fn prepare_consolidation_witnesses(
    wallet: &mut Wallet,
    fed_id: &Hash32,
    in_tree_id: u32,
    selected: &[WalletNote],
) -> AppResult<(Vec<InputNoteWitness>, Vec<Hash32>, Vec<Hash32>, Hash32)> {
    let client = wallet.client_for(fed_id).map_err(map_wallet_error)?;
    let fed_key = hex::encode(fed_id);
    let info = wallet
        .data()
        .federations
        .get(&fed_key)
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Federation not joined"))?
        .info
        .clone();

    let mut last_err = None;
    for _ in 0..SUBTREE_SYNC_MAX_ATTEMPTS {
        let root_resp = client
            .merkle_root(in_tree_id)
            .await
            .map_err(map_wallet_error)?;
        verify_merkle_root_response(&info, &root_resp).map_err(map_wallet_error)?;
        let anchor_root = root_resp.anchor_root;

        let mut witnesses = Vec::with_capacity(selected.len());
        let mut nullifiers = Vec::with_capacity(selected.len());
        let mut lock_hashes = Vec::with_capacity(selected.len());
        let mut mismatch = false;

        for note in selected {
            let cm = note.commitment().map_err(map_wallet_error)?;
            let nf = note.nullifier().map_err(map_wallet_error)?;
            let (path, path_root) = wallet
                .fetch_verified_path_via_subtree(fed_id, in_tree_id, note.leaf_index, &cm)
                .await
                .map_err(map_wallet_error)?;
            if path_root != anchor_root {
                mismatch = true;
                last_err = Some("Merkle root advanced during subtree sync".to_string());
                break;
            }
            let siblings: [Hash32; scruple_cash_core::TREE_DEPTH] =
                path.siblings.try_into().map_err(|_| {
                    AppError::Internal(anyhow::anyhow!(
                        "Merkle path length mismatch (expected {})",
                        scruple_cash_core::TREE_DEPTH
                    ))
                })?;
            witnesses.push(InputNoteWitness {
                secret: note.secret,
                amount: note.amount,
                leaf_index: note.leaf_index,
                merkle_path: siblings,
            });
            nullifiers.push(nf);
            lock_hashes.push(note.lock_hash);
        }

        if !mismatch {
            return Ok((witnesses, nullifiers, lock_hashes, anchor_root));
        }
    }

    Err(AppError::service_unavailable(
        "ECASH_MINT_SYNC_RETRY",
        last_err.unwrap_or_else(|| "Failed to obtain consistent Merkle anchor root".to_string()),
    ))
}

pub fn to_cash_network(n: ScrupleNetwork) -> Network {
    match n {
        ScrupleNetwork::Mainnet => Network::Mainnet,
        ScrupleNetwork::Testnet => Network::Testnet,
        ScrupleNetwork::Devnet => Network::Devnet,
    }
}

pub fn from_cash_network(n: Network) -> ScrupleNetwork {
    match n {
        Network::Mainnet => ScrupleNetwork::Mainnet,
        Network::Testnet => ScrupleNetwork::Testnet,
        Network::Devnet => ScrupleNetwork::Devnet,
    }
}

fn federation_status_str(s: FederationStatus) -> &'static str {
    match s {
        FederationStatus::Active => "active",
        FederationStatus::Migrating => "migrating",
    }
}

fn melt_state_str(s: MeltState) -> &'static str {
    match s {
        MeltState::Unpaid => "unpaid",
        MeltState::Pending => "pending",
        MeltState::AwaitingRefill => "awaiting_refill",
        MeltState::Broadcast => "broadcast",
        MeltState::Confirmed => "confirmed",
        MeltState::Refunded => "refunded",
        MeltState::Expired => "expired",
    }
}

fn mint_quote_state_str(s: MintQuoteState) -> &'static str {
    match s {
        MintQuoteState::Unpaid => "unpaid",
        MintQuoteState::SeenMempool => "seen_mempool",
        MintQuoteState::Paid => "paid",
        MintQuoteState::Issued => "issued",
        MintQuoteState::Expired => "expired",
        MintQuoteState::DoubleSpendDetected => "double_spend_detected",
    }
}

pub fn map_wallet_error(err: WalletError) -> AppError {
    match err {
        WalletError::Api {
            status: _,
            code,
            detail,
        } => match code {
            4001 | 4002 => AppError::conflict(
                "ECASH_TOKEN_ALREADY_SPENT",
                "This ecash token has already been spent",
            ),
            4003 => AppError::conflict(
                "ECASH_TOKEN_PENDING",
                "This ecash token is currently pending in another transaction",
            ),
            1005 => AppError::bad_request("ECASH_QUOTE_EXPIRED", detail),
            2001 => AppError::bad_request("ECASH_QUOTE_UNPAID", detail),
            4290 => AppError::TooManyRequests,
            5001..=5004 => AppError::service_unavailable("ECASH_MINT_UNAVAILABLE", detail),
            _ => AppError::bad_request("ECASH_MINT_ERROR", format!("Mint error ({code}): {detail}")),
        },
        WalletError::UnknownFederation(fed) => AppError::bad_request(
            "ECASH_UNTRUSTED_MINT",
            format!("Federation {fed} is not configured for this store"),
        ),
        WalletError::NetworkMismatch { expected, actual } => AppError::bad_request(
            "ECASH_NETWORK_MISMATCH",
            format!("Mint network mismatch: store is on {expected}, mint is on {actual}"),
        ),
        WalletError::SoftBalanceCapExceeded {
            current_grains,
            incoming_grains,
            cap_grains,
            ..
        } => AppError::conflict(
            "ECASH_SOFT_CAP_EXCEEDED",
            format!(
                "Mint soft balance cap exceeded (current {current_grains} + incoming {incoming_grains} > cap {cap_grains} grains)"
            ),
        ),
        WalletError::InsufficientBalance { needed, available } => AppError::bad_request(
            "ECASH_INSUFFICIENT_BALANCE",
            format!(
                "Insufficient ecash balance in a single 4-input swap (need {needed} grains, available {available} grains; try consolidating notes if total balance is sufficient)"
            ),
        ),
        WalletError::InvalidArgument(msg) => AppError::bad_request("ECASH_INVALID_ARGUMENT", msg),
        WalletError::InvalidFederation(msg) | WalletError::InvalidAttestation(msg) => {
            AppError::bad_request("ECASH_ATTESTATION_FAILED", msg)
        }
        WalletError::InvalidSubtree(msg) => AppError::bad_request(
            "ECASH_INVALID_TOKEN",
            format!("Invalid ecash token commitment proof: {msg}"),
        ),
        WalletError::Core(e) => AppError::bad_request("ECASH_INVALID_TOKEN", e.to_string()),
        WalletError::Transport(msg) | WalletError::Timeout(msg) => {
            AppError::service_unavailable("ECASH_MINT_UNREACHABLE", msg)
        }
        other => AppError::Internal(anyhow::anyhow!("ecash wallet error: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_note(id: &str, amount: u64) -> WalletNote {
        WalletNote {
            id: id.to_string(),
            fed_id: [0x11; 32],
            tree_id: 0,
            leaf_index: 0,
            amount,
            lock_hash: BEARER_LOCK_HASH,
            lock_desc: None,
            secret: [0x22; 32],
            hd_counter: None,
            state: WalletNoteState::Unspent,
            cached_path: None,
            cached_anchor_root: None,
        }
    }

    #[test]
    fn consolidation_fallback_uses_top_largest_when_mixed_insufficient() {
        // [1, 1, 1, 1, 4, 4] with swap_fee = 8:
        // smallest 4 = 4 <= 8; 1 largest + 3 smallest = 7 <= 8; top 4 largest = 10 > 8!
        let pool = vec![
            dummy_note("a", 1),
            dummy_note("b", 1),
            dummy_note("c", 1),
            dummy_note("d", 1),
            dummy_note("e", 4),
            dummy_note("f", 4),
        ];
        let batch = select_consolidation_batch(&pool, 8).expect("should select [4, 4, 1, 1]");
        assert_eq!(batch.len(), 4);
        let sum: u64 = batch.iter().map(|n| n.amount).sum();
        assert_eq!(sum, 10);
    }

    #[test]
    fn invalid_subtree_maps_to_400_ecash_invalid_token() {
        let err = map_wallet_error(WalletError::InvalidSubtree("leaf mismatch".into()));
        assert!(matches!(
            err,
            AppError::BadRequest {
                code: "ECASH_INVALID_TOKEN",
                ..
            }
        ));
    }
}
