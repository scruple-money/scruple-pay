use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde_json::json;
use sqlx::SqlitePool;

use crate::config::AppConfig;
use crate::core::dto::{build_checkout_response, build_invoice_response};
use crate::core::events::CheckoutEventBus;
use crate::core::wallet::InvoiceLocks;
use crate::db::models::{InvoiceRow, StoreRow};
use crate::db::repo::{self, InvoiceStateUpdate};
use crate::ecash::EcashGateway;
use crate::error::AppResult;
use crate::traits::ScrupleGateway;
use crate::types::{AddressHistoryItem, InvoiceStatus};
use crate::webhooks::dispatcher::WebhookDispatcher;

/// Background chain & expiry watcher polling `ScrupleGateway` and advancing invoice states.
#[derive(Clone)]
pub struct PaymentWatcher {
    db: SqlitePool,
    config: Arc<AppConfig>,
    scruple: Arc<dyn ScrupleGateway>,
    ecash: Option<Arc<dyn EcashGateway>>,
    event_bus: CheckoutEventBus,
    webhooks: WebhookDispatcher,
    invoice_locks: InvoiceLocks,
}

impl PaymentWatcher {
    pub fn new(
        db: SqlitePool,
        config: Arc<AppConfig>,
        scruple: Arc<dyn ScrupleGateway>,
        event_bus: CheckoutEventBus,
        webhooks: WebhookDispatcher,
    ) -> Self {
        Self {
            db,
            config,
            scruple,
            ecash: None,
            event_bus,
            webhooks,
            invoice_locks: InvoiceLocks::default(),
        }
    }

    pub fn with_ecash(mut self, ecash: Arc<dyn EcashGateway>) -> Self {
        self.ecash = Some(ecash);
        self
    }

    pub fn with_invoice_locks(mut self, invoice_locks: InvoiceLocks) -> Self {
        self.invoice_locks = invoice_locks;
        self
    }

    /// Execute one full polling cycle across all active & late-grace-window invoices,
    /// pending outgoing hot-wallet broadcasts, and pending ecash L1 melts.
    /// Publicly exposed so integration tests can drive watcher transitions deterministically.
    pub async fn tick(&self) -> AppResult<()> {
        let watchable = repo::list_watchable_invoices(&self.db).await?;
        if !watchable.is_empty() {
            self.reconcile_invoices(watchable).await?;
        }
        self.reconcile_pending_broadcasts().await?;
        self.reconcile_pending_ecash_melts().await?;
        Ok(())
    }

