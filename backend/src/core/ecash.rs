//! Store-level SIP-0002 ecash orchestration: checkout redemption, mint allowlist management,
//! balances/overview assembly, 2FA-protected sends & melts, minting, consolidation, and migration.

use chrono::Utc;
use serde_json::json;
use sqlx::SqlitePool;

use crate::core::dto::{
    build_checkout_response, build_invoice_response, EcashAddMintResponse, EcashCheckoutReceipt,
    EcashConsolidateResponse, EcashDeleteMintResponse, EcashInitResponse, EcashMeltResponse,
    EcashMigrateResponse, EcashMintClaimResponse, EcashMintQuoteResponse, EcashMintResponse,
    EcashMintSummary, EcashReceiveResponse, EcashSendResponse, EcashTransactionResponse,
    EcashTransactionsListResponse, EcashWalletOverview, PayInvoiceWithEcashResponse,
    StoreEcashSummary,
};
use crate::core::events::CheckoutEventBus;
use crate::core::wallet::{InvoiceLocks, StoreLocks};
use crate::db::models::StoreEcashMintRow;
use crate::db::repo::{
    self, NewEcashTransaction, SettleEcashInvoiceParams, SettleEcashOutcome, UpsertEcashMintParams,
};
use crate::ecash::{
    prevalidate_bearer_token, validate_mint_url, validate_quote_id, EcashFederationWalletStats,
    EcashGateway, EcashMeltSpeed,
};
use crate::error::{AppError, AppResult};
use crate::scruple::address::parse_and_validate_address;
use crate::traits::ScrupleGateway;
use crate::types::{
    format_grains_as_xsl, ScrupleNetwork, DEFAULT_MERCHANT_SOFT_CAP_GRAINS, DUST_FLOOR_GRAINS,
};
use crate::webhooks::dispatcher::WebhookDispatcher;
use crate::webhooks::signing::EVENT_INVOICE_SETTLED;

fn u64_to_i64_checked(value: u64, field: &str) -> AppResult<i64> {
    i64::try_from(value).map_err(|_| {
        AppError::bad_request(
            "AMOUNT_TOO_LARGE",
            format!("{field} exceeds maximum supported integer grains"),
        )
    })
}

/// Summarize store ecash mint count & live balance for `StoreResponse` / `StoreStatsResponse`.
pub async fn load_store_ecash_summary(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    store_id: &str,
) -> AppResult<StoreEcashSummary> {
    let mints = repo::list_store_ecash_mints(db, store_id).await?;
    let enabled_mint_count = mints.iter().filter(|m| m.enabled != 0).count() as i64;
    let mint_count = mints.len() as i64;

    let balance_grains = if mint_count > 0 || ecash.is_initialized(store_id).await {
        match ecash.wallet_stats(store_id, network).await {
            Ok(stats) => stats
                .by_federation
                .values()
                .fold(0u64, |acc, f| acc.saturating_add(f.balance_grains)),
            Err(err) => {
                tracing::warn!(store_id = %store_id, error = %err, "failed to load ecash wallet stats");
                0
            }
        }
    } else {
        0
    };

    Ok(StoreEcashSummary {
        mint_count,
        enabled_mint_count,
        balance_grains,
    })
}

fn build_mint_summary(
    row: &StoreEcashMintRow,
    stats: Option<&EcashFederationWalletStats>,
) -> EcashMintSummary {
    let balance = stats.map(|s| s.balance_grains).unwrap_or(0);
    let max_single_send = stats.map(|s| s.max_single_send_grains).unwrap_or(0);
    EcashMintSummary {
        federation_id: row.federation_id.clone(),
        name: row.name.clone(),
        urls: row.urls(),
        enabled: row.enabled != 0,
        is_primary: row.is_primary != 0,
        network: row.network.clone(),
        status: row.status.clone(),
        balance_grains: balance,
        balance_xsl: format_grains_as_xsl(balance),
        unspent_note_count: stats.map(|s| s.unspent_note_count).unwrap_or(0),
        max_single_send_grains: max_single_send,
        max_single_send_xsl: format_grains_as_xsl(max_single_send),
        swap_fee_grains: row.swap_fee_grains.max(0) as u64,
        min_melt_fee_reserve_grains: row.min_melt_fee_reserve_grains.max(0) as u64,
        soft_balance_cap_grains: row.soft_balance_cap_grains.max(0) as u64,
        retired_tree_grains: stats.map(|s| s.retired_tree_grains).unwrap_or(0),
        reserves_healthy: row.reserves_healthy.map(|v| v != 0),
        last_synced_at: row.last_synced_at.clone(),
        last_error: row.last_error.clone(),
    }
}

