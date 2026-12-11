//! Hot wallet lifecycle (create/import/backup), automatic HD invoice allocation,
//! multi-mode balance & transaction history aggregation, fee estimation, and
//! concurrency-safe SQIsign spend execution.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use serde_json::json;
use sqlx::SqlitePool;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use zeroize::Zeroizing;

use crate::auth::crypto::{decrypt_secret, encrypt_secret};
use crate::core::dto::{
    format_signed_grains_as_xsl, GeneratedReceiveAddressResponse, HotWalletCreateResponse,
    HotWalletImportResponse, WalletBalanceResponse, WalletFeeEstimateResponse,
    WalletReceiveAddressDto, WalletReceiveResponse, WalletSendResponse, WalletTransactionItemDto,
    WalletTransactionsResponse,
};
use crate::db::models::{HotWalletAddressRow, InvoiceRow, StoreHotWalletRow, StoreRow};
use crate::db::repo::{
    self, CreateHotWalletParams, HotInvoiceAddressSource, NewHotWalletAddress, NewInvoiceRequest,
    NewWalletBroadcast,
};
use crate::error::{AppError, AppResult};
use crate::scruple::address::parse_and_validate_address;
use crate::scruple::hd::{
    derive_address, generate_mnemonic_wallet, import_mnemonic_wallet, DerivedAddress,
};
use crate::scruple::tx::{
    build_and_sign_send_max, build_and_sign_spend, estimate_spend_fee, TxBuildRequest,
};
use crate::traits::ScrupleGateway;
use crate::types::{
    format_grains_as_xsl, parse_xsl_to_grains, NodeUtxo, Outpoint, ScrupleNetwork, WalletMode,
    ADDR_VERSION_V1, DUST_FLOOR_GRAINS, MIN_RELAY_FEE_PER_BYTE,
};

const MAX_GAP_SCAN_ADDRS: usize = 500;
const MAX_SKIP_SEEN_STEPS: u32 = 50;

/// Per-store async mutex registry used to serialize concurrent hot-wallet spends,
/// receive address generations, and hot-wallet invoice allocations so two simultaneous
/// requests can never double-select the same UTXOs or collide on HD indices.
/// Uses `Weak` references so idle entries are automatically evicted without leaking memory.
#[derive(Clone, Default)]
pub struct StoreLocks {
    inner: Arc<AsyncMutex<HashMap<String, Weak<AsyncMutex<()>>>>>,
}

impl StoreLocks {
    pub async fn lock_store(&self, store_id: &str) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut map = self.inner.lock().await;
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
}

/// Bounded, auto-evicting per-invoice async mutex registry shared across checkout ecash
/// redemption, `PaymentWatcher` invoice reconciliation/expiry, and admin invoice invalidation.
/// Uses `Weak<AsyncMutex<()>>` so released locks are pruned and cannot be leaked by traffic.
#[derive(Clone, Default)]
pub struct InvoiceLocks {
    inner: Arc<AsyncMutex<HashMap<String, Weak<AsyncMutex<()>>>>>,
}

impl InvoiceLocks {
    pub async fn lock_invoice(&self, invoice_id: &str) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut map = self.inner.lock().await;
            map.retain(|_, weak| weak.strong_count() > 0);
            if let Some(existing) = map.get(invoice_id).and_then(Weak::upgrade) {
                existing
            } else {
                let fresh = Arc::new(AsyncMutex::new(()));
                map.insert(invoice_id.to_string(), Arc::downgrade(&fresh));
                fresh
            }
        };
        mutex.lock_owned().await
    }

    /// Prune released lock entries and return the number of currently active invoice locks.
    pub async fn active_count(&self) -> usize {
        let mut map = self.inner.lock().await;
        map.retain(|_, weak| weak.strong_count() > 0);
        map.len()
    }
}

pub fn encrypt_master_seed(master_key: &[u8; 32], master_seed: &[u8; 64]) -> AppResult<String> {
    let hex_seed = Zeroizing::new(hex::encode(master_seed));
    encrypt_secret(master_key, &hex_seed).map_err(AppError::Internal)
}

pub fn decrypt_master_seed(
    master_key: &[u8; 32],
    encrypted: &str,
) -> AppResult<Zeroizing<[u8; 64]>> {
    let hex_seed =
        Zeroizing::new(decrypt_secret(master_key, encrypted).map_err(AppError::Internal)?);
    let raw = Zeroizing::new(
        hex::decode(&*hex_seed)
            .map_err(|e| AppError::Internal(anyhow::anyhow!("corrupted master seed hex: {e}")))?,
    );
    if raw.len() != 64 {
        return Err(AppError::Internal(anyhow::anyhow!(
            "decrypted master seed has invalid length {}",
            raw.len()
        )));
    }
    let mut out = Zeroizing::new([0u8; 64]);
    out.copy_from_slice(&raw);
    Ok(out)
}

fn derived_to_new_row(
    d: &DerivedAddress,
    label: Option<String>,
    assigned_invoice_id: Option<String>,
) -> NewHotWalletAddress {
    NewHotWalletAddress {
        hd_index: i64::from(d.hd_index),
        is_change: d.is_change,
        address: d.address.clone(),
        addr_hash: d.addr_hash_hex.to_ascii_lowercase(),
        pubkey_hex: d.pubkey_hex.clone(),
        label,
        assigned_invoice_id,
    }
}