    async fn reconcile_invoices(&self, watchable: Vec<InvoiceRow>) -> AppResult<()> {
        // Load unique stores referenced by watchable invoices.
        let mut stores: HashMap<String, StoreRow> = HashMap::new();
        for inv in &watchable {
            if !stores.contains_key(&inv.store_id) {
                if let Some(store) = repo::get_store_by_id(&self.db, &inv.store_id).await? {
                    stores.insert(store.id.clone(), store);
                }
            }
        }

        // Collect unique payment_addr_hash values (skipping ecash-only invoices with NULL address).
        let mut unique_hashes: Vec<String> = Vec::new();
        let mut seen_hash = HashSet::new();
        for inv in &watchable {
            if let Some(ref hash) = inv.payment_addr_hash {
                if seen_hash.insert(hash.clone()) {
                    unique_hashes.push(hash.clone());
                }
            }
        }

        let (history_ok, history_items) = if unique_hashes.is_empty() {
            (false, Vec::new())
        } else {
            match self.scruple.address_history(&unique_hashes, true).await {
                Ok(items) => (true, items),
                Err(err) => {
                    tracing::warn!(error = %err, "scruple address_history poll failed; running expiry checks only");
                    (false, Vec::new())
                }
            }
        };

        let dsproof_txids: HashSet<String> = if unique_hashes.is_empty() {
            HashSet::new()
        } else {
            match self.scruple.dsproofs().await {
                Ok(proofs) => {
                    let mut set = HashSet::with_capacity(proofs.len() * 2);
                    for p in proofs {
                        set.insert(p.original_txid);
                        set.insert(p.conflicting_txid);
                    }
                    set
                }
                Err(err) => {
                    tracing::warn!(error = %err, "scruple dsproofs poll failed");
                    HashSet::new()
                }
            }
        };

        // Pre-index history items by addr_hash for fast lookup.
        let mut history_by_addr: HashMap<String, Vec<&AddressHistoryItem>> = HashMap::new();
        for item in &history_items {
            let mut item_hashes = HashSet::new();
            for out in &item.wallet_outputs {
                if item_hashes.insert(out.addr_hash.to_ascii_lowercase()) {
                    history_by_addr
                        .entry(out.addr_hash.to_ascii_lowercase())
                        .or_default()
                        .push(item);
                }
            }
        }

        // Track already-bound outputs on static addresses so two invoices never double-count a tx.
        let mut bound_outputs_cache: HashMap<String, HashMap<(String, i64), String>> =
            HashMap::new();

        let network = self.scruple.current_network().await;

        for invoice in watchable {
            let Some(store) = stores.get(&invoice.store_id) else {
                continue;
            };

            let Some(ref inv_addr_hash) = invoice.payment_addr_hash else {
                // Ecash-only invoice (no on-chain address): handle clean expiry when past `expires_at`.
                if let Err(err) = self
                    .reconcile_ecash_only_expiry(&invoice, store, network)
                    .await
                {
                    tracing::error!(
                        invoice_id = %invoice.id,
                        error = %err,
                        "failed to reconcile ecash-only invoice expiry"
                    );
                }
                continue;
            };

            let is_static = store.wallet_mode == "static_address"
                && store
                    .static_addr_hash
                    .as_deref()
                    .map(|h| h.eq_ignore_ascii_case(inv_addr_hash))
                    .unwrap_or(false);

            // Expired invoices on shared static addresses are not monitored for late payments
            // because unrelated future invoices reuse the same address.
            if invoice.status == "expired" && is_static {
                continue;
            }

            let addr_key = inv_addr_hash.to_ascii_lowercase();
            let txs = history_by_addr
                .get(&addr_key)
                .map(Vec::as_slice)
                .unwrap_or(&[]);

            if is_static && !bound_outputs_cache.contains_key(&addr_key) {
                let rows = repo::list_bound_outputs_for_addr_hash(&self.db, &addr_key).await?;
                let mut map = HashMap::new();
                for (txid, out_idx, inv_id) in rows {
                    map.insert((txid, out_idx), inv_id);
                }
                bound_outputs_cache.insert(addr_key.clone(), map);
            }

            if let Err(err) = self
                .reconcile_invoice(
                    &invoice,
                    store,
                    is_static,
                    history_ok,
                    txs,
                    &dsproof_txids,
                    bound_outputs_cache.get_mut(&addr_key),
                    network,
                )
                .await
            {
                tracing::error!(
                    invoice_id = %invoice.id,
                    error = %err,
                    "failed to reconcile invoice"
                );
            }
        }

        Ok(())
    }

    async fn reconcile_ecash_only_expiry(
        &self,
        invoice: &InvoiceRow,
        store: &StoreRow,
        network: crate::types::ScrupleNetwork,
    ) -> AppResult<()> {
        if invoice.status != "new" {
            return Ok(());
        }
        let is_expired_time = repo::parse_rfc3339(&invoice.expires_at)
            .map(|exp| Utc::now() >= exp)
            .unwrap_or(false);
        if !is_expired_time {
            return Ok(());
        }

        // Acquire shared per-invoice lock so we never expire an invoice mid-ecash-swap.
        let _inv_guard = self.invoice_locks.lock_invoice(&invoice.id).await;
        let Some(fresh) = repo::get_invoice_by_id(&self.db, &invoice.id).await? else {
            return Ok(());
        };
        if fresh.status != "new" {
            return Ok(());
        }

        let Some(updated) = repo::update_invoice_state(
            &self.db,
            &fresh.id,
            InvoiceStateUpdate {
                received_grains: fresh.received_grains,
                confirmed_grains: fresh.confirmed_grains,
                status: InvoiceStatus::Expired.as_str(),
                status_reason: fresh.status_reason.as_deref(),
                double_spend_detected: fresh.double_spend_detected != 0,
                paid_at: fresh.paid_at.as_deref(),
                settled_at: fresh.settled_at.as_deref(),
                paid_method: None,
            },
        )
        .await?
        else {
            // Invoice was concurrently settled (e.g. via instant ecash checkout); do not overwrite or emit expired event.
            return Ok(());
        };

        let ecash_payments = repo::list_invoice_ecash_payments(&self.db, &updated.id).await?;
        let enabled_mints = repo::list_enabled_store_ecash_mints(&self.db, &store.id).await?;
        let checkout_snapshot = build_checkout_response(
            &updated,
            store,
            &[],
            &ecash_payments,
            &enabled_mints,
            network,
        );
        self.event_bus.publish(checkout_snapshot);

        let invoice_resp = build_invoice_response(
            &updated,
            Vec::new(),
            ecash_payments,
            &enabled_mints,
            &self.config.public_url,
        );
        let event_name = InvoiceStatus::Expired.webhook_event_name();
        if let Err(err) = self
            .webhooks
            .enqueue_event(
                &store.id,
                Some(&updated.id),
                event_name,
                json!({ "invoice": invoice_resp }),
            )
            .await
        {
            tracing::warn!(
                invoice_id = %updated.id,
                event = event_name,
                error = %err,
                "failed to enqueue webhook on ecash-only invoice expiry"
            );
        }

        Ok(())
    }