/// Build the full Admin Ecash Wallet overview for a store.
#[allow(clippy::too_many_arguments)]
pub async fn get_ecash_wallet_overview(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    default_mint_url: Option<String>,
    default_mint_urls: Vec<String>,
    store_id: &str,
    is_owner: bool,
    totp_enabled: bool,
) -> AppResult<EcashWalletOverview> {
    let store = repo::get_store_by_id(db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let mint_rows = repo::list_store_ecash_mints(db, store_id).await?;
    let wallet_stats = ecash.wallet_stats(store_id, network).await?;

    let mut total_balance_grains = 0u64;
    let mut total_unspent_notes = 0usize;
    let mut notes_needing_consolidation = 0usize;
    let mut retired_tree_warning = false;
    let mut mints = Vec::with_capacity(mint_rows.len());

    for row in &mint_rows {
        let st = wallet_stats.by_federation.get(&row.federation_id);
        if let Some(s) = st {
            total_balance_grains = total_balance_grains.saturating_add(s.balance_grains);
            total_unspent_notes += s.unspent_note_count;
            notes_needing_consolidation += s.notes_needing_consolidation;
            if s.retired_tree_grains > 0 {
                retired_tree_warning = true;
            }
        }
        mints.push(build_mint_summary(row, st));
    }

    Ok(EcashWalletOverview {
        initialized: wallet_stats.initialized,
        ecash_enabled: store.ecash_enabled != 0,
        default_payment_method: store.default_payment_method,
        default_mint_url,
        default_mint_urls,
        total_balance_grains,
        total_balance_xsl: format_grains_as_xsl(total_balance_grains),
        total_unspent_notes,
        mints,
        notes_needing_consolidation,
        retired_tree_warning,
        can_spend: is_owner && wallet_stats.initialized,
        totp_enabled,
    })
}

/// Public checkout ecash token redemption with strict pre-validation, allowlist check,
/// pre-swap underpayment rejection, shared `InvoiceLocks` serialization, atomic settlement,
/// unconditional ledger persistence on post-swap conflict, SSE push, and webhook dispatch.
#[allow(clippy::too_many_arguments)]
pub async fn pay_invoice_with_ecash(
    db: &SqlitePool,
    scruple: &dyn ScrupleGateway,
    ecash: &dyn EcashGateway,
    event_bus: &CheckoutEventBus,
    webhooks: &WebhookDispatcher,
    invoice_locks: &InvoiceLocks,
    public_url: &str,
    invoice_id: &str,
    token_str: &str,
) -> AppResult<PayInvoiceWithEcashResponse> {
    // 0. Check invoice existence BEFORE acquiring `InvoiceLocks` so random unauthenticated
    //    `invoice_id` probes can never allocate lock entries.
    if repo::get_invoice_by_id(db, invoice_id).await?.is_none() {
        return Err(AppError::not_found(
            "INVOICE_NOT_FOUND",
            "Invoice not found",
        ));
    }

    // 1. Strict TokenV1 decode & bearer-only pre-validation BEFORE locking or touching wallet/mint.
    let validated = prevalidate_bearer_token(token_str)?;

    // Serialize concurrent checkout submissions, watcher updates, and invalidation on this invoice.
    let _inv_guard = invoice_locks.lock_invoice(invoice_id).await;

    let invoice = repo::get_invoice_by_id(db, invoice_id)
        .await?
        .ok_or_else(|| AppError::not_found("INVOICE_NOT_FOUND", "Invoice not found"))?;
    let store = repo::get_store_by_id(db, &invoice.store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;

    if invoice.ecash_enabled == 0 {
        return Err(AppError::bad_request(
            "ECASH_NOT_ENABLED",
            "Ecash payment is not enabled for this invoice",
        ));
    }

    // Reject already-settled, processing, invalid, or expired invoices BEFORE touching wallet/mint!
    if invoice.status == "expired" {
        return Err(AppError::conflict(
            "INVOICE_EXPIRED",
            "This invoice has expired and can no longer be paid",
        ));
    }
    if invoice.status != "new" {
        return Err(AppError::conflict(
            "INVOICE_NOT_PAYABLE",
            format!(
                "Invoice is in state {:?} and cannot be paid",
                invoice.status
            ),
        ));
    }
    if let Some(exp) = repo::parse_rfc3339(&invoice.expires_at) {
        if Utc::now() >= exp {
            return Err(AppError::conflict(
                "INVOICE_EXPIRED",
                "This invoice has expired and can no longer be paid",
            ));
        }
    }

    // 2. Explicit store allowlist check BEFORE calling wallet.receive() (prevents rogue-mint theft!).
    let enabled_mints = repo::list_enabled_store_ecash_mints(db, &store.id).await?;
    let mint_row = enabled_mints
        .iter()
        .find(|m| m.federation_id == validated.fed_id_hex && m.enabled != 0)
        .ok_or_else(|| {
            AppError::bad_request(
                "ECASH_UNTRUSTED_MINT",
                "This ecash token was issued by a mint that is not accepted by this store",
            )
        })?;

    // 3. Enforce exact/minimum amount & swap fee BEFORE swapping so underpaid customer tokens are NOT consumed!
    let required_grains = invoice.amount_grains.max(0) as u64;
    let swap_fee_grains = mint_row.swap_fee_grains.max(0) as u64;
    if validated.total_in_grains < required_grains || validated.total_in_grains <= swap_fee_grains {
        return Err(AppError::bad_request(
            "ECASH_UNDERPAID",
            format!(
                "Submitted ecash token value ({} grains) is less than the required invoice amount ({} grains); your token was NOT redeemed",
                validated.total_in_grains, required_grains
            ),
        ));
    }

    // Require live mint swap to credit at least `required_grains - cached_swap_fee` (min 1 grain)
    // so a mint silently hiking its swap fee cannot drain the invoice value.
    let min_net_grains = required_grains.saturating_sub(swap_fee_grains).max(1);

    // 4. Mandatory swap-on-receipt against the trusted mint (verifies >= M ML-DSA-65 guardian sigs).
    let network = scruple.current_network().await;
    let rx = ecash
        .receive_token(
            &store.id,
            network,
            &mint_row.federation_id,
            &validated.raw_token,
            Some(min_net_grains),
        )
        .await?;

    let gross_i64 = u64_to_i64_checked(rx.gross_grains, "gross_grains")?;
    let fee_i64 = u64_to_i64_checked(rx.fee_grains, "fee_grains")?;
    let net_i64 = u64_to_i64_checked(rx.net_grains, "net_grains")?;

    // Refresh cached `swap_fee_grains` if live swap observed a different fee.
    if rx.fee_grains != swap_fee_grains {
        let _ =
            repo::update_store_ecash_mint_swap_fee(db, &store.id, &rx.federation_id, fee_i64).await;
    }

    // 5. Atomically settle invoice & persist receipt + ecash ledger entry.
    //    NEVER rolls back `ecash_transactions` once `receive_token` has committed on the mint!
    let outcome = repo::settle_invoice_with_ecash_atomic(
        db,
        SettleEcashInvoiceParams {
            invoice_id: &invoice.id,
            store_id: &store.id,
            federation_id: &rx.federation_id,
            request_id: &rx.request_id,
            out_tree_id: i64::from(rx.out_tree_id),
            leaf_index: i64::from(rx.leaf_index),
            gross_grains: gross_i64,
            fee_grains: fee_i64,
            net_grains: net_i64,
            memo: if validated.memo.is_empty() {
                Some(invoice.id.as_str())
            } else {
                Some(validated.memo.as_str())
            },
        },
    )
    .await?;

    let (updated_inv, ecash_payment) = match outcome {
        SettleEcashOutcome::Settled {
            invoice, payment, ..
        } => (invoice, payment),
        SettleEcashOutcome::ConflictAfterSwap {
            invoice: conflict_inv,
            tx_row,
        } => {
            tracing::error!(
                invoice_id = %conflict_inv.id,
                invoice_status = %conflict_inv.status,
                ecash_tx_id = %tx_row.id,
                request_id = %rx.request_id,
                gross_grains = rx.gross_grains,
                net_grains = rx.net_grains,
                "ecash token redeemed after invoice reached non-payable state; recorded as checkout_unapplied"
            );
            return Err(AppError::conflict(
                "ECASH_CONFLICT_AFTER_SWAP",
                format!(
                    "Your ecash token was redeemed (receipt {}), but this invoice was already {}. Please contact the merchant with receipt ID {} for resolution.",
                    tx_row.id, conflict_inv.status, tx_row.id
                ),
            ));
        }
    };

    let onchain_payments = repo::list_invoice_payments(db, &updated_inv.id).await?;
    let ecash_payments = vec![ecash_payment.clone()];

    let checkout_snapshot = build_checkout_response(
        &updated_inv,
        &store,
        &onchain_payments,
        &ecash_payments,
        &enabled_mints,
        network,
    );
    event_bus.publish(checkout_snapshot.clone());

    let invoice_resp = build_invoice_response(
        &updated_inv,
        onchain_payments,
        ecash_payments,
        &enabled_mints,
        public_url,
    );
    if let Err(err) = webhooks
        .enqueue_event(
            &store.id,
            Some(&updated_inv.id),
            EVENT_INVOICE_SETTLED,
            json!({ "invoice": invoice_resp }),
        )
        .await
    {
        tracing::warn!(
            invoice_id = %updated_inv.id,
            error = %err,
            "failed to enqueue invoice.settled webhook after ecash settlement"
        );
    }

    let receipt = EcashCheckoutReceipt {
        federation_id: ecash_payment.federation_id,
        request_id: ecash_payment.request_id,
        gross_grains: rx.gross_grains,
        gross_xsl: format_grains_as_xsl(rx.gross_grains),
        fee_grains: rx.fee_grains,
        net_grains: rx.net_grains,
        net_xsl: format_grains_as_xsl(rx.net_grains),
        settled_at: ecash_payment.settled_at,
    };

    Ok(PayInvoiceWithEcashResponse {
        invoice: checkout_snapshot,
        receipt,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn init_store_ecash_wallet(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    store_id: &str,
    actor_user_id: &str,
    mnemonic: Option<&str>,
    ip_address: Option<&str>,
) -> AppResult<EcashInitResponse> {
    let is_import = mnemonic.map(|s| !s.trim().is_empty()).unwrap_or(false);
    let generated = ecash.init_wallet(store_id, network, mnemonic).await?;
    let action = if is_import {
        "ecash.wallet_imported"
    } else {
        "ecash.wallet_initialized"
    };
    let _ = repo::insert_audit_log(
        db,
        Some(actor_user_id),
        Some(store_id),
        action,
        &json!({ "imported": is_import }).to_string(),
        ip_address,
    )
    .await;
    Ok(EcashInitResponse {
        initialized: true,
        mnemonic: generated,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn add_store_ecash_mint(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    allow_local: bool,
    store_id: &str,
    actor_user_id: Option<&str>,
    raw_urls: &[String],
    name: Option<&str>,
    soft_balance_cap_grains: Option<u64>,
    make_primary: bool,
    ip_address: Option<&str>,
) -> AppResult<EcashAddMintResponse> {
    if raw_urls.is_empty() || raw_urls.len() > 15 {
        return Err(AppError::bad_request(
            "INVALID_MINT_URLS",
            "Provide between 1 and 15 mint guardian URLs",
        ));
    }

    let mut validated_urls = Vec::with_capacity(raw_urls.len());
    for raw in raw_urls {
        let clean = validate_mint_url(raw, network, allow_local)
            .map_err(|msg| AppError::bad_request("INVALID_MINT_URL", msg))?;
        if !validated_urls.iter().any(|u| u == &clean) {
            validated_urls.push(clean);
        }
    }

    let cap = soft_balance_cap_grains.unwrap_or(DEFAULT_MERCHANT_SOFT_CAP_GRAINS);
    let cap_i64 = u64_to_i64_checked(cap, "soft_balance_cap_grains")?;

    let joined = ecash
        .join_federation(store_id, network, &validated_urls, cap)
        .await?;

    let swap_fee_i64 = u64_to_i64_checked(joined.swap_fee_grains, "swap_fee_grains")?;
    let min_melt_i64 = u64_to_i64_checked(
        joined.min_melt_fee_reserve_grains,
        "min_melt_fee_reserve_grains",
    )?;

    let display_name = name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| {
            url::Url::parse(&validated_urls[0])
                .ok()
                .and_then(|u| u.host_str().map(ToOwned::to_owned))
                .unwrap_or_else(|| format!("Mint {}", &joined.federation_id[..8]))
        });

    let urls_json = serde_json::to_string(&validated_urls)
        .map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;
    let now = repo::now_rfc3339();

    let row = repo::upsert_store_ecash_mint(
        db,
        UpsertEcashMintParams {
            store_id,
            federation_id: &joined.federation_id,
            name: &display_name,
            urls_json: &urls_json,
            enabled: true,
            is_primary: make_primary,
            network: &joined.network,
            status: &joined.status,
            swap_fee_grains: swap_fee_i64,
            min_melt_fee_reserve_grains: min_melt_i64,
            soft_balance_cap_grains: cap_i64,
            reserves_healthy: joined.reserves_healthy,
            last_synced_at: Some(&now),
            last_error: None,
        },
    )
    .await?;

    let _ = repo::insert_audit_log(
        db,
        actor_user_id,
        Some(store_id),
        "ecash.mint_added",
        &json!({
            "federation_id": row.federation_id,
            "name": row.name,
            "urls": validated_urls,
            "is_primary": row.is_primary != 0
        })
        .to_string(),
        ip_address,
    )
    .await;

    let stats = ecash.wallet_stats(store_id, network).await.ok();
    let fed_stats = stats
        .as_ref()
        .and_then(|s| s.by_federation.get(&row.federation_id));

    Ok(EcashAddMintResponse {
        mint: build_mint_summary(&row, fed_stats),
        mnemonic: joined.initialized_mnemonic,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn update_store_ecash_mint(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    store_id: &str,
    actor_user_id: &str,
    federation_id: &str,
    name: Option<&str>,
    enabled: Option<bool>,
    is_primary: Option<bool>,
    soft_balance_cap_grains: Option<u64>,
    ip_address: Option<&str>,
) -> AppResult<EcashMintResponse> {
    if let Some(n) = name {
        let t = n.trim();
        if t.is_empty() || t.len() > 120 {
            return Err(AppError::bad_request(
                "INVALID_NAME",
                "Mint name must be between 1 and 120 characters",
            ));
        }
    }

    // Validate i64 conversion BEFORE mutating wallet.json so DB and wallet.json never desync!
    let cap_i64 = match soft_balance_cap_grains {
        Some(cap) => Some(u64_to_i64_checked(cap, "soft_balance_cap_grains")?),
        None => None,
    };

    if let Some(cap) = soft_balance_cap_grains {
        ecash
            .set_soft_balance_cap(store_id, network, federation_id, cap)
            .await?;
    }

    let row = repo::update_store_ecash_mint(
        db,
        store_id,
        federation_id,
        name,
        enabled,
        is_primary,
        cap_i64,
    )
    .await?;

    let _ = repo::insert_audit_log(
        db,
        Some(actor_user_id),
        Some(store_id),
        "ecash.mint_updated",
        &json!({
            "federation_id": row.federation_id,
            "name": row.name,
            "enabled": row.enabled != 0,
            "is_primary": row.is_primary != 0,
            "soft_balance_cap_grains": row.soft_balance_cap_grains
        })
        .to_string(),
        ip_address,
    )
    .await;

    let stats = ecash.wallet_stats(store_id, network).await.ok();
    let fed_stats = stats
        .as_ref()
        .and_then(|s| s.by_federation.get(&row.federation_id));

    Ok(EcashMintResponse {
        mint: build_mint_summary(&row, fed_stats),
    })
}

pub async fn delete_store_ecash_mint(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    store_id: &str,
    actor_user_id: &str,
    federation_id: &str,
    ip_address: Option<&str>,
) -> AppResult<EcashDeleteMintResponse> {
    let _existing = repo::get_store_ecash_mint(db, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))?;

    ecash
        .remove_federation(store_id, network, federation_id)
        .await?;

    let deleted = repo::delete_store_ecash_mint(db, store_id, federation_id).await?;
    let _ = repo::insert_audit_log(
        db,
        Some(actor_user_id),
        Some(store_id),
        "ecash.mint_deleted",
        &json!({ "federation_id": federation_id, "deleted": deleted }).to_string(),
        ip_address,
    )
    .await;
    Ok(EcashDeleteMintResponse { deleted })
}

pub async fn sync_store_ecash_mint(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    store_id: &str,
    federation_id: &str,
) -> AppResult<EcashMintResponse> {
    let _existing = repo::get_store_ecash_mint(db, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))?;

    match ecash
        .sync_federation(store_id, network, federation_id)
        .await
    {
        Ok(synced) => {
            let swap_fee_i64 = u64_to_i64_checked(synced.swap_fee_grains, "swap_fee_grains")?;
            let min_melt_i64 = u64_to_i64_checked(
                synced.min_melt_fee_reserve_grains,
                "min_melt_fee_reserve_grains",
            )?;
            let row = repo::update_store_ecash_mint_sync(
                db,
                store_id,
                federation_id,
                &synced.status,
                swap_fee_i64,
                min_melt_i64,
                synced.reserves_healthy,
                None,
            )
            .await?;

            let stats = ecash.wallet_stats(store_id, network).await.ok();
            let fed_stats = stats
                .as_ref()
                .and_then(|s| s.by_federation.get(&row.federation_id));
            Ok(EcashMintResponse {
                mint: build_mint_summary(&row, fed_stats),
            })
        }
        Err(err) => {
            let err_msg = err.to_string();
            // Preserve previous `last_synced_at` while persisting `last_error`!
            let _ = repo::record_store_ecash_mint_sync_error(db, store_id, federation_id, &err_msg)
                .await;
            Err(err)
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn admin_receive_ecash(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    store_id: &str,
    actor_user_id: &str,
    token_str: &str,
    ip_address: Option<&str>,
) -> AppResult<EcashReceiveResponse> {
    let validated = prevalidate_bearer_token(token_str)?;

    // Explicit allowlist check BEFORE calling wallet.receive()!
    let mint_row = repo::get_store_ecash_mint(db, store_id, &validated.fed_id_hex)
        .await?
        .filter(|m| m.enabled != 0)
        .ok_or_else(|| {
            AppError::bad_request(
                "ECASH_UNTRUSTED_MINT",
                "Token mint is not in this store's enabled mint list; add the mint first",
            )
        })?;

    let rx = ecash
        .receive_token(
            store_id,
            network,
            &mint_row.federation_id,
            &validated.raw_token,
            Some(1),
        )
        .await?;

    let gross_i64 = u64_to_i64_checked(rx.gross_grains, "gross_grains")?;
    let fee_i64 = u64_to_i64_checked(rx.fee_grains, "fee_grains")?;
    let net_i64 = u64_to_i64_checked(rx.net_grains, "net_grains")?;

    let tx_row = repo::insert_ecash_transaction(
        db,
        NewEcashTransaction {
            store_id,
            invoice_id: None,
            federation_id: &rx.federation_id,
            kind: "admin_receive",
            gross_grains: gross_i64,
            fee_grains: fee_i64,
            net_grains: net_i64,
            status: "completed",
            request_id: Some(&rx.request_id),
            quote_id: None,
            l1_txid: None,
            memo: if validated.memo.is_empty() {
                None
            } else {
                Some(validated.memo.as_str())
            },
            destination: None,
        },
    )
    .await?;

    let _ = repo::insert_audit_log(
        db,
        Some(actor_user_id),
        Some(store_id),
        "ecash.admin_receive",
        &json!({
            "federation_id": rx.federation_id,
            "gross_grains": rx.gross_grains,
            "fee_grains": rx.fee_grains,
            "net_grains": rx.net_grains,
            "transaction_id": tx_row.id
        })
        .to_string(),
        ip_address,
    )
    .await;

    Ok(EcashReceiveResponse {
        federation_id: rx.federation_id,
        gross_grains: rx.gross_grains,
        gross_xsl: format_grains_as_xsl(rx.gross_grains),
        fee_grains: rx.fee_grains,
        net_grains: rx.net_grains,
        net_xsl: format_grains_as_xsl(rx.net_grains),
        transaction_id: tx_row.id,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn admin_send_ecash(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    store_locks: &StoreLocks,
    network: ScrupleNetwork,
    store_id: &str,
    actor_user_id: &str,
    totp_matched_step: i64,
    federation_id: &str,
    amount_grains: u64,
    memo: Option<&str>,
    ip_address: Option<&str>,
) -> AppResult<EcashSendResponse> {
    let _guard = store_locks.lock_store(&format!("ecash:{store_id}")).await;

    let _mint = repo::get_store_ecash_mint(db, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))?;

    if amount_grains == 0 {
        return Err(AppError::bad_request(
            "INVALID_AMOUNT",
            "Send amount must be at least 1 grain",
        ));
    }
    let _ = u64_to_i64_checked(amount_grains, "amount_grains")?;

    let clean_memo = memo.map(str::trim).unwrap_or("");
    if clean_memo.len() > 256 {
        return Err(AppError::bad_request(
            "INVALID_MEMO",
            "Ecash memo cannot exceed 256 bytes",
        ));
    }

    // Atomically claim the verified TOTP step right before executing the outgoing spend (anti-replay!).
    let claimed = repo::claim_totp_step_atomic(db, actor_user_id, totp_matched_step).await?;
    if !claimed {
        return Err(AppError::unauthorized(
            "TOTP_INVALID",
            "Authenticator code has already been used; wait for the next 30-second code",
        ));
    }

    let sent = ecash
        .send_token(store_id, network, federation_id, amount_grains, clean_memo)
        .await?;

    // CRITICAL FUND SAFETY: `ecash.send_token()` already spent the inputs and produced a one-time
    // bearer token. If the DB insert fails, NEVER discard `sent.token`! Log critically and still
    // return the token to the owner.
    let gross_i64 = sent
        .amount_grains
        .saturating_add(sent.fee_grains)
        .min(i64::MAX as u64) as i64;
    let fee_i64 = sent.fee_grains.min(i64::MAX as u64) as i64;
    let net_i64 = sent.amount_grains.min(i64::MAX as u64) as i64;

    let transaction_id = match repo::insert_ecash_transaction(
        db,
        NewEcashTransaction {
            store_id,
            invoice_id: None,
            federation_id: &sent.federation_id,
            kind: "send_token",
            gross_grains: gross_i64,
            fee_grains: fee_i64,
            net_grains: net_i64,
            status: "completed",
            request_id: Some(&sent.request_id),
            quote_id: None,
            l1_txid: None,
            memo: if clean_memo.is_empty() {
                None
            } else {
                Some(clean_memo)
            },
            destination: None,
        },
    )
    .await
    {
        Ok(row) => row.id,
        Err(err) => {
            tracing::error!(
                store_id = %store_id,
                federation_id = %sent.federation_id,
                request_id = %sent.request_id,
                amount_grains = sent.amount_grains,
                fee_grains = sent.fee_grains,
                error = %err,
                "CRITICAL: ecash send_token succeeded on mint but SQLite ledger insert failed; returning bearer token to owner so funds are not lost"
            );
            format!("unlogged:{}", sent.request_id)
        }
    };

    let _ = repo::insert_audit_log(
        db,
        Some(actor_user_id),
        Some(store_id),
        "ecash.send",
        &json!({
            "federation_id": sent.federation_id,
            "amount_grains": sent.amount_grains,
            "fee_grains": sent.fee_grains,
            "transaction_id": transaction_id
        })
        .to_string(),
        ip_address,
    )
    .await;

    Ok(EcashSendResponse {
        token: sent.token,
        federation_id: sent.federation_id,
        amount_grains: sent.amount_grains,
        amount_xsl: format_grains_as_xsl(sent.amount_grains),
        fee_grains: sent.fee_grains,
        change_grains: sent.change_grains,
        transaction_id,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn admin_melt_ecash(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    store_locks: &StoreLocks,
    network: ScrupleNetwork,
    store_id: &str,
    actor_user_id: &str,
    totp_matched_step: i64,
    federation_id: &str,
    address: &str,
    amount_grains: u64,
    speed: EcashMeltSpeed,
    ip_address: Option<&str>,
) -> AppResult<EcashMeltResponse> {
    let _guard = store_locks.lock_store(&format!("ecash:{store_id}")).await;

    let _mint = repo::get_store_ecash_mint(db, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))?;

    if amount_grains < DUST_FLOOR_GRAINS {
        return Err(AppError::bad_request(
            "AMOUNT_BELOW_DUST",
            format!("Melt amount must be at least {DUST_FLOOR_GRAINS} grains (0.00005 XSL)"),
        ));
    }
    let _ = u64_to_i64_checked(amount_grains, "amount_grains")?;

    let parsed_addr = parse_and_validate_address(address, network)
        .map_err(|msg| AppError::bad_request("INVALID_ADDRESS", msg))?;

    // Atomically claim the verified TOTP step right before executing the outgoing melt (anti-replay!).
    let claimed = repo::claim_totp_step_atomic(db, actor_user_id, totp_matched_step).await?;
    if !claimed {
        return Err(AppError::unauthorized(
            "TOTP_INVALID",
            "Authenticator code has already been used; wait for the next 30-second code",
        ));
    }

    let melted = ecash
        .melt(
            store_id,
            network,
            federation_id,
            &parsed_addr.canonical_bech32m,
            amount_grains,
            speed,
        )
        .await?;

    let gross_i64 = melted
        .amount_grains
        .saturating_add(melted.fee_reserve_grains)
        .min(i64::MAX as u64) as i64;
    let fee_i64 = melted.fee_reserve_grains.min(i64::MAX as u64) as i64;
    let net_i64 = melted.amount_grains.min(i64::MAX as u64) as i64;

    let transaction_id = match repo::insert_ecash_transaction(
        db,
        NewEcashTransaction {
            store_id,
            invoice_id: None,
            federation_id: &melted.federation_id,
            kind: "melt",
            gross_grains: gross_i64,
            fee_grains: fee_i64,
            net_grains: net_i64,
            status: &melted.status,
            request_id: Some(&melted.request_id),
            quote_id: Some(&melted.quote_id),
            l1_txid: melted.l1_txid.as_deref(),
            memo: None,
            destination: Some(&parsed_addr.canonical_bech32m),
        },
    )
    .await
    {
        Ok(row) => row.id,
        Err(err) => {
            tracing::error!(
                store_id = %store_id,
                federation_id = %melted.federation_id,
                quote_id = %melted.quote_id,
                request_id = %melted.request_id,
                amount_grains = melted.amount_grains,
                error = %err,
                "CRITICAL: ecash melt submitted to mint but SQLite ledger insert failed"
            );
            format!("unlogged:{}", melted.request_id)
        }
    };

    let _ = repo::insert_audit_log(
        db,
        Some(actor_user_id),
        Some(store_id),
        "ecash.melt",
        &json!({
            "federation_id": melted.federation_id,
            "quote_id": melted.quote_id,
            "amount_grains": melted.amount_grains,
            "destination": parsed_addr.canonical_bech32m,
            "transaction_id": transaction_id
        })
        .to_string(),
        ip_address,
    )
    .await;

    Ok(EcashMeltResponse {
        quote_id: melted.quote_id,
        status: melted.status,
        federation_id: melted.federation_id,
        amount_grains: melted.amount_grains,
        amount_xsl: format_grains_as_xsl(melted.amount_grains),
        fee_reserve_grains: melted.fee_reserve_grains,
        l1_txid: melted.l1_txid,
        transaction_id,
    })
}

pub async fn admin_mint_quote(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    store_id: &str,
    federation_id: &str,
    amount_grains: u64,
) -> AppResult<EcashMintQuoteResponse> {
    let _ = u64_to_i64_checked(amount_grains, "amount_grains")?;
    let _mint = repo::get_store_ecash_mint(db, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))?;

    let q = ecash
        .mint_quote(store_id, network, federation_id, amount_grains)
        .await?;

    Ok(EcashMintQuoteResponse {
        quote_id: q.quote_id,
        address: q.address,
        amount_grains: q.amount_grains,
        amount_xsl: format_grains_as_xsl(q.amount_grains),
        state: q.state,
        required_confirmations: q.required_confirmations,
        expiry_unix: q.expiry_unix,
    })
}

pub async fn admin_mint_claim(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    network: ScrupleNetwork,
    store_id: &str,
    federation_id: &str,
    quote_id: &str,
) -> AppResult<EcashMintClaimResponse> {
    let clean_quote_id = validate_quote_id(quote_id)?;
    let _mint = repo::get_store_ecash_mint(db, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))?;

    let claim = ecash
        .mint_claim(store_id, network, federation_id, clean_quote_id)
        .await?;

    let transaction_id = if claim.minted_grains > 0 {
        let minted_i64 = u64_to_i64_checked(claim.minted_grains, "minted_grains")?;
        let tx = repo::insert_ecash_transaction(
            db,
            NewEcashTransaction {
                store_id,
                invoice_id: None,
                federation_id: &claim.federation_id,
                kind: "mint",
                gross_grains: minted_i64,
                fee_grains: 0,
                net_grains: minted_i64,
                status: "completed",
                request_id: None,
                quote_id: Some(&claim.quote_id),
                l1_txid: None,
                memo: None,
                destination: None,
            },
        )
        .await?;
        Some(tx.id)
    } else {
        None
    };

    Ok(EcashMintClaimResponse {
        federation_id: claim.federation_id,
        quote_id: claim.quote_id,
        state: claim.state,
        minted_grains: claim.minted_grains,
        minted_xsl: format_grains_as_xsl(claim.minted_grains),
        transaction_id,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn admin_consolidate_ecash(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    store_locks: &StoreLocks,
    network: ScrupleNetwork,
    store_id: &str,
    actor_user_id: &str,
    federation_id: &str,
    ip_address: Option<&str>,
) -> AppResult<EcashConsolidateResponse> {
    let _guard = store_locks.lock_store(&format!("ecash:{store_id}")).await;
    let _mint = repo::get_store_ecash_mint(db, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))?;

    let res = ecash
        .consolidate_notes(store_id, network, federation_id)
        .await?;

    let gross_i64 = u64_to_i64_checked(
        res.output_grains.saturating_add(res.fee_grains),
        "gross_grains",
    )?;
    let fee_i64 = u64_to_i64_checked(res.fee_grains, "fee_grains")?;
    let net_i64 = u64_to_i64_checked(res.output_grains, "output_grains")?;

    let tx = repo::insert_ecash_transaction(
        db,
        NewEcashTransaction {
            store_id,
            invoice_id: None,
            federation_id: &res.federation_id,
            kind: "consolidate",
            gross_grains: gross_i64,
            fee_grains: fee_i64,
            net_grains: net_i64,
            status: "completed",
            request_id: Some(&res.request_id),
            quote_id: None,
            l1_txid: None,
            memo: Some(&format!("Merged {} notes", res.inputs_merged)),
            destination: None,
        },
    )
    .await?;

    let _ = repo::insert_audit_log(
        db,
        Some(actor_user_id),
        Some(store_id),
        "ecash.consolidate",
        &json!({
            "federation_id": res.federation_id,
            "inputs_merged": res.inputs_merged,
            "fee_grains": res.fee_grains,
            "output_grains": res.output_grains,
            "transaction_id": tx.id
        })
        .to_string(),
        ip_address,
    )
    .await;

    Ok(EcashConsolidateResponse {
        federation_id: res.federation_id,
        inputs_merged: res.inputs_merged,
        fee_grains: res.fee_grains,
        output_grains: res.output_grains,
        output_xsl: format_grains_as_xsl(res.output_grains),
        transaction_id: tx.id,
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn admin_migrate_ecash(
    db: &SqlitePool,
    ecash: &dyn EcashGateway,
    store_locks: &StoreLocks,
    network: ScrupleNetwork,
    store_id: &str,
    actor_user_id: &str,
    federation_id: &str,
    ip_address: Option<&str>,
) -> AppResult<EcashMigrateResponse> {
    let _guard = store_locks.lock_store(&format!("ecash:{store_id}")).await;
    let _mint = repo::get_store_ecash_mint(db, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))?;

    let res = ecash
        .migrate_retired_notes(store_id, network, federation_id)
        .await?;

    let transaction_id = if res.migrated_notes > 0 {
        let gross_i64 = u64_to_i64_checked(res.migrated_grains, "migrated_grains")?;
        let fee_i64 = u64_to_i64_checked(res.fee_grains, "fee_grains")?;
        let net_i64 = u64_to_i64_checked(
            res.migrated_grains.saturating_sub(res.fee_grains),
            "net_grains",
        )?;
        let tx = repo::insert_ecash_transaction(
            db,
            NewEcashTransaction {
                store_id,
                invoice_id: None,
                federation_id: &res.federation_id,
                kind: "migrate",
                gross_grains: gross_i64,
                fee_grains: fee_i64,
                net_grains: net_i64,
                status: "completed",
                request_id: None,
                quote_id: None,
                l1_txid: None,
                memo: Some(&format!("Migrated {} retired notes", res.migrated_notes)),
                destination: None,
            },
        )
        .await?;

        let _ = repo::insert_audit_log(
            db,
            Some(actor_user_id),
            Some(store_id),
            "ecash.migrate",
            &json!({
                "federation_id": res.federation_id,
                "migrated_notes": res.migrated_notes,
                "migrated_grains": res.migrated_grains,
                "fee_grains": res.fee_grains,
                "transaction_id": tx.id
            })
            .to_string(),
            ip_address,
        )
        .await;

        Some(tx.id)
    } else {
        None
    };

    Ok(EcashMigrateResponse {
        federation_id: res.federation_id,
        migrated_notes: res.migrated_notes,
        migrated_grains: res.migrated_grains,
        migrated_xsl: format_grains_as_xsl(res.migrated_grains),
        transaction_id,
    })
}

pub async fn list_store_ecash_transactions(
    db: &SqlitePool,
    store_id: &str,
    limit: i64,
) -> AppResult<EcashTransactionsListResponse> {
    let rows = repo::list_ecash_transactions(db, store_id, limit).await?;
    Ok(EcashTransactionsListResponse {
        transactions: rows
            .into_iter()
            .map(EcashTransactionResponse::from)
            .collect(),
    })
}