fn parse_addr_hash_32(hex_str: &str) -> AppResult<[u8; 32]> {
    let bytes = hex::decode(hex_str)
        .map_err(|e| AppError::Internal(anyhow::anyhow!("invalid addr_hash hex: {e}")))?;
    if bytes.len() != 32 {
        return Err(AppError::Internal(anyhow::anyhow!(
            "addr_hash hex must decode to 32 bytes"
        )));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    Ok(arr)
}

/// Resolve mutually exclusive `amount_grains` / `amount_xsl` for wallet sends/estimates,
/// enforcing `>= DUST_FLOOR_GRAINS` with Phase 2 error code `AMOUNT_BELOW_DUST`.
pub fn resolve_spend_amount(
    amount_grains: Option<u64>,
    amount_xsl: Option<&str>,
) -> AppResult<u64> {
    let grains = match (amount_grains, amount_xsl) {
        (Some(_), Some(_)) => {
            return Err(AppError::bad_request(
                "AMBIGUOUS_AMOUNT",
                "Provide either amount_grains or amount_xsl, not both",
            ));
        }
        (None, None) => {
            return Err(AppError::bad_request(
                "MISSING_AMOUNT",
                "Either amount_grains or amount_xsl is required",
            ));
        }
        (Some(g), None) => g,
        (None, Some(xsl)) => {
            parse_xsl_to_grains(xsl).map_err(|msg| AppError::bad_request("INVALID_AMOUNT", msg))?
        }
    };

    if grains < DUST_FLOOR_GRAINS {
        return Err(AppError::bad_request(
            "AMOUNT_BELOW_DUST",
            format!("Amount must be at least {DUST_FLOOR_GRAINS} grains (0.00005 XSL)"),
        ));
    }
    if grains > i64::MAX as u64 {
        return Err(AppError::bad_request(
            "AMOUNT_TOO_LARGE",
            "Amount exceeds maximum supported integer grains",
        ));
    }
    Ok(grains)
}

/// Create a fresh 24-word BIP-39 SQIsign HD hot wallet for `store_id`.
/// Returns the 24-word mnemonic ONCE (never stored in plaintext).
#[allow(clippy::too_many_arguments)]
pub async fn create_hot_wallet(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    master_key: &[u8; 32],
    store_locks: &StoreLocks,
    store_id: &str,
    actor_user_id: &str,
    activate: bool,
    ip_address: Option<&str>,
) -> AppResult<HotWalletCreateResponse> {
    let _guard = store_locks.lock_store(store_id).await;

    let store = repo::get_store_by_id(db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    if repo::get_store_hot_wallet(db, store_id).await?.is_some() {
        return Err(AppError::conflict(
            "HOT_WALLET_ALREADY_EXISTS",
            "This store already has an initialized hot wallet",
        ));
    }

    let network = scruple.current_network().await;

    let (generated, first_addr) = tokio::task::spawn_blocking(move || {
        let wallet = generate_mnemonic_wallet()?;
        let first = derive_address(&wallet.master_seed, 0, network);
        Ok::<_, String>((wallet, first))
    })
    .await
    .map_err(|e| AppError::Internal(anyhow::anyhow!("hot wallet keygen task failed: {e}")))?
    .map_err(|e| AppError::Internal(anyhow::anyhow!("hot wallet generation failed: {e}")))?;

    let master_seed_encrypted = encrypt_master_seed(master_key, &generated.master_seed)?;
    let initial_addresses = vec![derived_to_new_row(
        &first_addr,
        Some("Initial".to_string()),
        None,
    )];

    repo::create_store_hot_wallet_atomic(
        db,
        CreateHotWalletParams {
            store_id: store_id.to_string(),
            master_seed_encrypted,
            mnemonic_backed_up: false,
            next_receive_index: 2,
            next_change_index: 1,
            created_by_user_id: actor_user_id.to_string(),
        },
        &initial_addresses,
        activate,
    )
    .await?;

    let wallet_mode = if activate {
        WalletMode::HotWallet.as_str().to_string()
    } else {
        store.wallet_mode
    };

    let _ = repo::insert_audit_log(
        db,
        Some(actor_user_id),
        Some(store_id),
        "wallet.hot_created",
        &json!({ "activated": activate, "first_address": first_addr.address }).to_string(),
        ip_address,
    )
    .await;

    Ok(HotWalletCreateResponse {
        mnemonic: generated.mnemonic.to_string(),
        first_address: first_addr.address,
        addr_hash: first_addr.addr_hash_hex,
        wallet_mode,
        mnemonic_backed_up: false,
    })
}

/// Scan an even (receive) or odd (change) HD derivation branch using `seen_addresses`
/// up to `gap_limit` consecutive unseen addresses.
/// Returns `(all_derived_to_cache, seen_count, next_unused_index)`.
async fn gap_scan_branch(
    master_seed: Zeroizing<[u8; 64]>,
    scruple: &dyn ScrupleGateway,
    network: ScrupleNetwork,
    is_change: bool,
    gap_limit: usize,
) -> AppResult<(Vec<DerivedAddress>, usize, u32)> {
    let start_index: u32 = if is_change { 1 } else { 0 };
    let mut cursor = start_index;
    let mut consecutive_unseen: usize = 0;
    let mut derived_all: Vec<DerivedAddress> = Vec::new();
    let mut last_seen_pos: Option<usize> = None;
    let mut seen_count: usize = 0;

    while consecutive_unseen < gap_limit && derived_all.len() < MAX_GAP_SCAN_ADDRS {
        let remaining_budget = MAX_GAP_SCAN_ADDRS - derived_all.len();
        let batch_size = gap_limit.min(remaining_budget);
        let seed_copy = master_seed.clone();
        let batch_start = cursor;

        let batch = tokio::task::spawn_blocking(move || {
            let mut out = Vec::with_capacity(batch_size);
            let mut idx = batch_start;
            for _ in 0..batch_size {
                out.push(derive_address(&seed_copy, idx, network));
                idx = idx.saturating_add(2);
            }
            out
        })
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("HD gap scan task failed: {e}")))?;

        let hashes: Vec<String> = batch
            .iter()
            .map(|d| d.addr_hash_hex.to_ascii_lowercase())
            .collect();
        let seen_set = scruple.seen_addresses(&hashes).await.map_err(|err| {
            AppError::service_unavailable(
                "NODE_UNAVAILABLE",
                format!("Cannot scan existing addresses on Scruple node ({err})"),
            )
        })?;

        for item in batch {
            let pos = derived_all.len();
            let is_seen = seen_set.contains(&item.addr_hash_hex.to_ascii_lowercase());
            derived_all.push(item);
            if is_seen {
                seen_count += 1;
                last_seen_pos = Some(pos);
                consecutive_unseen = 0;
            } else {
                consecutive_unseen += 1;
            }
            cursor = cursor.saturating_add(2);
        }
    }

    let (to_cache, next_index) = match last_seen_pos {
        Some(last_pos) => {
            let next_idx = derived_all[last_pos].hd_index.saturating_add(2);
            derived_all.truncate(last_pos + 1);
            (derived_all, next_idx)
        }
        None => {
            if !is_change && !derived_all.is_empty() {
                derived_all.truncate(1); // Always cache index 0 for receive
                (derived_all, 2)
            } else {
                (Vec::new(), start_index)
            }
        }
    };

    Ok((to_cache, seen_count, next_index))
}