    async fn reconcile_pending_ecash_melts(&self) -> AppResult<()> {
        let Some(ref ecash) = self.ecash else {
            return Ok(());
        };
        let pending = repo::list_pending_ecash_melts(&self.db).await?;
        if pending.is_empty() {
            return Ok(());
        }
        let network = self.scruple.current_network().await;
        for row in pending {
            let Some(ref quote_id) = row.quote_id else {
                continue;
            };
            match ecash
                .poll_melt(&row.store_id, network, &row.federation_id, quote_id)
                .await
            {
                Ok(poll) => {
                    if poll.status != row.status || poll.l1_txid != row.l1_txid {
                        let _ = repo::update_ecash_transaction_status(
                            &self.db,
                            &row.id,
                            &poll.status,
                            poll.l1_txid.as_deref(),
                        )
                        .await;
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        store_id = %row.store_id,
                        quote_id = %quote_id,
                        error = %err,
                        "failed to poll pending ecash melt"
                    );
                }
            }
        }
        Ok(())
    }

    /// Reconcile pending outgoing hot-wallet broadcasts (`status = 'broadcast'`) against
    /// confirmed `address_history` so confirmed sends move to `confirmed` and release their
    /// pending-spent outpoint locks (and stale dropped txs older than 2 hours move to `dropped`).
    async fn reconcile_pending_broadcasts(&self) -> AppResult<()> {
        let pending = repo::list_pending_wallet_broadcasts(&self.db, None).await?;
        if pending.is_empty() {
            return Ok(());
        }

        let mut by_store: HashMap<String, Vec<crate::db::models::WalletBroadcastRow>> =
            HashMap::new();
        for b in pending {
            by_store.entry(b.store_id.clone()).or_default().push(b);
        }

        let drop_cutoff = Utc::now() - chrono::Duration::hours(2);

        for (store_id, broadcasts) in by_store {
            let mut hashes: Vec<String> = Vec::new();
            let mut seen = HashSet::new();

            if let Ok(hot_addrs) = repo::list_hot_wallet_addresses(&self.db, &store_id, None).await
            {
                for a in hot_addrs {
                    let h = a.addr_hash.to_ascii_lowercase();
                    if seen.insert(h.clone()) {
                        hashes.push(h);
                    }
                }
            }
            for b in &broadcasts {
                let h = b.recipient_addr_hash.to_ascii_lowercase();
                if seen.insert(h.clone()) {
                    hashes.push(h);
                }
            }

            if hashes.is_empty() {
                continue;
            }

            let history = match self.scruple.address_history(&hashes, true).await {
                Ok(h) => h,
                Err(err) => {
                    tracing::warn!(
                        store_id = %store_id,
                        error = %err,
                        "failed to poll address_history for pending wallet broadcasts"
                    );
                    continue;
                }
            };

            let mut tx_confs: HashMap<String, u64> = HashMap::new();
            for item in history {
                tx_confs.insert(item.txid.to_ascii_lowercase(), item.confirmations);
            }

            for b in broadcasts {
                let key = b.txid.to_ascii_lowercase();
                if let Some(&confs) = tx_confs.get(&key) {
                    if confs >= 1 {
                        let _ = repo::update_wallet_broadcast_status(&self.db, &b.id, "confirmed")
                            .await;
                    }
                } else if let Some(created_at) = repo::parse_rfc3339(&b.created_at) {
                    if created_at <= drop_cutoff {
                        let _ =
                            repo::update_wallet_broadcast_status(&self.db, &b.id, "dropped").await;
                    }
                }
            }
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn reconcile_invoice(
        &self,
        invoice: &InvoiceRow,
        store: &StoreRow,
        is_static: bool,
        history_ok: bool,
        txs: &[&AddressHistoryItem],
        dsproof_txids: &HashSet<String>,
        mut bound_outputs: Option<&mut HashMap<(String, i64), String>>,
        network: crate::types::ScrupleNetwork,
    ) -> AppResult<()> {
        // Acquire shared per-invoice lock so on-chain reconciliation / expiry cannot race
        // with an in-flight instant ecash checkout redemption on this invoice.
        let _inv_guard = self.invoice_locks.lock_invoice(&invoice.id).await;
        let Some(fresh_invoice) = repo::get_invoice_by_id(&self.db, &invoice.id).await? else {
            return Ok(());
        };
        let invoice = &fresh_invoice;
        if invoice.status == "settled" || invoice.status == "invalid" {
            return Ok(());
        }

        let existing_payments = repo::list_invoice_payments(&self.db, &invoice.id).await?;
        let existing_sig: Vec<(String, i64, i64, i64)> = existing_payments
            .iter()
            .map(|p| {
                (
                    p.txid.clone(),
                    p.out_index,
                    p.confirmations,
                    p.double_spend_detected,
                )
            })
            .collect();

        let min_due = (invoice.amount_grains.max(0) as u64)
            .saturating_sub(store.underpayment_tolerance_grains.max(0) as u64)
            .max(1);
        let current_status: InvoiceStatus = invoice.status.parse().unwrap_or(InvoiceStatus::New);
        let invoice_created_ts = repo::parse_rfc3339(&invoice.created_at)
            .map(|dt| dt.timestamp())
            .unwrap_or(0);

        let mut seen_current_outputs: HashSet<(String, i64)> = HashSet::new();

        if history_ok {
            let inv_hash = invoice.payment_addr_hash.as_deref().unwrap_or("");
            for tx in txs {
                let matching_outs: Vec<_> = tx
                    .wallet_outputs
                    .iter()
                    .filter(|o| o.addr_hash.eq_ignore_ascii_case(inv_hash))
                    .collect();
                if matching_outs.is_empty() {
                    continue;
                }

                let tx_ds = dsproof_txids.contains(&tx.txid);

                if is_static {
                    // Check if any output is already bound to this invoice; if not, apply static matching rules.
                    let mut eligible_outs = Vec::new();
                    let mut already_bound_to_this = false;

                    for out in &matching_outs {
                        let key = (tx.txid.clone(), i64::from(out.out_index));
                        if let Some(ref bound_map) = bound_outputs {
                            if let Some(owner_inv) = bound_map.get(&key) {
                                if owner_inv == &invoice.id {
                                    already_bound_to_this = true;
                                    eligible_outs.push(*out);
                                }
                                continue;
                            }
                        }
                        eligible_outs.push(*out);
                    }

                    if eligible_outs.is_empty() {
                        continue;
                    }

                    if !already_bound_to_this {
                        // Timestamp guard: ignore historical transactions from before this invoice was created.
                        if let Some(ts) = tx.timestamp {
                            if (ts as i64) < invoice_created_ts - 60 {
                                continue;
                            }
                        }
                        let tx_sum: u64 = eligible_outs
                            .iter()
                            .fold(0u64, |acc, o| acc.saturating_add(o.amount));
                        let expected = invoice.amount_grains.max(0) as u64;
                        // Require exact match or within underpayment tolerance (and non-zero) for unambiguous static attribution.
                        if tx_sum == 0 || tx_sum < min_due || tx_sum > expected {
                            continue;
                        }
                    }

                    for out in eligible_outs {
                        let key = (tx.txid.clone(), i64::from(out.out_index));
                        seen_current_outputs.insert(key.clone());
                        if let Some(ref mut bound_map) = bound_outputs {
                            bound_map.insert(key, invoice.id.clone());
                        }
                        repo::upsert_invoice_payment(
                            &self.db,
                            &invoice.id,
                            &tx.txid,
                            i64::from(out.out_index),
                            u64_to_i64_sat(out.amount),
                            u64_to_i64_sat(tx.confirmations),
                            tx.block_height.map(u64_to_i64_sat),
                            tx_ds,
                        )
                        .await?;
                    }
                } else {
                    // Dedicated watch-only address pool: every output to this address belongs to this invoice.
                    for out in matching_outs {
                        let key = (tx.txid.clone(), i64::from(out.out_index));
                        seen_current_outputs.insert(key);
                        repo::upsert_invoice_payment(
                            &self.db,
                            &invoice.id,
                            &tx.txid,
                            i64::from(out.out_index),
                            u64_to_i64_sat(out.amount),
                            u64_to_i64_sat(tx.confirmations),
                            tx.block_height.map(u64_to_i64_sat),
                            tx_ds,
                        )
                        .await?;
                    }
                }
            }

            // On non-terminal invoices (`new`/`processing`), remove any previously recorded payment
            // that is no longer returned by `address_history` (covers dropped mempool txs AND reorged-out blocks).
            if matches!(
                current_status,
                InvoiceStatus::New | InvoiceStatus::Processing
            ) {
                for prev in &existing_payments {
                    let key = (prev.txid.clone(), prev.out_index);
                    if !seen_current_outputs.contains(&key) {
                        repo::delete_invoice_payment(
                            &self.db,
                            &invoice.id,
                            &prev.txid,
                            prev.out_index,
                        )
                        .await?;
                    }
                }
            }
        }

        let payments = repo::list_invoice_payments(&self.db, &invoice.id).await?;

        let received_grains: u64 = payments.iter().fold(0u64, |acc, p| {
            acc.saturating_add(p.amount_grains.max(0) as u64)
        });

        let double_spend_detected = invoice.double_spend_detected != 0
            || payments.iter().any(|p| p.double_spend_detected != 0)
            || payments.iter().any(|p| dsproof_txids.contains(&p.txid));

        // 0-conf settlement is STRICTLY forbidden if a double-spend proof was ever detected.
        let effective_required_confs: u64 = if double_spend_detected {
            (invoice.required_confirmations.max(0) as u64).max(1)
        } else {
            invoice.required_confirmations.max(0) as u64
        };

        let confirmed_grains: u64 = payments
            .iter()
            .filter(|p| (p.confirmations.max(0) as u64) >= effective_required_confs)
            .fold(0u64, |acc, p| {
                acc.saturating_add(p.amount_grains.max(0) as u64)
            });

        let now_dt = Utc::now();
        let now_str = repo::format_rfc3339(now_dt);
        let is_expired_time = repo::parse_rfc3339(&invoice.expires_at)
            .map(|exp| now_dt >= exp)
            .unwrap_or(false);

        let amount_grains = invoice.amount_grains.max(0) as u64;

        let mut new_status = current_status;
        let mut new_reason = invoice.status_reason.clone();
        let mut paid_at = invoice.paid_at.clone();
        let mut settled_at = invoice.settled_at.clone();

        match current_status {
            InvoiceStatus::New => {
                if !is_expired_time {
                    if confirmed_grains > 0 && confirmed_grains >= min_due && !double_spend_detected
                    {
                        new_status = InvoiceStatus::Settled;
                        if paid_at.is_none() {
                            paid_at = Some(now_str.clone());
                        }
                        settled_at = Some(now_str.clone());
                        new_reason = if received_grains > amount_grains {
                            Some("overpaid".to_string())
                        } else {
                            None
                        };
                    } else if received_grains > 0 && received_grains >= min_due {
                        new_status = InvoiceStatus::Processing;
                        if paid_at.is_none() {
                            paid_at = Some(now_str.clone());
                        }
                        if double_spend_detected {
                            new_reason = Some("double_spend_detected".to_string());
                        }
                    } else if double_spend_detected {
                        new_reason = Some("double_spend_detected".to_string());
                    }
                } else if received_grains == 0 {
                    new_status = InvoiceStatus::Expired;
                } else if received_grains < min_due {
                    new_status = InvoiceStatus::Invalid;
                    new_reason = Some("underpaid".to_string());
                } else {
                    new_status = InvoiceStatus::Invalid;
                    new_reason = Some("paid_after_expiry".to_string());
                }
            }
            InvoiceStatus::Processing => {
                if confirmed_grains > 0 && confirmed_grains >= min_due {
                    new_status = InvoiceStatus::Settled;
                    if paid_at.is_none() {
                        paid_at = Some(now_str.clone());
                    }
                    settled_at = Some(now_str.clone());
                    new_reason = if received_grains > amount_grains {
                        Some("overpaid".to_string())
                    } else {
                        None
                    };
                } else if is_expired_time && received_grains < min_due {
                    new_status = InvoiceStatus::Invalid;
                    new_reason = Some("payment_dropped".to_string());
                } else if double_spend_detected {
                    new_reason = Some("double_spend_detected".to_string());
                }
            }
            InvoiceStatus::Expired => {
                // Late payment grace monitoring: any payment seen on a dedicated address after expiry
                // marks the invoice invalid (`paid_after_expiry`) so merchant is alerted.
                if received_grains > 0 {
                    new_status = InvoiceStatus::Invalid;
                    new_reason = Some("paid_after_expiry".to_string());
                }
            }
            InvoiceStatus::Settled | InvoiceStatus::Invalid => {}
        }

        let new_sig: Vec<(String, i64, i64, i64)> = payments
            .iter()
            .map(|p| {
                (
                    p.txid.clone(),
                    p.out_index,
                    p.confirmations,
                    p.double_spend_detected,
                )
            })
            .collect();

        let received_i64 = u64_to_i64_sat(received_grains);
        let confirmed_i64 = u64_to_i64_sat(confirmed_grains);
        let status_changed = new_status != current_status;
        let anything_changed = status_changed
            || received_i64 != invoice.received_grains
            || confirmed_i64 != invoice.confirmed_grains
            || double_spend_detected != (invoice.double_spend_detected != 0)
            || new_reason != invoice.status_reason
            || existing_sig != new_sig;

        if !anything_changed {
            return Ok(());
        }

        let paid_method = if new_status == InvoiceStatus::Settled {
            Some("onchain")
        } else {
            None
        };

        let Some(updated) = repo::update_invoice_state(
            &self.db,
            &invoice.id,
            InvoiceStateUpdate {
                received_grains: received_i64,
                confirmed_grains: confirmed_i64,
                status: new_status.as_str(),
                status_reason: new_reason.as_deref(),
                double_spend_detected,
                paid_at: paid_at.as_deref(),
                settled_at: settled_at.as_deref(),
                paid_method,
            },
        )
        .await?
        else {
            // Invoice was concurrently settled (e.g. via instant ecash checkout); do not overwrite or emit stale event.
            return Ok(());
        };

        let ecash_payments = repo::list_invoice_ecash_payments(&self.db, &updated.id).await?;
        let enabled_mints = repo::list_enabled_store_ecash_mints(&self.db, &store.id).await?;

        let checkout_snapshot = build_checkout_response(
            &updated,
            store,
            &payments,
            &ecash_payments,
            &enabled_mints,
            network,
        );
        self.event_bus.publish(checkout_snapshot);

        if status_changed {
            let invoice_resp = build_invoice_response(
                &updated,
                payments,
                ecash_payments,
                &enabled_mints,
                &self.config.public_url,
            );
            let event_name = new_status.webhook_event_name();
            if let Err(err) = self
                .webhooks
                .enqueue_event(
                    &store.id,
                    Some(&updated.id),
                    event_name,
                    json!({ "invoice": invoice_resp }),
                )
                .await
            {
                tracing::warn!(
                    invoice_id = %updated.id,
                    event = event_name,
                    error = %err,
                    "failed to enqueue webhook on invoice state transition"
                );
            }
        }

        Ok(())
    }

    /// Run background payment watcher loop until shutdown signal.
    pub async fn run_loop(self, mut shutdown: tokio::sync::watch::Receiver<bool>) {
        let interval = Duration::from_millis(self.config.poll_interval_ms.max(250));
        loop {
            if let Err(err) = self.tick().await {
                tracing::error!(error = %err, "payment watcher tick failed");
            }
            tokio::select! {
                _ = tokio::time::sleep(interval) => {}
                _ = shutdown.changed() => {
                    if *shutdown.borrow() {
                        break;
                    }
                }
            }
        }
    }
}

fn u64_to_i64_sat(v: u64) -> i64 {
    v.min(i64::MAX as u64) as i64
}