/// Import an existing BIP-39 recovery phrase, run a gap-limit scan on even & odd HD branches,
/// encrypt & store the 64-byte master seed, and cache discovered addresses.
#[allow(clippy::too_many_arguments)]
pub async fn import_hot_wallet(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    master_key: &[u8; 32],
    store_locks: &StoreLocks,
    store_id: &str,
    actor_user_id: &str,
    mnemonic: &str,
    activate: bool,
    gap_limit: usize,
    ip_address: Option<&str>,
) -> AppResult<HotWalletImportResponse> {
    let _guard = store_locks.lock_store(store_id).await;

    let store = repo::get_store_by_id(db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    if repo::get_store_hot_wallet(db, store_id).await?.is_some() {
        return Err(AppError::conflict(
            "HOT_WALLET_ALREADY_EXISTS",
            "This store already has an initialized hot wallet",
        ));
    }

    let gap_limit = gap_limit.clamp(1, 100);
    let phrase_owned = Zeroizing::new(mnemonic.trim().to_string());
    let generated = tokio::task::spawn_blocking(move || import_mnemonic_wallet(&phrase_owned))
        .await
        .map_err(|e| AppError::Internal(anyhow::anyhow!("mnemonic import task failed: {e}")))?
        .map_err(|msg| AppError::bad_request("INVALID_MNEMONIC", msg))?;

    let network = scruple.current_network().await;

    let (receive_addrs, discovered_receive_count, next_receive_index) = gap_scan_branch(
        generated.master_seed.clone(),
        scruple,
        network,
        false,
        gap_limit,
    )
    .await?;

    let (change_addrs, discovered_change_count, next_change_index) = gap_scan_branch(
        generated.master_seed.clone(),
        scruple,
        network,
        true,
        gap_limit,
    )
    .await?;

    let first_address = receive_addrs
        .first()
        .map(|d| d.address.clone())
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("index 0 receive address missing")))?;

    let mut initial_rows = Vec::with_capacity(receive_addrs.len() + change_addrs.len());
    for d in &receive_addrs {
        initial_rows.push(derived_to_new_row(d, None, None));
    }
    for d in &change_addrs {
        initial_rows.push(derived_to_new_row(d, None, None));
    }

    let master_seed_encrypted = encrypt_master_seed(master_key, &generated.master_seed)?;

    repo::create_store_hot_wallet_atomic(
        db,
        CreateHotWalletParams {
            store_id: store_id.to_string(),
            master_seed_encrypted,
            mnemonic_backed_up: true,
            next_receive_index: i64::from(next_receive_index),
            next_change_index: i64::from(next_change_index),
            created_by_user_id: actor_user_id.to_string(),
        },
        &initial_rows,
        activate,
    )
    .await?;

    let wallet_mode = if activate {
        WalletMode::HotWallet.as_str().to_string()
    } else {
        store.wallet_mode
    };

    let _ = repo::insert_audit_log(
        db,
        Some(actor_user_id),
        Some(store_id),
        "wallet.hot_imported",
        &json!({
            "activated": activate,
            "discovered_receive_count": discovered_receive_count,
            "discovered_change_count": discovered_change_count
        })
        .to_string(),
        ip_address,
    )
    .await;

    Ok(HotWalletImportResponse {
        first_address,
        discovered_receive_count,
        discovered_change_count,
        wallet_mode,
        mnemonic_backed_up: true,
    })
}

/// Derive a fresh unused HD address on the even (receive) or odd (change) branch,
/// skipping any address already seen on-chain when the node is reachable.
async fn derive_next_unused_hd_address(
    master_seed: Zeroizing<[u8; 64]>,
    scruple: &dyn ScrupleGateway,
    network: ScrupleNetwork,
    start_index: u32,
) -> AppResult<(DerivedAddress, u32)> {
    let mut candidate_idx = start_index;
    for _ in 0..MAX_SKIP_SEEN_STEPS {
        let seed_copy = master_seed.clone();
        let idx = candidate_idx;
        let derived = tokio::task::spawn_blocking(move || derive_address(&seed_copy, idx, network))
            .await
            .map_err(|e| {
                AppError::Internal(anyhow::anyhow!("HD address derivation task failed: {e}"))
            })?;

        let hash_lower = derived.addr_hash_hex.to_ascii_lowercase();
        let already_seen = match scruple
            .seen_addresses(std::slice::from_ref(&hash_lower))
            .await
        {
            Ok(seen) => seen.contains(&hash_lower),
            Err(err) => {
                tracing::warn!(error = %err, "seen_addresses check skipped while deriving HD address");
                false
            }
        };

        if !already_seen {
            return Ok((derived, candidate_idx.saturating_add(2)));
        }
        candidate_idx = candidate_idx.saturating_add(2);
    }

    Err(AppError::conflict(
        "HD_ADDRESS_GAP_EXCEEDED",
        "Too many consecutive HD addresses were already used on-chain",
    ))
}

/// Automatically allocate an unused even HD receive address for a new invoice when
/// `store.wallet_mode == 'hot_wallet'`.
pub async fn allocate_hot_wallet_invoice(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    master_key: &[u8; 32],
    store_locks: &StoreLocks,
    req: NewInvoiceRequest,
) -> AppResult<InvoiceRow> {
    let _guard = store_locks.lock_store(&req.store_id).await;

    let hw = repo::get_store_hot_wallet(db, &req.store_id)
        .await?
        .ok_or_else(|| {
            AppError::bad_request(
                "HOT_WALLET_NOT_INITIALIZED",
                "Store is in hot_wallet mode but no hot wallet has been initialized",
            )
        })?;

    // 1. Prefer an existing unassigned, unseen cached receive address.
    let unassigned = repo::list_unassigned_hot_receive_addresses(db, &req.store_id).await?;
    if !unassigned.is_empty() {
        let hashes: Vec<String> = unassigned
            .iter()
            .map(|r| r.addr_hash.to_ascii_lowercase())
            .collect();
        let seen_set = match scruple.seen_addresses(&hashes).await {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!(error = %err, "seen_addresses check failed for cached hot receive addresses");
                HashSet::new()
            }
        };

        if let Some(usable) = unassigned
            .into_iter()
            .find(|r| !seen_set.contains(&r.addr_hash.to_ascii_lowercase()))
        {
            return repo::create_hot_wallet_invoice_atomic(
                db,
                req,
                HotInvoiceAddressSource::ExistingRowId(usable.id),
            )
            .await;
        }
    }

    // 2. Otherwise derive a fresh unused even HD address outside the DB write transaction.
    let master_seed = decrypt_master_seed(master_key, &hw.master_seed_encrypted)?;
    let network = scruple.current_network().await;
    let start_idx = hw.next_receive_index.max(0) as u32;
    let start_even = if start_idx.is_multiple_of(2) {
        start_idx
    } else {
        start_idx.saturating_add(1)
    };

    let (derived, next_receive_idx) =
        derive_next_unused_hd_address(master_seed, scruple, network, start_even).await?;

    let new_addr = derived_to_new_row(&derived, None, Some(req.id.clone()));
    repo::create_hot_wallet_invoice_atomic(
        db,
        req,
        HotInvoiceAddressSource::Fresh {
            addr: new_addr,
            next_receive_index: i64::from(next_receive_idx),
        },
    )
    .await
}

/// Generate and persist the next fresh even receive address for a store's hot wallet.
pub async fn generate_hot_receive_address(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    master_key: &[u8; 32],
    store_locks: &StoreLocks,
    store_id: &str,
    label: Option<String>,
) -> AppResult<GeneratedReceiveAddressResponse> {
    let _guard = store_locks.lock_store(store_id).await;

    let hw = repo::get_store_hot_wallet(db, store_id)
        .await?
        .ok_or_else(|| {
            AppError::bad_request(
                "HOT_WALLET_NOT_INITIALIZED",
                "Store does not have an initialized hot wallet",
            )
        })?;

    let master_seed = decrypt_master_seed(master_key, &hw.master_seed_encrypted)?;
    let network = scruple.current_network().await;
    let start_idx = hw.next_receive_index.max(0) as u32;
    let start_even = if start_idx.is_multiple_of(2) {
        start_idx
    } else {
        start_idx.saturating_add(1)
    };

    let (derived, next_receive_idx) =
        derive_next_unused_hd_address(master_seed, scruple, network, start_even).await?;

    let clean_label = label
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect::<String>());

    let new_addr = derived_to_new_row(&derived, clean_label, None);
    let row = repo::insert_hot_wallet_address_and_advance_index(
        db,
        store_id,
        &new_addr,
        i64::from(next_receive_idx),
    )
    .await?;

    Ok(GeneratedReceiveAddressResponse {
        id: row.id,
        hd_index: row.hd_index.max(0) as u32,
        payment_uri: format!("scruple:{}", row.address),
        address: row.address,
        addr_hash: row.addr_hash,
        label: row.label,
        created_at: row.created_at,
    })
}

async fn collect_watched_addr_hashes(
    db: &SqlitePool,
    store: &StoreRow,
    hot_wallet: Option<&StoreHotWalletRow>,
) -> AppResult<Vec<String>> {
    let mode: WalletMode = store.wallet_mode.parse().unwrap_or(WalletMode::AddressPool);
    let mut hashes = Vec::new();
    let mut seen = HashSet::new();

    match mode {
        WalletMode::HotWallet => {
            if hot_wallet.is_some() {
                let addrs = repo::list_hot_wallet_addresses(db, &store.id, None).await?;
                for a in addrs {
                    let h = a.addr_hash.to_ascii_lowercase();
                    if seen.insert(h.clone()) {
                        hashes.push(h);
                    }
                }
            }
        }
        WalletMode::AddressPool => {
            let pool_hashes = repo::list_all_store_addr_hashes(db, &store.id).await?;
            for h in pool_hashes {
                let lower = h.to_ascii_lowercase();
                if seen.insert(lower.clone()) {
                    hashes.push(lower);
                }
            }
        }
        WalletMode::StaticAddress => {
            if let Some(ref h) = store.static_addr_hash {
                hashes.push(h.to_ascii_lowercase());
            }
        }
    }

    Ok(hashes)
}

fn parse_locked_outpoints(
    broadcasts: &[crate::db::models::WalletBroadcastRow],
) -> HashSet<Outpoint> {
    let mut locked = HashSet::new();
    for b in broadcasts {
        if let Ok(ops) = serde_json::from_str::<Vec<Outpoint>>(&b.spent_outpoints_json) {
            for op in ops {
                locked.insert(op);
            }
        }
    }
    locked
}

/// Compute live wallet balance summary across all 3 wallet modes (`address_pool`,
/// `static_address`, `hot_wallet`), accounting for coinbase maturity, mempool incoming txs,
/// and pending outgoing broadcast locks.
pub async fn get_wallet_balance(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    store_id: &str,
) -> AppResult<WalletBalanceResponse> {
    let store = repo::get_store_by_id(db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let hot_wallet = repo::get_store_hot_wallet(db, store_id).await?;
    let hashes = collect_watched_addr_hashes(db, &store, hot_wallet.as_ref()).await?;

    let pending_broadcasts = repo::list_pending_wallet_broadcasts(db, Some(store_id)).await?;

    let (utxos, history) = if hashes.is_empty() {
        (Vec::new(), Vec::new())
    } else {
        let u = scruple.utxos(&hashes).await.map_err(|err| {
            AppError::service_unavailable(
                "NODE_UNAVAILABLE",
                format!("Failed to query UTXOs from Scruple node ({err})"),
            )
        })?;
        let h = scruple
            .address_history(&hashes, true)
            .await
            .unwrap_or_default();
        (u, h)
    };

    // Exclude any locally-pending broadcast whose txid is already confirmed on-chain
    // (between block confirmation and the next PaymentWatcher::tick() reconciliation),
    // preventing double-counting of confirmed change or stale outpoint locks.
    let confirmed_txids: HashSet<String> = history
        .iter()
        .filter(|tx| tx.confirmations > 0)
        .map(|tx| tx.txid.to_ascii_lowercase())
        .collect();
    let active_pending_broadcasts: Vec<_> = pending_broadcasts
        .into_iter()
        .filter(|b| !confirmed_txids.contains(&b.txid.to_ascii_lowercase()))
        .collect();

    let locked_outpoints = parse_locked_outpoints(&active_pending_broadcasts);
    let pending_txids: HashSet<String> = active_pending_broadcasts
        .iter()
        .map(|b| b.txid.to_ascii_lowercase())
        .collect();

    let recommended_fee_per_byte = scruple
        .mempool_fee_rate()
        .await
        .map(|m| m.recommended_fee_per_byte.max(MIN_RELAY_FEE_PER_BYTE))
        .unwrap_or(MIN_RELAY_FEE_PER_BYTE);

    let is_hot = store.wallet_mode == WalletMode::HotWallet.as_str() && hot_wallet.is_some();

    let mut confirmed_spendable_grains = 0u64;
    let mut immature_grains = 0u64;
    let mut spendable_utxo_count = 0usize;
    let mut active_utxo_count = 0usize;

    for u in &utxos {
        if locked_outpoints.contains(&u.outpoint) {
            continue;
        }
        active_utxo_count += 1;
        if !u.mature {
            immature_grains = immature_grains.saturating_add(u.amount);
        } else if !is_hot || u.addr_version == ADDR_VERSION_V1 {
            confirmed_spendable_grains = confirmed_spendable_grains.saturating_add(u.amount);
            spendable_utxo_count += 1;
        }
    }

    let watched_set: HashSet<String> = hashes.into_iter().collect();
    let mut unconfirmed_incoming_grains = 0u64;
    let mut seen_pending_txids = HashSet::new();

    for tx in &history {
        if tx.confirmations > 0 {
            continue;
        }
        let txid_lower = tx.txid.to_ascii_lowercase();
        if pending_txids.contains(&txid_lower) {
            seen_pending_txids.insert(txid_lower);
        }
        for out in &tx.wallet_outputs {
            if watched_set.contains(&out.addr_hash.to_ascii_lowercase()) {
                unconfirmed_incoming_grains =
                    unconfirmed_incoming_grains.saturating_add(out.amount);
            }
        }
    }

    let mut pending_outgoing_grains = 0u64;
    for b in &active_pending_broadcasts {
        let out_total = (b.amount_grains.max(0) as u64).saturating_add(b.fee_grains.max(0) as u64);
        pending_outgoing_grains = pending_outgoing_grains.saturating_add(out_total);
        // If our own freshly broadcast tx hasn't shown up in node address_history yet,
        // still reflect its expected change output so total balance stays consistent.
        if !seen_pending_txids.contains(&b.txid.to_ascii_lowercase()) && b.change_grains > 0 {
            unconfirmed_incoming_grains =
                unconfirmed_incoming_grains.saturating_add(b.change_grains as u64);
        }
    }

    let total_grains = confirmed_spendable_grains
        .saturating_add(immature_grains)
        .saturating_add(unconfirmed_incoming_grains);

    Ok(WalletBalanceResponse {
        wallet_mode: store.wallet_mode,
        can_send: hot_wallet.is_some(),
        confirmed_spendable_grains,
        confirmed_spendable_xsl: format_grains_as_xsl(confirmed_spendable_grains),
        immature_grains,
        immature_xsl: format_grains_as_xsl(immature_grains),
        unconfirmed_incoming_grains,
        unconfirmed_incoming_xsl: format_grains_as_xsl(unconfirmed_incoming_grains),
        pending_outgoing_grains,
        pending_outgoing_xsl: format_grains_as_xsl(pending_outgoing_grains),
        total_grains,
        total_xsl: format_grains_as_xsl(total_grains),
        utxo_count: active_utxo_count,
        spendable_utxo_count,
        recommended_fee_per_byte,
    })
}

/// Return current receiving address & recent receiving addresses for any wallet mode.
pub async fn get_wallet_receive(
    db: &SqlitePool,
    store_id: &str,
) -> AppResult<WalletReceiveResponse> {
    let store = repo::get_store_by_id(db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let hot_wallet = repo::get_store_hot_wallet(db, store_id).await?;
    let mode: WalletMode = store.wallet_mode.parse().unwrap_or(WalletMode::AddressPool);

    match mode {
        WalletMode::HotWallet => {
            let rows = repo::list_hot_wallet_receive_addresses_desc(db, store_id, 100).await?;
            let current = rows
                .iter()
                .find(|r| r.assigned_invoice_id.is_none())
                .or_else(|| rows.first());

            let current_address = current.map(|r| r.address.clone());
            let current_addr_hash = current.map(|r| r.addr_hash.clone());
            let payment_uri = current_address.as_ref().map(|a| format!("scruple:{a}"));

            let addresses = rows
                .into_iter()
                .map(|r| WalletReceiveAddressDto {
                    id: r.id,
                    hd_index: Some(r.hd_index.max(0) as u32),
                    address: r.address,
                    addr_hash: r.addr_hash,
                    label: r.label,
                    assigned_invoice_id: r.assigned_invoice_id,
                    created_at: r.created_at,
                })
                .collect();

            Ok(WalletReceiveResponse {
                wallet_mode: store.wallet_mode,
                current_address,
                current_addr_hash,
                payment_uri,
                can_generate: hot_wallet.is_some(),
                addresses,
            })
        }
        WalletMode::StaticAddress => {
            let payment_uri = store
                .static_address
                .as_ref()
                .map(|a| format!("scruple:{a}"));
            let addresses = match (&store.static_address, &store.static_addr_hash) {
                (Some(addr), Some(hash)) => vec![WalletReceiveAddressDto {
                    id: format!("static-{}", store.id),
                    hd_index: None,
                    address: addr.clone(),
                    addr_hash: hash.clone(),
                    label: Some("Static Address".to_string()),
                    assigned_invoice_id: None,
                    created_at: store.updated_at.clone(),
                }],
                _ => Vec::new(),
            };
            Ok(WalletReceiveResponse {
                wallet_mode: store.wallet_mode,
                current_address: store.static_address,
                current_addr_hash: store.static_addr_hash,
                payment_uri,
                can_generate: false,
                addresses,
            })
        }
        WalletMode::AddressPool => {
            let rows = repo::list_store_addresses(db, store_id, 100).await?;
            let current = rows.iter().find(|r| r.status == "available");
            let current_address = current.map(|r| r.address.clone());
            let current_addr_hash = current.map(|r| r.addr_hash.clone());
            let payment_uri = current_address.as_ref().map(|a| format!("scruple:{a}"));

            let addresses = rows
                .into_iter()
                .map(|r| WalletReceiveAddressDto {
                    id: r.id,
                    hd_index: None,
                    address: r.address,
                    addr_hash: r.addr_hash,
                    label: r.label,
                    assigned_invoice_id: r.assigned_invoice_id,
                    created_at: r.created_at,
                })
                .collect();

            Ok(WalletReceiveResponse {
                wallet_mode: store.wallet_mode,
                current_address,
                current_addr_hash,
                payment_uri,
                can_generate: false,
                addresses,
            })
        }
    }
}

/// Return combined incoming & outgoing wallet transaction history merged with `wallet_broadcasts`.
pub async fn get_wallet_transactions(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    store_id: &str,
) -> AppResult<WalletTransactionsResponse> {
    let store = repo::get_store_by_id(db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let hot_wallet = repo::get_store_hot_wallet(db, store_id).await?;
    let hashes = collect_watched_addr_hashes(db, &store, hot_wallet.as_ref()).await?;

    let history = if hashes.is_empty() {
        Vec::new()
    } else {
        scruple
            .address_history(&hashes, true)
            .await
            .map_err(|err| {
                AppError::service_unavailable(
                    "NODE_UNAVAILABLE",
                    format!("Failed to query transaction history from Scruple node ({err})"),
                )
            })?
    };

    let broadcasts = repo::list_wallet_broadcasts_for_store(db, store_id, 200).await?;
    let mut broadcast_by_txid: HashMap<String, crate::db::models::WalletBroadcastRow> =
        HashMap::with_capacity(broadcasts.len());
    for b in broadcasts {
        broadcast_by_txid.insert(b.txid.to_ascii_lowercase(), b);
    }

    let mut seen_txids = HashSet::new();
    let mut items = Vec::with_capacity(history.len() + broadcast_by_txid.len());

    for tx in history {
        let txid_lower = tx.txid.to_ascii_lowercase();
        seen_txids.insert(txid_lower.clone());
        let broadcast = broadcast_by_txid.get(&txid_lower);

        let (direction, amount_grains, fee_grains, recipient_address, note) = match broadcast {
            Some(b) => (
                "send".to_string(),
                -b.amount_grains,
                b.fee_grains.max(0) as u64,
                Some(b.recipient_address.clone()),
                b.note.clone(),
            ),
            None => (tx.direction.clone(), tx.amount, tx.fee, None, None),
        };

        let status = if tx.confirmations > 0 {
            "confirmed".to_string()
        } else {
            "pending".to_string()
        };

        items.push(WalletTransactionItemDto {
            txid: tx.txid,
            direction,
            amount_grains,
            amount_xsl: format_signed_grains_as_xsl(amount_grains),
            fee_grains,
            fee_xsl: format_grains_as_xsl(fee_grains),
            block_height: tx.block_height,
            timestamp: tx.timestamp,
            confirmations: tx.confirmations,
            coinbase: tx.coinbase,
            status,
            recipient_address,
            note,
        });
    }

    // Include local broadcast records that have not yet appeared in node `address_history`.
    for (txid_lower, b) in broadcast_by_txid {
        if seen_txids.contains(&txid_lower) {
            continue;
        }
        let amount_grains = -b.amount_grains;
        let fee_grains = b.fee_grains.max(0) as u64;
        let ts = repo::parse_rfc3339(&b.created_at).map(|dt| dt.timestamp().max(0) as u64);
        let status = match b.status.as_str() {
            "confirmed" => "confirmed".to_string(),
            "dropped" => "dropped".to_string(),
            _ => "pending".to_string(),
        };
        items.push(WalletTransactionItemDto {
            txid: b.txid,
            direction: "send".to_string(),
            amount_grains,
            amount_xsl: format_signed_grains_as_xsl(amount_grains),
            fee_grains,
            fee_xsl: format_grains_as_xsl(fee_grains),
            block_height: None,
            timestamp: ts,
            confirmations: 0,
            coinbase: false,
            status,
            recipient_address: Some(b.recipient_address),
            note: b.note,
        });
    }

    // Sort: unconfirmed/pending first, then descending by block height, then descending timestamp.
    items.sort_by(|a, b| {
        let a_pending = a.block_height.is_none();
        let b_pending = b.block_height.is_none();
        b_pending
            .cmp(&a_pending)
            .then_with(|| b.block_height.cmp(&a.block_height))
            .then_with(|| b.timestamp.cmp(&a.timestamp))
            .then_with(|| a.txid.cmp(&b.txid))
    });

    Ok(WalletTransactionsResponse { items })
}

async fn load_spendable_hot_utxos(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    store_id: &str,
) -> AppResult<(StoreHotWalletRow, Vec<NodeUtxo>, HashMap<String, u32>)> {
    let hw = repo::get_store_hot_wallet(db, store_id)
        .await?
        .ok_or_else(|| {
            AppError::bad_request(
                "HOT_WALLET_NOT_INITIALIZED",
                "Store does not have an initialized hot wallet",
            )
        })?;

    let addrs: Vec<HotWalletAddressRow> =
        repo::list_hot_wallet_addresses(db, store_id, None).await?;
    let mut utxo_hd_indices: HashMap<String, u32> = HashMap::with_capacity(addrs.len());
    let mut hashes: Vec<String> = Vec::with_capacity(addrs.len());
    for a in addrs {
        let h = a.addr_hash.to_ascii_lowercase();
        utxo_hd_indices.insert(h.clone(), a.hd_index.max(0) as u32);
        hashes.push(h);
    }

    if hashes.is_empty() {
        return Ok((hw, Vec::new(), utxo_hd_indices));
    }

    let pending_broadcasts = repo::list_pending_wallet_broadcasts(db, Some(store_id)).await?;
    let locked_outpoints = parse_locked_outpoints(&pending_broadcasts);

    let all_utxos = scruple.utxos(&hashes).await.map_err(|err| {
        AppError::service_unavailable(
            "NODE_UNAVAILABLE",
            format!("Failed to query UTXOs from Scruple node ({err})"),
        )
    })?;

    let spendable: Vec<NodeUtxo> = all_utxos
        .into_iter()
        .filter(|u| {
            u.mature
                && u.addr_version == ADDR_VERSION_V1
                && !locked_outpoints.contains(&u.outpoint)
                && utxo_hd_indices.contains_key(&u.addr_hash.to_ascii_lowercase())
        })
        .collect();

    Ok((hw, spendable, utxo_hd_indices))
}

fn map_tx_error(msg: String) -> AppError {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("insufficient")
        || lower.contains("not enough")
        || lower.contains("no spendable")
        || lower.contains("no economical")
        || lower.contains("no mature")
    {
        AppError::bad_request("INSUFFICIENT_FUNDS", msg)
    } else if lower.contains("dust") {
        AppError::bad_request("AMOUNT_BELOW_DUST", msg)
    } else {
        AppError::bad_request("TX_BUILD_FAILED", msg)
    }
}

/// Dry-run fee & coin-selection estimation for a hot wallet spend (no SQIsign signing).
#[allow(clippy::too_many_arguments)]
pub async fn estimate_wallet_fee(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    store_id: &str,
    recipient_address: &str,
    amount_grains: Option<u64>,
    amount_xsl: Option<&str>,
    send_max: bool,
    fee_rate_grains_per_byte: Option<u64>,
) -> AppResult<WalletFeeEstimateResponse> {
    let network = scruple.current_network().await;
    let parsed_recipient = parse_and_validate_address(recipient_address.trim(), network)
        .map_err(|msg| AppError::bad_request("INVALID_ADDRESS", msg))?;

    let fee_rate = match fee_rate_grains_per_byte {
        Some(r) if r < MIN_RELAY_FEE_PER_BYTE => {
            return Err(AppError::bad_request(
                "INVALID_FEE_RATE",
                format!("fee_rate_grains_per_byte must be at least {MIN_RELAY_FEE_PER_BYTE}"),
            ));
        }
        Some(r) => r,
        None => scruple
            .mempool_fee_rate()
            .await
            .map(|m| m.recommended_fee_per_byte.max(MIN_RELAY_FEE_PER_BYTE))
            .unwrap_or(MIN_RELAY_FEE_PER_BYTE),
    };

    let (_hw, spendable, _indices) = load_spendable_hot_utxos(db, scruple, store_id).await?;

    let est = if send_max {
        if spendable.is_empty() {
            return Err(AppError::bad_request(
                "INSUFFICIENT_FUNDS",
                "No mature spendable UTXOs available",
            ));
        }
        let max_est = estimate_spend_fee(&spendable, parsed_recipient.version, 0, fee_rate)
            .map_err(map_tx_error)?;
        if max_est.max_sendable_grains < DUST_FLOOR_GRAINS {
            return Err(AppError::bad_request(
                "INSUFFICIENT_FUNDS",
                "Available spendable balance after fees is below the dust floor",
            ));
        }
        max_est
    } else {
        let target = resolve_spend_amount(amount_grains, amount_xsl)?;
        if spendable.is_empty() {
            return Err(AppError::bad_request(
                "INSUFFICIENT_FUNDS",
                "No mature spendable UTXOs available",
            ));
        }
        estimate_spend_fee(&spendable, parsed_recipient.version, target, fee_rate)
            .map_err(map_tx_error)?
    };

    Ok(WalletFeeEstimateResponse {
        tx_bytes: est.tx_bytes,
        fee_grains: est.fee_grains,
        fee_xsl: format_grains_as_xsl(est.fee_grains),
        fee_rate_grains_per_byte: est.fee_rate_grains_per_byte,
        input_count: est.input_count,
        has_change: est.has_change,
        change_grains: est.change_grains,
        change_xsl: format_grains_as_xsl(est.change_grains),
        max_sendable_grains: est.max_sendable_grains,
        max_sendable_xsl: format_grains_as_xsl(est.max_sendable_grains),
    })
}

pub struct SendHotWalletParams<'a> {
    pub store_id: &'a str,
    pub actor_user_id: &'a str,
    pub totp_matched_step: i64,
    pub recipient_address: &'a str,
    pub amount_grains: Option<u64>,
    pub amount_xsl: Option<&'a str>,
    pub send_max: bool,
    pub fee_rate_grains_per_byte: Option<u64>,
    pub fast_fluff: bool,
    pub note: Option<String>,
    pub ip_address: Option<&'a str>,
}

/// Build, sign (in `spawn_blocking` with zeroized ephemeral keys), and broadcast a spend
/// from the store's hot wallet. Serialized per store via `StoreLocks` and gated by an
/// atomic TOTP step claim right before signing so concurrent replays and UTXO double-spends
/// are both impossible.
pub async fn send_hot_wallet_funds(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    master_key: &[u8; 32],
    store_locks: &StoreLocks,
    params: SendHotWalletParams<'_>,
) -> AppResult<WalletSendResponse> {
    let network = scruple.current_network().await;
    let parsed_recipient = parse_and_validate_address(params.recipient_address.trim(), network)
        .map_err(|msg| AppError::bad_request("INVALID_ADDRESS", msg))?;
    let recipient_addr_hash_bytes = parse_addr_hash_32(&parsed_recipient.addr_hash_hex)?;

    let fee_rate = match params.fee_rate_grains_per_byte {
        Some(r) if r < MIN_RELAY_FEE_PER_BYTE => {
            return Err(AppError::bad_request(
                "INVALID_FEE_RATE",
                format!("fee_rate_grains_per_byte must be at least {MIN_RELAY_FEE_PER_BYTE}"),
            ));
        }
        Some(r) => r,
        None => scruple
            .mempool_fee_rate()
            .await
            .map(|m| m.recommended_fee_per_byte.max(MIN_RELAY_FEE_PER_BYTE))
            .unwrap_or(MIN_RELAY_FEE_PER_BYTE),
    };

    let explicit_amount = if params.send_max {
        None
    } else {
        Some(resolve_spend_amount(
            params.amount_grains,
            params.amount_xsl,
        )?)
    };

    let clean_note = params
        .note
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(256).collect::<String>());

    // Serialize all spends for this store so concurrent requests cannot pick the same UTXOs.
    let _guard = store_locks.lock_store(params.store_id).await;

    let (hw, spendable, utxo_hd_indices) =
        load_spendable_hot_utxos(db, scruple, params.store_id).await?;

    if spendable.is_empty() {
        return Err(AppError::bad_request(
            "INSUFFICIENT_FUNDS",
            "No mature spendable UTXOs available",
        ));
    }

    // Preflight fee/balance check before consuming the user's 30s TOTP step.
    match explicit_amount {
        Some(amt) => {
            estimate_spend_fee(&spendable, parsed_recipient.version, amt, fee_rate)
                .map_err(map_tx_error)?;
        }
        None => {
            let max_est = estimate_spend_fee(&spendable, parsed_recipient.version, 0, fee_rate)
                .map_err(map_tx_error)?;
            if max_est.max_sendable_grains < DUST_FLOOR_GRAINS {
                return Err(AppError::bad_request(
                    "INSUFFICIENT_FUNDS",
                    "Available spendable balance after fees is below the dust floor",
                ));
            }
        }
    }

    // Atomically consume the TOTP step right before key decryption & signing!
    let claimed =
        repo::claim_totp_step_atomic(db, params.actor_user_id, params.totp_matched_step).await?;
    if !claimed {
        return Err(AppError::unauthorized(
            "TOTP_INVALID",
            "Authenticator code is invalid or has already been used",
        ));
    }

    let master_seed = decrypt_master_seed(master_key, &hw.master_seed_encrypted)?;

    // Only derive a candidate odd change address for exact-amount spends (Send Max has 0 change).
    let (change_candidate, change_addr_hash_bytes) = if explicit_amount.is_some() {
        let start_odd = {
            let idx = hw.next_change_index.max(1) as u32;
            if idx % 2 == 1 {
                idx
            } else {
                idx.saturating_add(1)
            }
        };
        let (change_derived, next_change_idx) =
            derive_next_unused_hd_address(master_seed.clone(), scruple, network, start_odd).await?;
        let hash_bytes = parse_addr_hash_32(&change_derived.addr_hash_hex)?;
        (Some((change_derived, next_change_idx)), hash_bytes)
    } else {
        (None, [0u8; 32])
    };

    let tx_req = TxBuildRequest {
        spendable_utxos: spendable,
        utxo_hd_indices,
        recipient_version: parsed_recipient.version,
        recipient_addr_hash: recipient_addr_hash_bytes,
        amount_grains: explicit_amount.unwrap_or(0),
        fee_rate_grains_per_byte: fee_rate,
        explicit_fee_grains: None,
        change_addr_hash: change_addr_hash_bytes,
    };

    let seed_for_signing = master_seed.clone();
    let is_send_max = explicit_amount.is_none();
    let (built, send_amount_grains) = tokio::task::spawn_blocking(move || {
        if is_send_max {
            build_and_sign_send_max(&seed_for_signing, &tx_req)
        } else {
            let amt = tx_req.amount_grains;
            build_and_sign_spend(&seed_for_signing, &tx_req).map(|b| (b, amt))
        }
    })
    .await
    .map_err(|e| AppError::Internal(anyhow::anyhow!("transaction signing task failed: {e}")))?
    .map_err(map_tx_error)?;

    // Broadcast signed tx via Scruple node `submit_tx` RPC.
    let submit_res = scruple
        .submit_tx(&built.tx_hex, params.fast_fluff)
        .await
        .map_err(|err| {
            AppError::service_unavailable(
                "TX_BROADCAST_FAILED",
                format!("Scruple node rejected transaction broadcast ({err})"),
            )
        })?;

    // If a change output was created, cache the change address and advance `next_change_index`.
    let used_change_address = if built.used_change_output {
        if let Some((ref change_derived, next_change_idx)) = change_candidate {
            let change_row = derived_to_new_row(change_derived, None, None);
            repo::insert_hot_wallet_address_and_advance_index(
                db,
                params.store_id,
                &change_row,
                i64::from(next_change_idx),
            )
            .await?;
            Some(change_derived.address.clone())
        } else {
            None
        }
    } else {
        None
    };

    let spent_outpoints_json = serde_json::to_string(&built.spent_outpoints)
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let final_txid = if submit_res.txid.is_empty() {
        built.txid.clone()
    } else {
        submit_res.txid.clone()
    };

    repo::insert_wallet_broadcast(
        db,
        NewWalletBroadcast {
            store_id: params.store_id.to_string(),
            txid: final_txid.clone(),
            recipient_address: parsed_recipient.canonical_bech32m.clone(),
            recipient_addr_hash: parsed_recipient.addr_hash_hex.clone(),
            recipient_addr_version: i64::from(parsed_recipient.version),
            amount_grains: send_amount_grains as i64,
            fee_grains: built.fee_grains as i64,
            change_grains: built.change_grains as i64,
            change_address: used_change_address,
            tx_bytes: built.tx_bytes as i64,
            fast_fluff: params.fast_fluff,
            spent_outpoints_json,
            initiated_by_user_id: params.actor_user_id.to_string(),
            note: clean_note.clone(),
        },
    )
    .await?;

    let _ = repo::insert_audit_log(
        db,
        Some(params.actor_user_id),
        Some(params.store_id),
        "wallet.send",
        &json!({
            "txid": final_txid,
            "recipient_address": parsed_recipient.canonical_bech32m,
            "amount_grains": send_amount_grains,
            "fee_grains": built.fee_grains,
            "change_grains": built.change_grains,
            "tx_bytes": built.tx_bytes,
            "fast_fluff": params.fast_fluff
        })
        .to_string(),
        params.ip_address,
    )
    .await;

    Ok(WalletSendResponse {
        txid: final_txid,
        recipient_address: parsed_recipient.canonical_bech32m,
        amount_grains: send_amount_grains,
        amount_xsl: format_grains_as_xsl(send_amount_grains),
        fee_grains: built.fee_grains,
        fee_xsl: format_grains_as_xsl(built.fee_grains),
        change_grains: built.change_grains,
        change_xsl: format_grains_as_xsl(built.change_grains),
        tx_bytes: built.tx_bytes,
        fast_fluff: params.fast_fluff,
    })
}
