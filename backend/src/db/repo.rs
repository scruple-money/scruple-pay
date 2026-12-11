use chrono::{DateTime, Duration, SecondsFormat, Utc};
use sqlx::{QueryBuilder, Sqlite, SqlitePool};
use uuid::Uuid;

use crate::db::models::*;
use crate::error::{AppError, AppResult};
use crate::types::{format_payment_uri, WalletMode};

pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn format_rfc3339(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn parse_rfc3339(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

// ============================================================================
// Users
// ============================================================================

pub async fn count_users(pool: &SqlitePool) -> AppResult<i64> {
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(pool)
        .await?;
    Ok(count.0)
}

pub async fn count_active_admins(pool: &SqlitePool) -> AppResult<i64> {
    let count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM users WHERE role = 'admin' AND is_active = 1")
            .fetch_one(pool)
            .await?;
    Ok(count.0)
}

pub async fn get_user_by_id(pool: &SqlitePool, id: &str) -> AppResult<Option<UserRow>> {
    let row = sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn get_user_by_email(pool: &SqlitePool, email: &str) -> AppResult<Option<UserRow>> {
    let row = sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE email = ? COLLATE NOCASE")
        .bind(email.trim())
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn list_users(pool: &SqlitePool) -> AppResult<Vec<UserRow>> {
    let rows = sqlx::query_as::<_, UserRow>("SELECT * FROM users ORDER BY created_at ASC")
        .fetch_all(pool)
        .await?;
    Ok(rows)
}

pub async fn create_user(
    pool: &SqlitePool,
    email: &str,
    name: &str,
    password_hash: &str,
    role: &str,
) -> AppResult<UserRow> {
    let id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    let email_norm = email.trim().to_ascii_lowercase();
    let name_trimmed = name.trim();

    let res = sqlx::query(
        "INSERT INTO users (id, email, name, password_hash, role, is_active, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&id)
    .bind(&email_norm)
    .bind(name_trimmed)
    .bind(password_hash)
    .bind(role)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await;

    if let Err(err) = res {
        if is_unique_violation(&err) {
            return Err(AppError::conflict(
                "EMAIL_ALREADY_EXISTS",
                "A user with this email already exists",
            ));
        }
        return Err(err.into());
    }

    get_user_by_id(pool, &id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("created user missing")))
}

pub async fn update_user(
    pool: &SqlitePool,
    user_id: &str,
    name: Option<&str>,
    role: Option<&str>,
    is_active: Option<bool>,
    password_hash: Option<&str>,
) -> AppResult<UserRow> {
    let existing = get_user_by_id(pool, user_id)
        .await?
        .ok_or_else(|| AppError::not_found("USER_NOT_FOUND", "User not found"))?;

    let new_name = name.map(|s| s.trim().to_string()).unwrap_or(existing.name);
    let new_role = role.map(ToOwned::to_owned).unwrap_or(existing.role);
    let new_active = is_active.map(i64::from).unwrap_or(existing.is_active);
    let new_pw = password_hash
        .map(ToOwned::to_owned)
        .unwrap_or(existing.password_hash);
    let now = now_rfc3339();

    sqlx::query(
        "UPDATE users SET name = ?, role = ?, is_active = ?, password_hash = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&new_name)
    .bind(&new_role)
    .bind(new_active)
    .bind(&new_pw)
    .bind(&now)
    .bind(user_id)
    .execute(pool)
    .await?;

    if new_active == 0 {
        delete_sessions_for_user(pool, user_id).await?;
    }

    get_user_by_id(pool, user_id)
        .await?
        .ok_or_else(|| AppError::not_found("USER_NOT_FOUND", "User not found"))
}

pub async fn delete_user(pool: &SqlitePool, user_id: &str) -> AppResult<bool> {
    let res = sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

// ============================================================================
// Sessions
// ============================================================================

pub async fn create_session(
    pool: &SqlitePool,
    token_hash: &str,
    user_id: &str,
    csrf_token: &str,
    expires_at: &str,
    ip_address: Option<&str>,
    user_agent: Option<&str>,
) -> AppResult<SessionRow> {
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, csrf_token, expires_at, ip_address, user_agent, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(token_hash)
    .bind(user_id)
    .bind(csrf_token)
    .bind(expires_at)
    .bind(ip_address)
    .bind(user_agent)
    .bind(&now)
    .execute(pool)
    .await?;

    Ok(SessionRow {
        token_hash: token_hash.to_string(),
        user_id: user_id.to_string(),
        csrf_token: csrf_token.to_string(),
        expires_at: expires_at.to_string(),
        ip_address: ip_address.map(ToOwned::to_owned),
        user_agent: user_agent.map(ToOwned::to_owned),
        created_at: now,
    })
}

pub async fn get_valid_session_with_user(
    pool: &SqlitePool,
    token_hash: &str,
) -> AppResult<Option<(SessionRow, UserRow)>> {
    let session = sqlx::query_as::<_, SessionRow>("SELECT * FROM sessions WHERE token_hash = ?")
        .bind(token_hash)
        .fetch_optional(pool)
        .await?;

    let Some(session) = session else {
        return Ok(None);
    };

    if let Some(exp) = parse_rfc3339(&session.expires_at) {
        if Utc::now() >= exp {
            let _ = delete_session(pool, token_hash).await;
            return Ok(None);
        }
    } else {
        return Ok(None);
    }

    let user = get_user_by_id(pool, &session.user_id).await?;
    match user {
        Some(u) if u.is_active != 0 => Ok(Some((session, u))),
        _ => Ok(None),
    }
}

pub async fn delete_session(pool: &SqlitePool, token_hash: &str) -> AppResult<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(token_hash)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn delete_sessions_for_user(pool: &SqlitePool, user_id: &str) -> AppResult<()> {
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn cleanup_expired_sessions(pool: &SqlitePool) -> AppResult<u64> {
    let now = now_rfc3339();
    let res = sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
        .bind(&now)
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

// ============================================================================
// Node Settings
// ============================================================================

pub async fn get_node_settings(pool: &SqlitePool) -> AppResult<Option<NodeSettingsRow>> {
    let row = sqlx::query_as::<_, NodeSettingsRow>("SELECT * FROM node_settings WHERE id = 1")
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn upsert_node_settings(
    pool: &SqlitePool,
    mode: &str,
    rpc_url: &str,
    cookie_path: Option<&str>,
    rpc_token_encrypted: Option<&str>,
    network: &str,
) -> AppResult<NodeSettingsRow> {
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO node_settings (id, mode, rpc_url, cookie_path, rpc_token_encrypted, network, updated_at)
         VALUES (1, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(id) DO UPDATE SET
            mode = excluded.mode,
            rpc_url = excluded.rpc_url,
            cookie_path = excluded.cookie_path,
            rpc_token_encrypted = excluded.rpc_token_encrypted,
            network = excluded.network,
            updated_at = excluded.updated_at",
    )
    .bind(mode)
    .bind(rpc_url)
    .bind(cookie_path)
    .bind(rpc_token_encrypted)
    .bind(network)
    .bind(&now)
    .execute(pool)
    .await?;

    get_node_settings(pool).await?.ok_or_else(|| {
        AppError::Internal(anyhow::anyhow!("node_settings row missing after upsert"))
    })
}

// ============================================================================
// Stores & Store Members
// ============================================================================

pub struct CreateStoreParams {
    pub name: String,
    pub slug: String,
    pub brand_color: String,
    pub default_expiry_secs: i64,
    pub required_confirmations: i64,
    pub underpayment_tolerance_grains: i64,
    pub logo_url: Option<String>,
    pub default_redirect_url: Option<String>,
    pub default_payment_method: String,
    pub ecash_enabled: bool,
    pub onchain_enabled: bool,
}

/// Atomically verify zero users exist and bootstrap the first global admin, initial store,
/// and owner membership inside a single `BEGIN IMMEDIATE` SQLite transaction.
pub async fn bootstrap_initial_admin_and_store(
    pool: &SqlitePool,
    email: &str,
    name: &str,
    password_hash: &str,
    store_params: CreateStoreParams,
) -> AppResult<(UserRow, StoreRow)> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let existing: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&mut *tx)
        .await?;
    if existing.0 > 0 {
        return Err(AppError::forbidden(
            "ALREADY_INITIALIZED",
            "Initial setup has already been completed",
        ));
    }

    let user_id = Uuid::new_v4().to_string();
    let store_id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    let email_norm = email.trim().to_ascii_lowercase();
    let name_trimmed = name.trim();

    sqlx::query(
        "INSERT INTO users (id, email, name, password_hash, role, is_active, created_at, updated_at)
         VALUES (?, ?, ?, ?, 'admin', 1, ?, ?)",
    )
    .bind(&user_id)
    .bind(&email_norm)
    .bind(name_trimmed)
    .bind(password_hash)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO stores (
            id, name, slug, wallet_mode, low_pool_threshold, default_expiry_secs,
            required_confirmations, underpayment_tolerance_grains, brand_color,
            logo_url, default_redirect_url, default_payment_method, ecash_enabled,
            onchain_enabled, created_at, updated_at
         ) VALUES (?, ?, ?, 'address_pool', 20, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&store_id)
    .bind(store_params.name.trim())
    .bind(store_params.slug.trim())
    .bind(store_params.default_expiry_secs)
    .bind(store_params.required_confirmations)
    .bind(store_params.underpayment_tolerance_grains)
    .bind(store_params.brand_color.trim())
    .bind(store_params.logo_url.as_deref())
    .bind(store_params.default_redirect_url.as_deref())
    .bind(&store_params.default_payment_method)
    .bind(i64::from(store_params.ecash_enabled))
    .bind(i64::from(store_params.onchain_enabled))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO store_members (store_id, user_id, role, created_at) VALUES (?, ?, 'owner', ?)",
    )
    .bind(&store_id)
    .bind(&user_id)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let user = sqlx::query_as::<_, UserRow>("SELECT * FROM users WHERE id = ?")
        .bind(&user_id)
        .fetch_one(&mut *tx)
        .await?;
    let store = sqlx::query_as::<_, StoreRow>("SELECT * FROM stores WHERE id = ?")
        .bind(&store_id)
        .fetch_one(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok((user, store))
}

pub async fn create_store_with_owner(
    pool: &SqlitePool,
    owner_user_id: &str,
    params: CreateStoreParams,
) -> AppResult<StoreRow> {
    let store_id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let res = sqlx::query(
        "INSERT INTO stores (
            id, name, slug, wallet_mode, low_pool_threshold, default_expiry_secs,
            required_confirmations, underpayment_tolerance_grains, brand_color,
            logo_url, default_redirect_url, default_payment_method, ecash_enabled,
            onchain_enabled, created_at, updated_at
         ) VALUES (?, ?, ?, 'address_pool', 20, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&store_id)
    .bind(params.name.trim())
    .bind(params.slug.trim())
    .bind(params.default_expiry_secs)
    .bind(params.required_confirmations)
    .bind(params.underpayment_tolerance_grains)
    .bind(params.brand_color.trim())
    .bind(params.logo_url.as_deref())
    .bind(params.default_redirect_url.as_deref())
    .bind(&params.default_payment_method)
    .bind(i64::from(params.ecash_enabled))
    .bind(i64::from(params.onchain_enabled))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await;

    if let Err(err) = res {
        if is_unique_violation(&err) {
            return Err(AppError::conflict(
                "STORE_SLUG_EXISTS",
                "A store with this slug already exists",
            ));
        }
        return Err(err.into());
    }

    sqlx::query(
        "INSERT INTO store_members (store_id, user_id, role, created_at) VALUES (?, ?, 'owner', ?)",
    )
    .bind(&store_id)
    .bind(owner_user_id)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    get_store_by_id(pool, &store_id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("created store missing")))
}

pub async fn get_store_by_id(pool: &SqlitePool, store_id: &str) -> AppResult<Option<StoreRow>> {
    let row = sqlx::query_as::<_, StoreRow>("SELECT * FROM stores WHERE id = ?")
        .bind(store_id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn list_stores_for_user(
    pool: &SqlitePool,
    user_id: &str,
    is_global_admin: bool,
) -> AppResult<Vec<StoreRow>> {
    if is_global_admin {
        let rows = sqlx::query_as::<_, StoreRow>("SELECT * FROM stores ORDER BY created_at ASC")
            .fetch_all(pool)
            .await?;
        Ok(rows)
    } else {
        let rows = sqlx::query_as::<_, StoreRow>(
            "SELECT s.* FROM stores s
             INNER JOIN store_members m ON m.store_id = s.id
             WHERE m.user_id = ?
             ORDER BY s.created_at ASC",
        )
        .bind(user_id)
        .fetch_all(pool)
        .await?;
        Ok(rows)
    }
}

pub struct UpdateStoreParams {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub low_pool_threshold: Option<i64>,
    pub default_expiry_secs: Option<i64>,
    pub required_confirmations: Option<i64>,
    pub underpayment_tolerance_grains: Option<i64>,
    pub brand_color: Option<String>,
    pub logo_url: Option<Option<String>>,
    pub default_redirect_url: Option<Option<String>>,
    pub default_payment_method: Option<String>,
    pub ecash_enabled: Option<bool>,
    pub onchain_enabled: Option<bool>,
}

pub async fn update_store(
    pool: &SqlitePool,
    store_id: &str,
    params: UpdateStoreParams,
) -> AppResult<StoreRow> {
    let existing = get_store_by_id(pool, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;

    let name = params
        .name
        .map(|s| s.trim().to_string())
        .unwrap_or(existing.name);
    let slug = params
        .slug
        .map(|s| s.trim().to_string())
        .unwrap_or(existing.slug);
    let low_pool_threshold = params
        .low_pool_threshold
        .unwrap_or(existing.low_pool_threshold);
    let default_expiry_secs = params
        .default_expiry_secs
        .unwrap_or(existing.default_expiry_secs);
    let required_confirmations = params
        .required_confirmations
        .unwrap_or(existing.required_confirmations);
    let underpayment_tolerance_grains = params
        .underpayment_tolerance_grains
        .unwrap_or(existing.underpayment_tolerance_grains);
    let brand_color = params
        .brand_color
        .map(|s| s.trim().to_string())
        .unwrap_or(existing.brand_color);
    let logo_url = params.logo_url.unwrap_or(existing.logo_url);
    let default_redirect_url = params
        .default_redirect_url
        .unwrap_or(existing.default_redirect_url);
    let default_payment_method = params
        .default_payment_method
        .unwrap_or(existing.default_payment_method);
    let ecash_enabled = params
        .ecash_enabled
        .map(i64::from)
        .unwrap_or(existing.ecash_enabled);
    let onchain_enabled = params
        .onchain_enabled
        .map(i64::from)
        .unwrap_or(existing.onchain_enabled);
    let now = now_rfc3339();

    let res = sqlx::query(
        "UPDATE stores SET
            name = ?, slug = ?, low_pool_threshold = ?, default_expiry_secs = ?,
            required_confirmations = ?, underpayment_tolerance_grains = ?,
            brand_color = ?, logo_url = ?, default_redirect_url = ?,
            default_payment_method = ?, ecash_enabled = ?, onchain_enabled = ?,
            updated_at = ?
         WHERE id = ?",
    )
    .bind(&name)
    .bind(&slug)
    .bind(low_pool_threshold)
    .bind(default_expiry_secs)
    .bind(required_confirmations)
    .bind(underpayment_tolerance_grains)
    .bind(&brand_color)
    .bind(logo_url.as_deref())
    .bind(default_redirect_url.as_deref())
    .bind(&default_payment_method)
    .bind(ecash_enabled)
    .bind(onchain_enabled)
    .bind(&now)
    .bind(store_id)
    .execute(pool)
    .await;

    if let Err(err) = res {
        if is_unique_violation(&err) {
            return Err(AppError::conflict(
                "STORE_SLUG_EXISTS",
                "A store with this slug already exists",
            ));
        }
        return Err(err.into());
    }

    get_store_by_id(pool, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))
}

pub async fn update_store_wallet(
    pool: &SqlitePool,
    store_id: &str,
    wallet_mode: WalletMode,
    static_address: Option<&str>,
    static_addr_hash: Option<&str>,
    static_addr_version: Option<i64>,
    low_pool_threshold: Option<i64>,
) -> AppResult<StoreRow> {
    let existing = get_store_by_id(pool, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let threshold = low_pool_threshold.unwrap_or(existing.low_pool_threshold);
    let now = now_rfc3339();

    sqlx::query(
        "UPDATE stores SET
            wallet_mode = ?, static_address = ?, static_addr_hash = ?,
            static_addr_version = ?, low_pool_threshold = ?, updated_at = ?
         WHERE id = ?",
    )
    .bind(wallet_mode.as_str())
    .bind(static_address)
    .bind(static_addr_hash)
    .bind(static_addr_version)
    .bind(threshold)
    .bind(&now)
    .bind(store_id)
    .execute(pool)
    .await?;

    get_store_by_id(pool, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))
}

pub async fn delete_store(pool: &SqlitePool, store_id: &str) -> AppResult<bool> {
    let res = sqlx::query("DELETE FROM stores WHERE id = ?")
        .bind(store_id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn get_store_member(
    pool: &SqlitePool,
    store_id: &str,
    user_id: &str,
) -> AppResult<Option<StoreMemberRow>> {
    let row = sqlx::query_as::<_, StoreMemberRow>(
        "SELECT * FROM store_members WHERE store_id = ? AND user_id = ?",
    )
    .bind(store_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn list_store_members(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<Vec<StoreMemberWithUserRow>> {
    let rows = sqlx::query_as::<_, StoreMemberWithUserRow>(
        "SELECT m.store_id, m.user_id, u.email, u.name, u.role AS user_role, m.role, m.created_at
         FROM store_members m
         INNER JOIN users u ON u.id = m.user_id
         WHERE m.store_id = ?
         ORDER BY m.created_at ASC",
    )
    .bind(store_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn upsert_store_member(
    pool: &SqlitePool,
    store_id: &str,
    user_id: &str,
    role: &str,
) -> AppResult<()> {
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO store_members (store_id, user_id, role, created_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(store_id, user_id) DO UPDATE SET role = excluded.role",
    )
    .bind(store_id)
    .bind(user_id)
    .bind(role)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn remove_store_member(
    pool: &SqlitePool,
    store_id: &str,
    user_id: &str,
) -> AppResult<bool> {
    let res = sqlx::query("DELETE FROM store_members WHERE store_id = ? AND user_id = ?")
        .bind(store_id)
        .bind(user_id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

// ============================================================================
// Address Pool (store_addresses)
// ============================================================================

pub async fn get_address_pool_counts(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<AddressPoolCounts> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT status, COUNT(*) FROM store_addresses WHERE store_id = ? GROUP BY status",
    )
    .bind(store_id)
    .fetch_all(pool)
    .await?;

    let mut counts = AddressPoolCounts::default();
    for (status, cnt) in rows {
        match status.as_str() {
            "available" => counts.available = cnt,
            "assigned" => counts.assigned = cnt,
            "retired" => counts.retired = cnt,
            _ => {}
        }
    }
    Ok(counts)
}

pub async fn list_store_addresses(
    pool: &SqlitePool,
    store_id: &str,
    limit: i64,
) -> AppResult<Vec<StoreAddressRow>> {
    let rows = sqlx::query_as::<_, StoreAddressRow>(
        "SELECT * FROM store_addresses WHERE store_id = ? ORDER BY created_at DESC LIMIT ?",
    )
    .bind(store_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn list_all_store_addr_hashes(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<Vec<String>> {
    let rows: Vec<(String,)> =
        sqlx::query_as("SELECT addr_hash FROM store_addresses WHERE store_id = ?")
            .bind(store_id)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(h,)| h).collect())
}

pub struct NewPoolAddress {
    pub address: String,
    pub addr_hash: String,
    pub addr_version: i64,
    pub label: Option<String>,
}

/// Insert candidate pool addresses ignoring existing `(store_id, addr_hash)` duplicates.
/// Returns `(imported_count, duplicate_count)`.
pub async fn bulk_insert_store_addresses(
    pool: &SqlitePool,
    store_id: &str,
    items: &[NewPoolAddress],
) -> AppResult<(usize, usize)> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut imported = 0usize;
    let mut duplicates = 0usize;
    let now = now_rfc3339();

    for item in items {
        let id = Uuid::new_v4().to_string();
        let res = sqlx::query(
            "INSERT OR IGNORE INTO store_addresses (
                id, store_id, address, addr_hash, addr_version, label, status, created_at
             ) VALUES (?, ?, ?, ?, ?, ?, 'available', ?)",
        )
        .bind(&id)
        .bind(store_id)
        .bind(&item.address)
        .bind(&item.addr_hash)
        .bind(item.addr_version)
        .bind(item.label.as_deref())
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        if res.rows_affected() > 0 {
            imported += 1;
        } else {
            duplicates += 1;
        }
    }

    tx.commit().await?;
    Ok((imported, duplicates))
}

pub async fn retire_available_address(
    pool: &SqlitePool,
    store_id: &str,
    address_id: &str,
) -> AppResult<bool> {
    let res = sqlx::query(
        "DELETE FROM store_addresses WHERE id = ? AND store_id = ? AND status = 'available'",
    )
    .bind(address_id)
    .bind(store_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

// ============================================================================
// Invoices & Payments
// ============================================================================

pub struct NewInvoiceRequest {
    pub id: String,
    pub store_id: String,
    pub order_id: Option<String>,
    pub description: Option<String>,
    pub amount_grains: u64,
    pub required_confirmations: i64,
    pub metadata_json: String,
    pub redirect_url: Option<String>,
    pub expires_at: String,
    pub default_payment_method: String,
    pub ecash_enabled: bool,
    pub onchain_enabled: bool,
}

/// Insert an ecash-only invoice with NULL on-chain payment address fields.
pub async fn create_ecash_only_invoice_atomic(
    pool: &SqlitePool,
    req: NewInvoiceRequest,
) -> AppResult<InvoiceRow> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = now_rfc3339();

    let _store = sqlx::query_as::<_, StoreRow>("SELECT * FROM stores WHERE id = ?")
        .bind(&req.store_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;

    sqlx::query(
        "INSERT INTO invoices (
            id, store_id, order_id, description, amount_grains, received_grains,
            confirmed_grains, payment_address, payment_addr_hash, payment_addr_version,
            payment_uri, required_confirmations, status, status_reason,
            double_spend_detected, metadata_json, redirect_url, expires_at,
            paid_at, settled_at, default_payment_method, ecash_enabled,
            onchain_enabled, paid_method, created_at, updated_at
         ) VALUES (
            ?, ?, ?, ?, ?, 0, 0, NULL, NULL, NULL, NULL, ?, 'new', NULL, 0, ?, ?, ?,
            NULL, NULL, ?, ?, ?, NULL, ?, ?
         )",
    )
    .bind(&req.id)
    .bind(&req.store_id)
    .bind(req.order_id.as_deref())
    .bind(req.description.as_deref())
    .bind(req.amount_grains as i64)
    .bind(req.required_confirmations)
    .bind(&req.metadata_json)
    .bind(req.redirect_url.as_deref())
    .bind(&req.expires_at)
    .bind(&req.default_payment_method)
    .bind(i64::from(req.ecash_enabled))
    .bind(i64::from(req.onchain_enabled))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let row = sqlx::query_as::<_, InvoiceRow>("SELECT * FROM invoices WHERE id = ?")
        .bind(&req.id)
        .fetch_one(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(row)
}

/// Atomically allocate an address (from pool or static_address with conflict detection)
/// and insert the invoice inside a single SQLite transaction.
pub async fn create_invoice_atomic(
    pool: &SqlitePool,
    req: NewInvoiceRequest,
) -> AppResult<InvoiceRow> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = now_rfc3339();

    let store = sqlx::query_as::<_, StoreRow>("SELECT * FROM stores WHERE id = ?")
        .bind(&req.store_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;

    let wallet_mode: WalletMode = store.wallet_mode.parse().unwrap_or(WalletMode::AddressPool);

    let (payment_address, payment_addr_hash, payment_addr_version) = match wallet_mode {
        WalletMode::AddressPool => {
            let claimed = sqlx::query_as::<_, StoreAddressRow>(
                "UPDATE store_addresses
                 SET status = 'assigned', assigned_invoice_id = ?
                 WHERE id = (
                    SELECT id FROM store_addresses
                    WHERE store_id = ? AND status = 'available'
                    ORDER BY created_at ASC, rowid ASC
                    LIMIT 1
                 )
                 RETURNING *",
            )
            .bind(&req.id)
            .bind(&req.store_id)
            .fetch_optional(&mut *tx)
            .await?;

            let Some(addr_row) = claimed else {
                return Err(AppError::conflict(
                    "ADDRESS_POOL_EXHAUSTED",
                    "No unused receiving addresses remain in this store's watch-only address pool",
                ));
            };

            (addr_row.address, addr_row.addr_hash, addr_row.addr_version)
        }
        WalletMode::StaticAddress => {
            let (Some(addr), Some(hash), Some(ver)) = (
                store.static_address.clone(),
                store.static_addr_hash.clone(),
                store.static_addr_version,
            ) else {
                return Err(AppError::bad_request(
                    "WALLET_NOT_CONFIGURED",
                    "Store is in static_address mode but no static address is configured",
                ));
            };

            let conflict: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM invoices
                 WHERE store_id = ?
                   AND payment_addr_hash = ?
                   AND amount_grains = ?
                   AND status IN ('new', 'processing')",
            )
            .bind(&req.store_id)
            .bind(&hash)
            .bind(req.amount_grains as i64)
            .fetch_one(&mut *tx)
            .await?;

            if conflict.0 > 0 {
                return Err(AppError::conflict(
                    "STATIC_ADDRESS_AMOUNT_CONFLICT",
                    "An active invoice with this exact amount already exists on the store's static address; use a unique amount or switch to address_pool mode",
                ));
            }

            (addr, hash, ver)
        }
        WalletMode::HotWallet => {
            return Err(AppError::bad_request(
                "HOT_WALLET_NOT_INITIALIZED",
                "Hot wallet invoices must be allocated through the hot wallet service",
            ));
        }
    };

    let payment_uri = format_payment_uri(&payment_address, req.amount_grains);

    sqlx::query(
        "INSERT INTO invoices (
            id, store_id, order_id, description, amount_grains, received_grains,
            confirmed_grains, payment_address, payment_addr_hash, payment_addr_version,
            payment_uri, required_confirmations, status, status_reason,
            double_spend_detected, metadata_json, redirect_url, expires_at,
            paid_at, settled_at, default_payment_method, ecash_enabled,
            onchain_enabled, paid_method, created_at, updated_at
         ) VALUES (
            ?, ?, ?, ?, ?, 0, 0, ?, ?, ?, ?, ?, 'new', NULL, 0, ?, ?, ?,
            NULL, NULL, ?, ?, ?, NULL, ?, ?
         )",
    )
    .bind(&req.id)
    .bind(&req.store_id)
    .bind(req.order_id.as_deref())
    .bind(req.description.as_deref())
    .bind(req.amount_grains as i64)
    .bind(&payment_address)
    .bind(&payment_addr_hash)
    .bind(payment_addr_version)
    .bind(&payment_uri)
    .bind(req.required_confirmations)
    .bind(&req.metadata_json)
    .bind(req.redirect_url.as_deref())
    .bind(&req.expires_at)
    .bind(&req.default_payment_method)
    .bind(i64::from(req.ecash_enabled))
    .bind(i64::from(req.onchain_enabled))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let row = sqlx::query_as::<_, InvoiceRow>("SELECT * FROM invoices WHERE id = ?")
        .bind(&req.id)
        .fetch_one(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(row)
}

pub async fn get_invoice_by_id(
    pool: &SqlitePool,
    invoice_id: &str,
) -> AppResult<Option<InvoiceRow>> {
    let row = sqlx::query_as::<_, InvoiceRow>("SELECT * FROM invoices WHERE id = ?")
        .bind(invoice_id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn get_invoice_for_store(
    pool: &SqlitePool,
    store_id: &str,
    invoice_id: &str,
) -> AppResult<Option<InvoiceRow>> {
    let row =
        sqlx::query_as::<_, InvoiceRow>("SELECT * FROM invoices WHERE id = ? AND store_id = ?")
            .bind(invoice_id)
            .bind(store_id)
            .fetch_optional(pool)
            .await?;
    Ok(row)
}

pub async fn list_invoices_for_store(
    pool: &SqlitePool,
    store_id: &str,
    status: Option<&str>,
    order_id: Option<&str>,
    limit: i64,
    offset: i64,
) -> AppResult<(Vec<InvoiceRow>, i64)> {
    let mut count_qb =
        QueryBuilder::<Sqlite>::new("SELECT COUNT(*) FROM invoices WHERE store_id = ");
    count_qb.push_bind(store_id);
    if let Some(st) = status {
        count_qb.push(" AND status = ");
        count_qb.push_bind(st);
    }
    if let Some(oid) = order_id {
        count_qb.push(" AND order_id = ");
        count_qb.push_bind(oid);
    }
    let total: (i64,) = count_qb.build_query_as().fetch_one(pool).await?;

    let mut qb = QueryBuilder::<Sqlite>::new("SELECT * FROM invoices WHERE store_id = ");
    qb.push_bind(store_id);
    if let Some(st) = status {
        qb.push(" AND status = ");
        qb.push_bind(st);
    }
    if let Some(oid) = order_id {
        qb.push(" AND order_id = ");
        qb.push_bind(oid);
    }
    qb.push(" ORDER BY created_at DESC LIMIT ");
    qb.push_bind(limit);
    qb.push(" OFFSET ");
    qb.push_bind(offset);

    let items: Vec<InvoiceRow> = qb.build_query_as().fetch_all(pool).await?;
    Ok((items, total.0))
}

/// List all invoices that require chain/expiry monitoring:
/// - `new` or `processing`
/// - `expired` whose `expires_at` is within the last 15 minutes (late-payment grace window).
pub async fn list_watchable_invoices(pool: &SqlitePool) -> AppResult<Vec<InvoiceRow>> {
    let grace_cutoff = format_rfc3339(Utc::now() - Duration::minutes(15));
    let rows = sqlx::query_as::<_, InvoiceRow>(
        "SELECT * FROM invoices
         WHERE status IN ('new', 'processing')
            OR (status = 'expired' AND expires_at >= ?)
         ORDER BY created_at ASC",
    )
    .bind(&grace_cutoff)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub struct InvoiceStateUpdate<'a> {
    pub received_grains: i64,
    pub confirmed_grains: i64,
    pub status: &'a str,
    pub status_reason: Option<&'a str>,
    pub double_spend_detected: bool,
    pub paid_at: Option<&'a str>,
    pub settled_at: Option<&'a str>,
    pub paid_method: Option<&'a str>,
}

/// Update non-settled invoice state atomically. Returns `Ok(None)` if the invoice
/// was concurrently settled (preventing watcher/invalidation TOCTOU clobbering).
pub async fn update_invoice_state(
    pool: &SqlitePool,
    invoice_id: &str,
    upd: InvoiceStateUpdate<'_>,
) -> AppResult<Option<InvoiceRow>> {
    let now = now_rfc3339();
    let res = sqlx::query(
        "UPDATE invoices SET
            received_grains = ?,
            confirmed_grains = ?,
            status = ?,
            status_reason = ?,
            double_spend_detected = ?,
            paid_at = ?,
            settled_at = ?,
            paid_method = COALESCE(?, paid_method),
            updated_at = ?
         WHERE id = ? AND status != 'settled'",
    )
    .bind(upd.received_grains)
    .bind(upd.confirmed_grains)
    .bind(upd.status)
    .bind(upd.status_reason)
    .bind(i64::from(upd.double_spend_detected))
    .bind(upd.paid_at)
    .bind(upd.settled_at)
    .bind(upd.paid_method)
    .bind(&now)
    .bind(invoice_id)
    .execute(pool)
    .await?;

    if res.rows_affected() == 0 {
        return Ok(None);
    }

    let row = get_invoice_by_id(pool, invoice_id)
        .await?
        .ok_or_else(|| AppError::not_found("INVOICE_NOT_FOUND", "Invoice not found"))?;
    Ok(Some(row))
}

pub async fn list_invoice_payments(
    pool: &SqlitePool,
    invoice_id: &str,
) -> AppResult<Vec<InvoicePaymentRow>> {
    let rows = sqlx::query_as::<_, InvoicePaymentRow>(
        "SELECT * FROM invoice_payments WHERE invoice_id = ? ORDER BY first_seen_at ASC",
    )
    .bind(invoice_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Return all `(txid, out_index, invoice_id)` already attributed to any invoice on `addr_hash`.
pub async fn list_bound_outputs_for_addr_hash(
    pool: &SqlitePool,
    addr_hash: &str,
) -> AppResult<Vec<(String, i64, String)>> {
    let rows = sqlx::query_as::<_, (String, i64, String)>(
        "SELECT p.txid, p.out_index, p.invoice_id
         FROM invoice_payments p
         INNER JOIN invoices i ON i.id = p.invoice_id
         WHERE i.payment_addr_hash = ?",
    )
    .bind(addr_hash)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

#[allow(clippy::too_many_arguments)]
pub async fn upsert_invoice_payment(
    pool: &SqlitePool,
    invoice_id: &str,
    txid: &str,
    out_index: i64,
    amount_grains: i64,
    confirmations: i64,
    block_height: Option<i64>,
    double_spend_detected: bool,
) -> AppResult<()> {
    let id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    let confirmed_at = if confirmations > 0 {
        Some(now.clone())
    } else {
        None
    };

    sqlx::query(
        "INSERT INTO invoice_payments (
            id, invoice_id, txid, out_index, amount_grains, confirmations,
            block_height, double_spend_detected, first_seen_at, confirmed_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(invoice_id, txid, out_index) DO UPDATE SET
            amount_grains = excluded.amount_grains,
            confirmations = excluded.confirmations,
            block_height = excluded.block_height,
            double_spend_detected = MAX(invoice_payments.double_spend_detected, excluded.double_spend_detected),
            confirmed_at = CASE
                WHEN excluded.confirmations > 0 THEN COALESCE(invoice_payments.confirmed_at, excluded.confirmed_at)
                ELSE NULL
            END,
            updated_at = excluded.updated_at",
    )
    .bind(&id)
    .bind(invoice_id)
    .bind(txid)
    .bind(out_index)
    .bind(amount_grains)
    .bind(confirmations)
    .bind(block_height)
    .bind(i64::from(double_spend_detected))
    .bind(&now)
    .bind(confirmed_at.as_deref())
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_invoice_payment(
    pool: &SqlitePool,
    invoice_id: &str,
    txid: &str,
    out_index: i64,
) -> AppResult<()> {
    sqlx::query(
        "DELETE FROM invoice_payments
         WHERE invoice_id = ? AND txid = ? AND out_index = ?",
    )
    .bind(invoice_id)
    .bind(txid)
    .bind(out_index)
    .execute(pool)
    .await?;
    Ok(())
}

#[derive(Debug, Default)]
pub struct InvoiceStatsAgg {
    pub total_settled_grains: i64,
    pub settled_ecash_grains: i64,
    pub settled_onchain_grains: i64,
    pub settled_ecash_count: i64,
    pub settled_onchain_count: i64,
    pub count_new: i64,
    pub count_processing: i64,
    pub count_settled: i64,
    pub count_expired: i64,
    pub count_invalid: i64,
}

pub async fn get_store_invoice_stats(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<InvoiceStatsAgg> {
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT status, COUNT(*), COALESCE(SUM(received_grains), 0)
         FROM invoices WHERE store_id = ? GROUP BY status",
    )
    .bind(store_id)
    .fetch_all(pool)
    .await?;

    let mut stats = InvoiceStatsAgg::default();
    for (status, count, sum_received) in rows {
        match status.as_str() {
            "new" => stats.count_new = count,
            "processing" => stats.count_processing = count,
            "settled" => {
                stats.count_settled = count;
                stats.total_settled_grains = sum_received;
            }
            "expired" => stats.count_expired = count,
            "invalid" => stats.count_invalid = count,
            _ => {}
        }
    }

    let method_rows: Vec<(Option<String>, i64, i64)> = sqlx::query_as(
        "SELECT paid_method, COUNT(*), COALESCE(SUM(received_grains), 0)
         FROM invoices WHERE store_id = ? AND status = 'settled' GROUP BY paid_method",
    )
    .bind(store_id)
    .fetch_all(pool)
    .await?;

    for (method, count, sum_received) in method_rows {
        match method.as_deref() {
            Some("ecash") => {
                stats.settled_ecash_count += count;
                stats.settled_ecash_grains += sum_received;
            }
            _ => {
                stats.settled_onchain_count += count;
                stats.settled_onchain_grains += sum_received;
            }
        }
    }

    Ok(stats)
}

// ============================================================================
// API Keys
// ============================================================================

pub async fn create_api_key(
    pool: &SqlitePool,
    store_id: &str,
    created_by_user_id: &str,
    label: &str,
    key_prefix: &str,
    key_hash: &str,
    scopes_json: &str,
) -> AppResult<ApiKeyRow> {
    let id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO api_keys (
            id, store_id, created_by_user_id, label, key_prefix, key_hash, scopes_json, created_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(store_id)
    .bind(created_by_user_id)
    .bind(label.trim())
    .bind(key_prefix)
    .bind(key_hash)
    .bind(scopes_json)
    .bind(&now)
    .execute(pool)
    .await?;

    let row = sqlx::query_as::<_, ApiKeyRow>("SELECT * FROM api_keys WHERE id = ?")
        .bind(&id)
        .fetch_one(pool)
        .await?;
    Ok(row)
}

pub async fn list_api_keys_for_store(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<Vec<ApiKeyRow>> {
    let rows = sqlx::query_as::<_, ApiKeyRow>(
        "SELECT * FROM api_keys WHERE store_id = ? ORDER BY created_at DESC",
    )
    .bind(store_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_active_api_key_by_hash(
    pool: &SqlitePool,
    key_hash: &str,
) -> AppResult<Option<ApiKeyRow>> {
    let row = sqlx::query_as::<_, ApiKeyRow>(
        "SELECT * FROM api_keys WHERE key_hash = ? AND revoked_at IS NULL",
    )
    .bind(key_hash)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn touch_api_key_last_used(pool: &SqlitePool, key_id: &str) -> AppResult<()> {
    let now = now_rfc3339();
    sqlx::query("UPDATE api_keys SET last_used_at = ? WHERE id = ?")
        .bind(&now)
        .bind(key_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn revoke_api_key(pool: &SqlitePool, store_id: &str, key_id: &str) -> AppResult<bool> {
    let now = now_rfc3339();
    let res = sqlx::query(
        "UPDATE api_keys SET revoked_at = ? WHERE id = ? AND store_id = ? AND revoked_at IS NULL",
    )
    .bind(&now)
    .bind(key_id)
    .bind(store_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

// ============================================================================
// Webhooks & Deliveries
// ============================================================================

pub async fn list_webhooks_for_store(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<Vec<WebhookRow>> {
    let rows = sqlx::query_as::<_, WebhookRow>(
        "SELECT * FROM webhooks WHERE store_id = ? ORDER BY created_at DESC",
    )
    .bind(store_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_webhook_for_store(
    pool: &SqlitePool,
    store_id: &str,
    webhook_id: &str,
) -> AppResult<Option<WebhookRow>> {
    let row =
        sqlx::query_as::<_, WebhookRow>("SELECT * FROM webhooks WHERE id = ? AND store_id = ?")
            .bind(webhook_id)
            .bind(store_id)
            .fetch_optional(pool)
            .await?;
    Ok(row)
}

pub async fn get_webhook_by_id(
    pool: &SqlitePool,
    webhook_id: &str,
) -> AppResult<Option<WebhookRow>> {
    let row = sqlx::query_as::<_, WebhookRow>("SELECT * FROM webhooks WHERE id = ?")
        .bind(webhook_id)
        .fetch_optional(pool)
        .await?;
    Ok(row)
}

pub async fn create_webhook(
    pool: &SqlitePool,
    store_id: &str,
    url: &str,
    secret_encrypted: &str,
    events_json: &str,
    enabled: bool,
) -> AppResult<WebhookRow> {
    let id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO webhooks (id, store_id, url, secret_encrypted, events_json, enabled, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(store_id)
    .bind(url)
    .bind(secret_encrypted)
    .bind(events_json)
    .bind(i64::from(enabled))
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    get_webhook_by_id(pool, &id)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("created webhook missing")))
}

pub async fn update_webhook(
    pool: &SqlitePool,
    store_id: &str,
    webhook_id: &str,
    url: Option<&str>,
    events_json: Option<&str>,
    enabled: Option<bool>,
) -> AppResult<WebhookRow> {
    let existing = get_webhook_for_store(pool, store_id, webhook_id)
        .await?
        .ok_or_else(|| AppError::not_found("WEBHOOK_NOT_FOUND", "Webhook not found"))?;
    let new_url = url.unwrap_or(&existing.url);
    let new_events = events_json.unwrap_or(&existing.events_json);
    let new_enabled = enabled.map(i64::from).unwrap_or(existing.enabled);
    let now = now_rfc3339();

    sqlx::query(
        "UPDATE webhooks SET url = ?, events_json = ?, enabled = ?, updated_at = ?
         WHERE id = ? AND store_id = ?",
    )
    .bind(new_url)
    .bind(new_events)
    .bind(new_enabled)
    .bind(&now)
    .bind(webhook_id)
    .bind(store_id)
    .execute(pool)
    .await?;

    get_webhook_for_store(pool, store_id, webhook_id)
        .await?
        .ok_or_else(|| AppError::not_found("WEBHOOK_NOT_FOUND", "Webhook not found"))
}

pub async fn rotate_webhook_secret(
    pool: &SqlitePool,
    store_id: &str,
    webhook_id: &str,
    secret_encrypted: &str,
) -> AppResult<WebhookRow> {
    let now = now_rfc3339();
    let res = sqlx::query(
        "UPDATE webhooks SET secret_encrypted = ?, updated_at = ? WHERE id = ? AND store_id = ?",
    )
    .bind(secret_encrypted)
    .bind(&now)
    .bind(webhook_id)
    .bind(store_id)
    .execute(pool)
    .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::not_found(
            "WEBHOOK_NOT_FOUND",
            "Webhook not found",
        ));
    }

    get_webhook_for_store(pool, store_id, webhook_id)
        .await?
        .ok_or_else(|| AppError::not_found("WEBHOOK_NOT_FOUND", "Webhook not found"))
}

pub async fn delete_webhook(
    pool: &SqlitePool,
    store_id: &str,
    webhook_id: &str,
) -> AppResult<bool> {
    let res = sqlx::query("DELETE FROM webhooks WHERE id = ? AND store_id = ?")
        .bind(webhook_id)
        .bind(store_id)
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

#[allow(clippy::too_many_arguments)]
pub async fn create_webhook_delivery(
    pool: &SqlitePool,
    delivery_id: &str,
    webhook_id: &str,
    store_id: &str,
    invoice_id: Option<&str>,
    event_type: &str,
    payload_json: &str,
    max_attempts: i64,
) -> AppResult<WebhookDeliveryRow> {
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO webhook_deliveries (
            id, webhook_id, store_id, invoice_id, event_type, payload_json,
            attempt, max_attempts, status, next_retry_at, created_at
         ) VALUES (?, ?, ?, ?, ?, ?, 0, ?, 'pending', ?, ?)",
    )
    .bind(delivery_id)
    .bind(webhook_id)
    .bind(store_id)
    .bind(invoice_id)
    .bind(event_type)
    .bind(payload_json)
    .bind(max_attempts)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    let row =
        sqlx::query_as::<_, WebhookDeliveryRow>("SELECT * FROM webhook_deliveries WHERE id = ?")
            .bind(delivery_id)
            .fetch_one(pool)
            .await?;
    Ok(row)
}

pub async fn get_webhook_delivery_for_store(
    pool: &SqlitePool,
    store_id: &str,
    delivery_id: &str,
) -> AppResult<Option<WebhookDeliveryRow>> {
    let row = sqlx::query_as::<_, WebhookDeliveryRow>(
        "SELECT * FROM webhook_deliveries WHERE id = ? AND store_id = ?",
    )
    .bind(delivery_id)
    .bind(store_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn list_deliveries_for_webhook(
    pool: &SqlitePool,
    store_id: &str,
    webhook_id: &str,
    limit: i64,
) -> AppResult<Vec<WebhookDeliveryRow>> {
    let rows = sqlx::query_as::<_, WebhookDeliveryRow>(
        "SELECT * FROM webhook_deliveries
         WHERE store_id = ? AND webhook_id = ?
         ORDER BY created_at DESC LIMIT ?",
    )
    .bind(store_id)
    .bind(webhook_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn list_due_webhook_deliveries(
    pool: &SqlitePool,
    limit: i64,
) -> AppResult<Vec<WebhookDeliveryRow>> {
    let now = now_rfc3339();
    let rows = sqlx::query_as::<_, WebhookDeliveryRow>(
        "SELECT * FROM webhook_deliveries
         WHERE status IN ('pending', 'failed')
           AND (next_retry_at IS NULL OR next_retry_at <= ?)
         ORDER BY created_at ASC
         LIMIT ?",
    )
    .bind(&now)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

#[allow(clippy::too_many_arguments)]
pub async fn update_webhook_delivery_result(
    pool: &SqlitePool,
    delivery_id: &str,
    attempt: i64,
    status: &str,
    http_status: Option<i64>,
    response_body_snippet: Option<&str>,
    error_message: Option<&str>,
    next_retry_at: Option<&str>,
    completed_at: Option<&str>,
) -> AppResult<WebhookDeliveryRow> {
    sqlx::query(
        "UPDATE webhook_deliveries SET
            attempt = ?, status = ?, http_status = ?, response_body_snippet = ?,
            error_message = ?, next_retry_at = ?, completed_at = ?
         WHERE id = ?",
    )
    .bind(attempt)
    .bind(status)
    .bind(http_status)
    .bind(response_body_snippet)
    .bind(error_message)
    .bind(next_retry_at)
    .bind(completed_at)
    .bind(delivery_id)
    .execute(pool)
    .await?;

    let row =
        sqlx::query_as::<_, WebhookDeliveryRow>("SELECT * FROM webhook_deliveries WHERE id = ?")
            .bind(delivery_id)
            .fetch_one(pool)
            .await?;
    Ok(row)
}

pub async fn get_store_webhook_health(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<(i64, i64, i64, i64)> {
    let (total, enabled): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN enabled = 1 THEN 1 ELSE 0 END), 0)
         FROM webhooks WHERE store_id = ?",
    )
    .bind(store_id)
    .fetch_one(pool)
    .await?;

    let cutoff = format_rfc3339(Utc::now() - Duration::hours(24));
    let (failed_24h, dead_24h): (i64, i64) = sqlx::query_as(
        "SELECT
            COALESCE(SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN status = 'dead' THEN 1 ELSE 0 END), 0)
         FROM webhook_deliveries
         WHERE store_id = ? AND created_at >= ?",
    )
    .bind(store_id)
    .bind(&cutoff)
    .fetch_one(pool)
    .await?;

    Ok((total, enabled, failed_24h, dead_24h))
}

// ============================================================================
// Audit Logs
// ============================================================================

pub async fn insert_audit_log(
    pool: &SqlitePool,
    actor_user_id: Option<&str>,
    store_id: Option<&str>,
    action: &str,
    details_json: &str,
    ip_address: Option<&str>,
) -> AppResult<()> {
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO audit_logs (actor_user_id, store_id, action, details_json, ip_address, created_at)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(actor_user_id)
    .bind(store_id)
    .bind(action)
    .bind(details_json)
    .bind(ip_address)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

// ============================================================================
// TOTP 2FA, Recovery Codes & Auth Challenges
// ============================================================================

pub async fn set_user_totp_pending_secret(
    pool: &SqlitePool,
    user_id: &str,
    pending_secret_enc: &str,
) -> AppResult<()> {
    let now = now_rfc3339();
    let res = sqlx::query(
        "UPDATE users
         SET totp_pending_secret_enc = ?, updated_at = ?
         WHERE id = ? AND totp_enabled = 0",
    )
    .bind(pending_secret_enc)
    .bind(&now)
    .bind(user_id)
    .execute(pool)
    .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::conflict(
            "TOTP_ALREADY_ENABLED",
            "Two-factor authentication is already enabled on this account",
        ));
    }
    Ok(())
}

/// Atomically promote `totp_pending_secret_enc` -> `totp_secret_enc`, enable 2FA,
/// record `totp_last_used_step`, and persist hashed single-use recovery codes.
pub async fn enable_user_totp_atomic(
    pool: &SqlitePool,
    user_id: &str,
    matched_step: i64,
    recovery_code_hashes: &[String],
) -> AppResult<()> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let res = sqlx::query(
        "UPDATE users
         SET totp_secret_enc = totp_pending_secret_enc,
             totp_pending_secret_enc = NULL,
             totp_enabled = 1,
             totp_last_used_step = ?,
             totp_enabled_at = ?,
             updated_at = ?
         WHERE id = ? AND totp_enabled = 0 AND totp_pending_secret_enc IS NOT NULL",
    )
    .bind(matched_step)
    .bind(&now)
    .bind(&now)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::bad_request(
            "TOTP_NOT_PENDING",
            "No pending 2FA setup found; start setup first",
        ));
    }

    sqlx::query("DELETE FROM user_recovery_codes WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    for code_hash in recovery_code_hashes {
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO user_recovery_codes (id, user_id, code_hash, used_at, created_at)
             VALUES (?, ?, ?, NULL, ?)",
        )
        .bind(&id)
        .bind(user_id)
        .bind(code_hash)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(())
}

/// Atomically claim a TOTP time step strictly greater than `totp_last_used_step`.
/// Returns `Ok(true)` iff claimed (not replayed); `Ok(false)` if already used or 2FA disabled.
pub async fn claim_totp_step_atomic(
    pool: &SqlitePool,
    user_id: &str,
    matched_step: i64,
) -> AppResult<bool> {
    let now = now_rfc3339();
    let res = sqlx::query(
        "UPDATE users
         SET totp_last_used_step = ?, updated_at = ?
         WHERE id = ?
           AND totp_enabled = 1
           AND (totp_last_used_step IS NULL OR totp_last_used_step < ?)",
    )
    .bind(matched_step)
    .bind(&now)
    .bind(user_id)
    .bind(matched_step)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// Atomically consume a single-use recovery code hash.
/// Returns `Ok(true)` iff an unused code matched and was marked used.
pub async fn consume_recovery_code_atomic(
    pool: &SqlitePool,
    user_id: &str,
    code_hash: &str,
) -> AppResult<bool> {
    let now = now_rfc3339();
    let res = sqlx::query(
        "UPDATE user_recovery_codes
         SET used_at = ?
         WHERE user_id = ? AND code_hash = ? AND used_at IS NULL",
    )
    .bind(&now)
    .bind(user_id)
    .bind(code_hash)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

pub async fn count_remaining_recovery_codes(pool: &SqlitePool, user_id: &str) -> AppResult<i64> {
    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM user_recovery_codes WHERE user_id = ? AND used_at IS NULL",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(count.0)
}

pub async fn replace_recovery_codes_atomic(
    pool: &SqlitePool,
    user_id: &str,
    code_hashes: &[String],
) -> AppResult<()> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    sqlx::query("DELETE FROM user_recovery_codes WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    for code_hash in code_hashes {
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO user_recovery_codes (id, user_id, code_hash, used_at, created_at)
             VALUES (?, ?, ?, NULL, ?)",
        )
        .bind(&id)
        .bind(user_id)
        .bind(code_hash)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    Ok(())
}

pub async fn disable_user_totp_atomic(pool: &SqlitePool, user_id: &str) -> AppResult<()> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    sqlx::query(
        "UPDATE users
         SET totp_enabled = 0,
             totp_secret_enc = NULL,
             totp_pending_secret_enc = NULL,
             totp_last_used_step = NULL,
             totp_enabled_at = NULL,
             updated_at = ?
         WHERE id = ?",
    )
    .bind(&now)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM user_recovery_codes WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    sqlx::query("DELETE FROM auth_challenges WHERE user_id = ?")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

pub async fn create_auth_challenge(
    pool: &SqlitePool,
    token_hash: &str,
    user_id: &str,
    expires_at: &str,
    ip_address: Option<&str>,
    user_agent: Option<&str>,
) -> AppResult<()> {
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO auth_challenges (
            token_hash, user_id, attempts, expires_at, consumed_at, ip_address, user_agent, created_at
         ) VALUES (?, ?, 0, ?, NULL, ?, ?, ?)",
    )
    .bind(token_hash)
    .bind(user_id)
    .bind(expires_at)
    .bind(ip_address)
    .bind(user_agent)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn get_auth_challenge(
    pool: &SqlitePool,
    token_hash: &str,
) -> AppResult<Option<AuthChallengeRow>> {
    let row =
        sqlx::query_as::<_, AuthChallengeRow>("SELECT * FROM auth_challenges WHERE token_hash = ?")
            .bind(token_hash)
            .fetch_optional(pool)
            .await?;
    Ok(row)
}

/// Atomically reserve one verification attempt slot on an unconsumed, unexpired challenge
/// with `attempts < 5`. Returns `Ok(true)` iff an attempt slot was reserved.
pub async fn reserve_auth_challenge_attempt_atomic(
    pool: &SqlitePool,
    token_hash: &str,
) -> AppResult<bool> {
    let now = now_rfc3339();
    let res = sqlx::query(
        "UPDATE auth_challenges
         SET attempts = attempts + 1
         WHERE token_hash = ?
           AND consumed_at IS NULL
           AND expires_at > ?
           AND attempts < 5",
    )
    .bind(token_hash)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

pub async fn consume_auth_challenge_atomic(pool: &SqlitePool, token_hash: &str) -> AppResult<bool> {
    let now = now_rfc3339();
    let res = sqlx::query(
        "UPDATE auth_challenges
         SET consumed_at = ?
         WHERE token_hash = ?
           AND consumed_at IS NULL
           AND expires_at > ?
           AND attempts <= 5",
    )
    .bind(&now)
    .bind(token_hash)
    .bind(&now)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

// ============================================================================
// Hot Wallet & Broadcasts
// ============================================================================

pub struct NewHotWalletAddress {
    pub hd_index: i64,
    pub is_change: bool,
    pub address: String,
    pub addr_hash: String,
    pub pubkey_hex: String,
    pub label: Option<String>,
    pub assigned_invoice_id: Option<String>,
}

pub struct CreateHotWalletParams {
    pub store_id: String,
    pub master_seed_encrypted: String,
    pub mnemonic_backed_up: bool,
    pub next_receive_index: i64,
    pub next_change_index: i64,
    pub created_by_user_id: String,
}

pub async fn get_store_hot_wallet(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<Option<StoreHotWalletRow>> {
    let row = sqlx::query_as::<_, StoreHotWalletRow>(
        "SELECT * FROM store_hot_wallets WHERE store_id = ?",
    )
    .bind(store_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn create_store_hot_wallet_atomic(
    pool: &SqlitePool,
    params: CreateHotWalletParams,
    initial_addresses: &[NewHotWalletAddress],
    activate: bool,
) -> AppResult<StoreHotWalletRow> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let existing: Option<(String,)> =
        sqlx::query_as("SELECT store_id FROM store_hot_wallets WHERE store_id = ?")
            .bind(&params.store_id)
            .fetch_optional(&mut *tx)
            .await?;
    if existing.is_some() {
        return Err(AppError::conflict(
            "HOT_WALLET_ALREADY_EXISTS",
            "This store already has an initialized hot wallet",
        ));
    }

    sqlx::query(
        "INSERT INTO store_hot_wallets (
            store_id, master_seed_encrypted, mnemonic_backed_up,
            next_receive_index, next_change_index, created_by_user_id, created_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&params.store_id)
    .bind(&params.master_seed_encrypted)
    .bind(i64::from(params.mnemonic_backed_up))
    .bind(params.next_receive_index)
    .bind(params.next_change_index)
    .bind(&params.created_by_user_id)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    for addr in initial_addresses {
        let id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT OR IGNORE INTO hot_wallet_addresses (
                id, store_id, hd_index, is_change, address, addr_hash,
                pubkey_hex, label, assigned_invoice_id, created_at
             ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&id)
        .bind(&params.store_id)
        .bind(addr.hd_index)
        .bind(i64::from(addr.is_change))
        .bind(&addr.address)
        .bind(&addr.addr_hash)
        .bind(&addr.pubkey_hex)
        .bind(addr.label.as_deref())
        .bind(addr.assigned_invoice_id.as_deref())
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }

    if activate {
        sqlx::query("UPDATE stores SET wallet_mode = 'hot_wallet', updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(&params.store_id)
            .execute(&mut *tx)
            .await?;
    }

    let row = sqlx::query_as::<_, StoreHotWalletRow>(
        "SELECT * FROM store_hot_wallets WHERE store_id = ?",
    )
    .bind(&params.store_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(row)
}

pub async fn confirm_hot_wallet_backup(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<StoreHotWalletRow> {
    let now = now_rfc3339();
    let res = sqlx::query(
        "UPDATE store_hot_wallets SET mnemonic_backed_up = 1, updated_at = ? WHERE store_id = ?",
    )
    .bind(&now)
    .bind(store_id)
    .execute(pool)
    .await?;

    if res.rows_affected() == 0 {
        return Err(AppError::bad_request(
            "HOT_WALLET_NOT_INITIALIZED",
            "Store does not have an initialized hot wallet",
        ));
    }

    get_store_hot_wallet(pool, store_id).await?.ok_or_else(|| {
        AppError::bad_request(
            "HOT_WALLET_NOT_INITIALIZED",
            "Store does not have an initialized hot wallet",
        )
    })
}

pub async fn count_hot_wallet_addresses(pool: &SqlitePool, store_id: &str) -> AppResult<i64> {
    let count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM hot_wallet_addresses WHERE store_id = ?")
            .bind(store_id)
            .fetch_one(pool)
            .await?;
    Ok(count.0)
}

pub async fn list_hot_wallet_addresses(
    pool: &SqlitePool,
    store_id: &str,
    is_change: Option<bool>,
) -> AppResult<Vec<HotWalletAddressRow>> {
    let rows = match is_change {
        Some(change) => {
            sqlx::query_as::<_, HotWalletAddressRow>(
                "SELECT * FROM hot_wallet_addresses
                 WHERE store_id = ? AND is_change = ?
                 ORDER BY hd_index ASC",
            )
            .bind(store_id)
            .bind(i64::from(change))
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, HotWalletAddressRow>(
                "SELECT * FROM hot_wallet_addresses
                 WHERE store_id = ?
                 ORDER BY hd_index ASC",
            )
            .bind(store_id)
            .fetch_all(pool)
            .await?
        }
    };
    Ok(rows)
}

pub async fn list_hot_wallet_receive_addresses_desc(
    pool: &SqlitePool,
    store_id: &str,
    limit: i64,
) -> AppResult<Vec<HotWalletAddressRow>> {
    let rows = sqlx::query_as::<_, HotWalletAddressRow>(
        "SELECT * FROM hot_wallet_addresses
         WHERE store_id = ? AND is_change = 0
         ORDER BY hd_index DESC
         LIMIT ?",
    )
    .bind(store_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn list_unassigned_hot_receive_addresses(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<Vec<HotWalletAddressRow>> {
    let rows = sqlx::query_as::<_, HotWalletAddressRow>(
        "SELECT * FROM hot_wallet_addresses
         WHERE store_id = ? AND is_change = 0 AND assigned_invoice_id IS NULL
         ORDER BY hd_index ASC",
    )
    .bind(store_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn insert_hot_wallet_address_and_advance_index(
    pool: &SqlitePool,
    store_id: &str,
    addr: &NewHotWalletAddress,
    next_index: i64,
) -> AppResult<HotWalletAddressRow> {
    let now = now_rfc3339();
    let id = Uuid::new_v4().to_string();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    sqlx::query(
        "INSERT OR IGNORE INTO hot_wallet_addresses (
            id, store_id, hd_index, is_change, address, addr_hash,
            pubkey_hex, label, assigned_invoice_id, created_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(store_id)
    .bind(addr.hd_index)
    .bind(i64::from(addr.is_change))
    .bind(&addr.address)
    .bind(&addr.addr_hash)
    .bind(&addr.pubkey_hex)
    .bind(addr.label.as_deref())
    .bind(addr.assigned_invoice_id.as_deref())
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    if addr.is_change {
        sqlx::query(
            "UPDATE store_hot_wallets
             SET next_change_index = MAX(next_change_index, ?), updated_at = ?
             WHERE store_id = ?",
        )
        .bind(next_index)
        .bind(&now)
        .bind(store_id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE store_hot_wallets
             SET next_receive_index = MAX(next_receive_index, ?), updated_at = ?
             WHERE store_id = ?",
        )
        .bind(next_index)
        .bind(&now)
        .bind(store_id)
        .execute(&mut *tx)
        .await?;
    }

    let row = sqlx::query_as::<_, HotWalletAddressRow>(
        "SELECT * FROM hot_wallet_addresses WHERE store_id = ? AND hd_index = ?",
    )
    .bind(store_id)
    .bind(addr.hd_index)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(row)
}

pub enum HotInvoiceAddressSource {
    ExistingRowId(String),
    Fresh {
        addr: NewHotWalletAddress,
        next_receive_index: i64,
    },
}

/// Atomically bind a hot-wallet receive address (existing unassigned or freshly derived)
/// to a new invoice and persist the invoice inside a single `BEGIN IMMEDIATE` transaction.
pub async fn create_hot_wallet_invoice_atomic(
    pool: &SqlitePool,
    req: NewInvoiceRequest,
    source: HotInvoiceAddressSource,
) -> AppResult<InvoiceRow> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = now_rfc3339();

    let (payment_address, payment_addr_hash) = match source {
        HotInvoiceAddressSource::ExistingRowId(row_id) => {
            let claimed = sqlx::query_as::<_, HotWalletAddressRow>(
                "UPDATE hot_wallet_addresses
                 SET assigned_invoice_id = ?
                 WHERE id = ? AND store_id = ? AND is_change = 0 AND assigned_invoice_id IS NULL
                 RETURNING *",
            )
            .bind(&req.id)
            .bind(&row_id)
            .bind(&req.store_id)
            .fetch_optional(&mut *tx)
            .await?;

            let Some(addr_row) = claimed else {
                return Err(AppError::conflict(
                    "ADDRESS_ALLOCATION_CONFLICT",
                    "Hot wallet address was concurrently assigned; retry invoice creation",
                ));
            };
            (addr_row.address, addr_row.addr_hash)
        }
        HotInvoiceAddressSource::Fresh {
            addr,
            next_receive_index,
        } => {
            let id = Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO hot_wallet_addresses (
                    id, store_id, hd_index, is_change, address, addr_hash,
                    pubkey_hex, label, assigned_invoice_id, created_at
                 ) VALUES (?, ?, ?, 0, ?, ?, ?, ?, ?, ?)",
            )
            .bind(&id)
            .bind(&req.store_id)
            .bind(addr.hd_index)
            .bind(&addr.address)
            .bind(&addr.addr_hash)
            .bind(&addr.pubkey_hex)
            .bind(addr.label.as_deref())
            .bind(&req.id)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "UPDATE store_hot_wallets
                 SET next_receive_index = MAX(next_receive_index, ?), updated_at = ?
                 WHERE store_id = ?",
            )
            .bind(next_receive_index)
            .bind(&now)
            .bind(&req.store_id)
            .execute(&mut *tx)
            .await?;

            (addr.address, addr.addr_hash)
        }
    };

    let payment_uri = format_payment_uri(&payment_address, req.amount_grains);

    sqlx::query(
        "INSERT INTO invoices (
            id, store_id, order_id, description, amount_grains, received_grains,
            confirmed_grains, payment_address, payment_addr_hash, payment_addr_version,
            payment_uri, required_confirmations, status, status_reason,
            double_spend_detected, metadata_json, redirect_url, expires_at,
            paid_at, settled_at, default_payment_method, ecash_enabled,
            onchain_enabled, paid_method, created_at, updated_at
         ) VALUES (
            ?, ?, ?, ?, ?, 0, 0, ?, ?, 1, ?, ?, 'new', NULL, 0, ?, ?, ?,
            NULL, NULL, ?, ?, ?, NULL, ?, ?
         )",
    )
    .bind(&req.id)
    .bind(&req.store_id)
    .bind(req.order_id.as_deref())
    .bind(req.description.as_deref())
    .bind(req.amount_grains as i64)
    .bind(&payment_address)
    .bind(&payment_addr_hash)
    .bind(&payment_uri)
    .bind(req.required_confirmations)
    .bind(&req.metadata_json)
    .bind(req.redirect_url.as_deref())
    .bind(&req.expires_at)
    .bind(&req.default_payment_method)
    .bind(i64::from(req.ecash_enabled))
    .bind(i64::from(req.onchain_enabled))
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let row = sqlx::query_as::<_, InvoiceRow>("SELECT * FROM invoices WHERE id = ?")
        .bind(&req.id)
        .fetch_one(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(row)
}

pub struct NewWalletBroadcast {
    pub store_id: String,
    pub txid: String,
    pub recipient_address: String,
    pub recipient_addr_hash: String,
    pub recipient_addr_version: i64,
    pub amount_grains: i64,
    pub fee_grains: i64,
    pub change_grains: i64,
    pub change_address: Option<String>,
    pub tx_bytes: i64,
    pub fast_fluff: bool,
    pub spent_outpoints_json: String,
    pub initiated_by_user_id: String,
    pub note: Option<String>,
}

pub async fn insert_wallet_broadcast(
    pool: &SqlitePool,
    b: NewWalletBroadcast,
) -> AppResult<WalletBroadcastRow> {
    let id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO wallet_broadcasts (
            id, store_id, txid, recipient_address, recipient_addr_hash, recipient_addr_version,
            amount_grains, fee_grains, change_grains, change_address, tx_bytes, fast_fluff,
            spent_outpoints_json, status, initiated_by_user_id, note, created_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'broadcast', ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&b.store_id)
    .bind(&b.txid)
    .bind(&b.recipient_address)
    .bind(&b.recipient_addr_hash)
    .bind(b.recipient_addr_version)
    .bind(b.amount_grains)
    .bind(b.fee_grains)
    .bind(b.change_grains)
    .bind(b.change_address.as_deref())
    .bind(b.tx_bytes)
    .bind(i64::from(b.fast_fluff))
    .bind(&b.spent_outpoints_json)
    .bind(&b.initiated_by_user_id)
    .bind(b.note.as_deref())
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    let row =
        sqlx::query_as::<_, WalletBroadcastRow>("SELECT * FROM wallet_broadcasts WHERE id = ?")
            .bind(&id)
            .fetch_one(pool)
            .await?;
    Ok(row)
}

pub async fn list_wallet_broadcasts_for_store(
    pool: &SqlitePool,
    store_id: &str,
    limit: i64,
) -> AppResult<Vec<WalletBroadcastRow>> {
    let rows = sqlx::query_as::<_, WalletBroadcastRow>(
        "SELECT * FROM wallet_broadcasts
         WHERE store_id = ?
         ORDER BY created_at DESC
         LIMIT ?",
    )
    .bind(store_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn list_pending_wallet_broadcasts(
    pool: &SqlitePool,
    store_id: Option<&str>,
) -> AppResult<Vec<WalletBroadcastRow>> {
    let rows = match store_id {
        Some(sid) => {
            sqlx::query_as::<_, WalletBroadcastRow>(
                "SELECT * FROM wallet_broadcasts
                 WHERE store_id = ? AND status = 'broadcast'
                 ORDER BY created_at ASC",
            )
            .bind(sid)
            .fetch_all(pool)
            .await?
        }
        None => {
            sqlx::query_as::<_, WalletBroadcastRow>(
                "SELECT * FROM wallet_broadcasts
                 WHERE status = 'broadcast'
                 ORDER BY created_at ASC",
            )
            .fetch_all(pool)
            .await?
        }
    };
    Ok(rows)
}

pub async fn update_wallet_broadcast_status(
    pool: &SqlitePool,
    broadcast_id: &str,
    status: &str,
) -> AppResult<()> {
    let now = now_rfc3339();
    sqlx::query("UPDATE wallet_broadcasts SET status = ?, updated_at = ? WHERE id = ?")
        .bind(status)
        .bind(&now)
        .bind(broadcast_id)
        .execute(pool)
        .await?;
    Ok(())
}

// ============================================================================
// Ecash Mints, Checkout Payments & Transaction Ledger
// ============================================================================

pub struct UpsertEcashMintParams<'a> {
    pub store_id: &'a str,
    pub federation_id: &'a str,
    pub name: &'a str,
    pub urls_json: &'a str,
    pub enabled: bool,
    pub is_primary: bool,
    pub network: &'a str,
    pub status: &'a str,
    pub swap_fee_grains: i64,
    pub min_melt_fee_reserve_grains: i64,
    pub soft_balance_cap_grains: i64,
    pub reserves_healthy: Option<bool>,
    pub last_synced_at: Option<&'a str>,
    pub last_error: Option<&'a str>,
}

pub async fn list_store_ecash_mints(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<Vec<StoreEcashMintRow>> {
    let rows = sqlx::query_as::<_, StoreEcashMintRow>(
        "SELECT * FROM store_ecash_mints
         WHERE store_id = ?
         ORDER BY is_primary DESC, enabled DESC, created_at ASC",
    )
    .bind(store_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn list_enabled_store_ecash_mints(
    pool: &SqlitePool,
    store_id: &str,
) -> AppResult<Vec<StoreEcashMintRow>> {
    let rows = sqlx::query_as::<_, StoreEcashMintRow>(
        "SELECT * FROM store_ecash_mints
         WHERE store_id = ? AND enabled = 1
         ORDER BY is_primary DESC, created_at ASC",
    )
    .bind(store_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn get_store_ecash_mint(
    pool: &SqlitePool,
    store_id: &str,
    federation_id: &str,
) -> AppResult<Option<StoreEcashMintRow>> {
    let row = sqlx::query_as::<_, StoreEcashMintRow>(
        "SELECT * FROM store_ecash_mints WHERE store_id = ? AND federation_id = ?",
    )
    .bind(store_id)
    .bind(federation_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn upsert_store_ecash_mint(
    pool: &SqlitePool,
    params: UpsertEcashMintParams<'_>,
) -> AppResult<StoreEcashMintRow> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let existing_count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM store_ecash_mints WHERE store_id = ?")
            .bind(params.store_id)
            .fetch_one(&mut *tx)
            .await?;

    let make_primary = params.is_primary || existing_count.0 == 0;
    if make_primary {
        sqlx::query(
            "UPDATE store_ecash_mints SET is_primary = 0, updated_at = ? WHERE store_id = ?",
        )
        .bind(&now)
        .bind(params.store_id)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        "INSERT INTO store_ecash_mints (
            store_id, federation_id, name, urls_json, enabled, is_primary,
            network, status, swap_fee_grains, min_melt_fee_reserve_grains,
            soft_balance_cap_grains, reserves_healthy, last_synced_at,
            last_error, created_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(store_id, federation_id) DO UPDATE SET
            name = excluded.name,
            urls_json = excluded.urls_json,
            enabled = excluded.enabled,
            is_primary = CASE WHEN excluded.is_primary = 1 THEN 1 ELSE store_ecash_mints.is_primary END,
            network = excluded.network,
            status = excluded.status,
            swap_fee_grains = excluded.swap_fee_grains,
            min_melt_fee_reserve_grains = excluded.min_melt_fee_reserve_grains,
            soft_balance_cap_grains = excluded.soft_balance_cap_grains,
            reserves_healthy = excluded.reserves_healthy,
            last_synced_at = excluded.last_synced_at,
            last_error = excluded.last_error,
            updated_at = excluded.updated_at",
    )
    .bind(params.store_id)
    .bind(params.federation_id)
    .bind(params.name)
    .bind(params.urls_json)
    .bind(i64::from(params.enabled))
    .bind(i64::from(make_primary))
    .bind(params.network)
    .bind(params.status)
    .bind(params.swap_fee_grains)
    .bind(params.min_melt_fee_reserve_grains)
    .bind(params.soft_balance_cap_grains)
    .bind(params.reserves_healthy.map(i64::from))
    .bind(params.last_synced_at)
    .bind(params.last_error)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let row = sqlx::query_as::<_, StoreEcashMintRow>(
        "SELECT * FROM store_ecash_mints WHERE store_id = ? AND federation_id = ?",
    )
    .bind(params.store_id)
    .bind(params.federation_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(row)
}

pub async fn update_store_ecash_mint(
    pool: &SqlitePool,
    store_id: &str,
    federation_id: &str,
    name: Option<&str>,
    enabled: Option<bool>,
    is_primary: Option<bool>,
    soft_balance_cap_grains: Option<i64>,
) -> AppResult<StoreEcashMintRow> {
    let existing = get_store_ecash_mint(pool, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))?;
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    if is_primary == Some(true) {
        sqlx::query(
            "UPDATE store_ecash_mints SET is_primary = 0, updated_at = ? WHERE store_id = ?",
        )
        .bind(&now)
        .bind(store_id)
        .execute(&mut *tx)
        .await?;
    }

    let new_name = name.map(str::trim).unwrap_or(&existing.name);
    let new_enabled = enabled.map(i64::from).unwrap_or(existing.enabled);
    let mut new_primary = is_primary.map(i64::from).unwrap_or(existing.is_primary);
    let new_cap = soft_balance_cap_grains.unwrap_or(existing.soft_balance_cap_grains);

    // Prevent leaving the store with 0 primary mints when unsetting primary on the sole primary.
    if is_primary == Some(false) && existing.is_primary != 0 {
        let promoted = sqlx::query(
            "UPDATE store_ecash_mints SET is_primary = 1, updated_at = ?
             WHERE store_id = ? AND federation_id = (
                SELECT federation_id FROM store_ecash_mints
                WHERE store_id = ? AND federation_id != ?
                ORDER BY enabled DESC, created_at ASC
                LIMIT 1
             )",
        )
        .bind(&now)
        .bind(store_id)
        .bind(store_id)
        .bind(federation_id)
        .execute(&mut *tx)
        .await?;
        if promoted.rows_affected() == 0 {
            // Sole mint for this store: keep it primary.
            new_primary = 1;
        }
    }

    sqlx::query(
        "UPDATE store_ecash_mints
         SET name = ?, enabled = ?, is_primary = ?, soft_balance_cap_grains = ?, updated_at = ?
         WHERE store_id = ? AND federation_id = ?",
    )
    .bind(new_name)
    .bind(new_enabled)
    .bind(new_primary)
    .bind(new_cap)
    .bind(&now)
    .bind(store_id)
    .bind(federation_id)
    .execute(&mut *tx)
    .await?;

    let row = sqlx::query_as::<_, StoreEcashMintRow>(
        "SELECT * FROM store_ecash_mints WHERE store_id = ? AND federation_id = ?",
    )
    .bind(store_id)
    .bind(federation_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(row)
}

#[allow(clippy::too_many_arguments)]
pub async fn update_store_ecash_mint_sync(
    pool: &SqlitePool,
    store_id: &str,
    federation_id: &str,
    status: &str,
    swap_fee_grains: i64,
    min_melt_fee_reserve_grains: i64,
    reserves_healthy: Option<bool>,
    last_error: Option<&str>,
) -> AppResult<StoreEcashMintRow> {
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE store_ecash_mints
         SET status = ?,
             swap_fee_grains = ?,
             min_melt_fee_reserve_grains = ?,
             reserves_healthy = ?,
             last_synced_at = ?,
             last_error = ?,
             updated_at = ?
         WHERE store_id = ? AND federation_id = ?",
    )
    .bind(status)
    .bind(swap_fee_grains)
    .bind(min_melt_fee_reserve_grains)
    .bind(reserves_healthy.map(i64::from))
    .bind(&now)
    .bind(last_error)
    .bind(&now)
    .bind(store_id)
    .bind(federation_id)
    .execute(pool)
    .await?;

    get_store_ecash_mint(pool, store_id, federation_id)
        .await?
        .ok_or_else(|| AppError::not_found("ECASH_MINT_NOT_FOUND", "Ecash mint not found"))
}

/// Persist `last_error` on a failed mint sync while preserving the previous `last_synced_at`.
pub async fn record_store_ecash_mint_sync_error(
    pool: &SqlitePool,
    store_id: &str,
    federation_id: &str,
    last_error: &str,
) -> AppResult<()> {
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE store_ecash_mints
         SET last_error = ?, updated_at = ?
         WHERE store_id = ? AND federation_id = ?",
    )
    .bind(last_error)
    .bind(&now)
    .bind(store_id)
    .bind(federation_id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Update cached `swap_fee_grains` when a live swap/info check observes a new mint fee.
pub async fn update_store_ecash_mint_swap_fee(
    pool: &SqlitePool,
    store_id: &str,
    federation_id: &str,
    swap_fee_grains: i64,
) -> AppResult<()> {
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE store_ecash_mints
         SET swap_fee_grains = ?, updated_at = ?
         WHERE store_id = ? AND federation_id = ?",
    )
    .bind(swap_fee_grains)
    .bind(&now)
    .bind(store_id)
    .bind(federation_id)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn delete_store_ecash_mint(
    pool: &SqlitePool,
    store_id: &str,
    federation_id: &str,
) -> AppResult<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let res = sqlx::query("DELETE FROM store_ecash_mints WHERE store_id = ? AND federation_id = ?")
        .bind(store_id)
        .bind(federation_id)
        .execute(&mut *tx)
        .await?;

    if res.rows_affected() > 0 {
        let has_primary: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM store_ecash_mints WHERE store_id = ? AND is_primary = 1",
        )
        .bind(store_id)
        .fetch_one(&mut *tx)
        .await?;
        if has_primary.0 == 0 {
            let now = now_rfc3339();
            sqlx::query(
                "UPDATE store_ecash_mints SET is_primary = 1, updated_at = ?
                 WHERE store_id = ? AND federation_id = (
                    SELECT federation_id FROM store_ecash_mints
                    WHERE store_id = ?
                    ORDER BY enabled DESC, created_at ASC
                    LIMIT 1
                 )",
            )
            .bind(&now)
            .bind(store_id)
            .bind(store_id)
            .execute(&mut *tx)
            .await?;
        }
    }

    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

pub async fn list_invoice_ecash_payments(
    pool: &SqlitePool,
    invoice_id: &str,
) -> AppResult<Vec<InvoiceEcashPaymentRow>> {
    let rows = sqlx::query_as::<_, InvoiceEcashPaymentRow>(
        "SELECT * FROM invoice_ecash_payments WHERE invoice_id = ? ORDER BY settled_at ASC",
    )
    .bind(invoice_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub struct SettleEcashInvoiceParams<'a> {
    pub invoice_id: &'a str,
    pub store_id: &'a str,
    pub federation_id: &'a str,
    pub request_id: &'a str,
    pub out_tree_id: i64,
    pub leaf_index: i64,
    pub gross_grains: i64,
    pub fee_grains: i64,
    pub net_grains: i64,
    pub memo: Option<&'a str>,
}

pub enum SettleEcashOutcome {
    Settled {
        invoice: InvoiceRow,
        payment: InvoiceEcashPaymentRow,
        tx_row: EcashTransactionRow,
    },
    ConflictAfterSwap {
        invoice: InvoiceRow,
        tx_row: EcashTransactionRow,
    },
}

/// Atomically record a verified ecash checkout swap:
/// - If the invoice is still `new` (or ticked to `expired` while locked during the swap),
///   accumulates `received_grains` / `confirmed_grains`, settles the invoice (`paid_method='ecash'`),
///   inserts `invoice_ecash_payments`, and logs `checkout_receive` in `ecash_transactions`.
/// - If the invoice was already finalized (`settled`/`processing`/`invalid`) in an extreme race,
///   UNCONDITIONALLY persists `ecash_transactions` (`kind='checkout_unapplied'`) so redeemed funds
///   are NEVER unlogged, and returns `SettleEcashOutcome::ConflictAfterSwap`.
pub async fn settle_invoice_with_ecash_atomic(
    pool: &SqlitePool,
    params: SettleEcashInvoiceParams<'_>,
) -> AppResult<SettleEcashOutcome> {
    let now = now_rfc3339();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;

    let inv = sqlx::query_as::<_, InvoiceRow>("SELECT * FROM invoices WHERE id = ?")
        .bind(params.invoice_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| AppError::not_found("INVOICE_NOT_FOUND", "Invoice not found"))?;

    if inv.status != "new" && inv.status != "expired" {
        // Funds were already irreversibly redeemed on the mint! NEVER roll back the ledger:
        // persist an auditable `checkout_unapplied` record and return the conflict outcome.
        let tx_id = Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO ecash_transactions (
                id, store_id, invoice_id, federation_id, kind,
                gross_grains, fee_grains, net_grains, status,
                request_id, quote_id, l1_txid, memo, destination,
                created_at, updated_at
             ) VALUES (?, ?, ?, ?, 'checkout_unapplied', ?, ?, ?, 'completed', ?, NULL, NULL, ?, NULL, ?, ?)",
        )
        .bind(&tx_id)
        .bind(params.store_id)
        .bind(params.invoice_id)
        .bind(params.federation_id)
        .bind(params.gross_grains)
        .bind(params.fee_grains)
        .bind(params.net_grains)
        .bind(params.request_id)
        .bind(params.memo)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        let tx_row = sqlx::query_as::<_, EcashTransactionRow>(
            "SELECT * FROM ecash_transactions WHERE id = ?",
        )
        .bind(&tx_id)
        .fetch_one(&mut *tx)
        .await?;

        tx.commit().await?;
        return Ok(SettleEcashOutcome::ConflictAfterSwap {
            invoice: inv,
            tx_row,
        });
    }

    // Accumulate received/confirmed grains so any prior partial on-chain payment on a dual-rail
    // invoice is preserved (never clobbered!).
    let total_received = inv.received_grains.saturating_add(params.gross_grains);
    let total_confirmed = inv.confirmed_grains.saturating_add(params.gross_grains);
    let status_reason = if total_received > inv.amount_grains {
        Some("overpaid")
    } else {
        None
    };

    sqlx::query(
        "UPDATE invoices
         SET received_grains = ?,
             confirmed_grains = ?,
             status = 'settled',
             status_reason = ?,
             paid_at = COALESCE(paid_at, ?),
             settled_at = ?,
             paid_method = 'ecash',
             updated_at = ?
         WHERE id = ? AND status IN ('new', 'expired')",
    )
    .bind(total_received)
    .bind(total_confirmed)
    .bind(status_reason)
    .bind(&now)
    .bind(&now)
    .bind(&now)
    .bind(params.invoice_id)
    .execute(&mut *tx)
    .await?;

    let payment_id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO invoice_ecash_payments (
            id, invoice_id, store_id, federation_id, request_id,
            out_tree_id, leaf_index, gross_grains, fee_grains, net_grains, settled_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&payment_id)
    .bind(params.invoice_id)
    .bind(params.store_id)
    .bind(params.federation_id)
    .bind(params.request_id)
    .bind(params.out_tree_id)
    .bind(params.leaf_index)
    .bind(params.gross_grains)
    .bind(params.fee_grains)
    .bind(params.net_grains)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let tx_id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO ecash_transactions (
            id, store_id, invoice_id, federation_id, kind,
            gross_grains, fee_grains, net_grains, status,
            request_id, quote_id, l1_txid, memo, destination,
            created_at, updated_at
         ) VALUES (?, ?, ?, ?, 'checkout_receive', ?, ?, ?, 'completed', ?, NULL, NULL, ?, NULL, ?, ?)",
    )
    .bind(&tx_id)
    .bind(params.store_id)
    .bind(params.invoice_id)
    .bind(params.federation_id)
    .bind(params.gross_grains)
    .bind(params.fee_grains)
    .bind(params.net_grains)
    .bind(params.request_id)
    .bind(params.memo)
    .bind(&now)
    .bind(&now)
    .execute(&mut *tx)
    .await?;

    let updated_inv = sqlx::query_as::<_, InvoiceRow>("SELECT * FROM invoices WHERE id = ?")
        .bind(params.invoice_id)
        .fetch_one(&mut *tx)
        .await?;
    let payment_row = sqlx::query_as::<_, InvoiceEcashPaymentRow>(
        "SELECT * FROM invoice_ecash_payments WHERE id = ?",
    )
    .bind(&payment_id)
    .fetch_one(&mut *tx)
    .await?;
    let tx_row =
        sqlx::query_as::<_, EcashTransactionRow>("SELECT * FROM ecash_transactions WHERE id = ?")
            .bind(&tx_id)
            .fetch_one(&mut *tx)
            .await?;

    tx.commit().await?;
    Ok(SettleEcashOutcome::Settled {
        invoice: updated_inv,
        payment: payment_row,
        tx_row,
    })
}

pub struct NewEcashTransaction<'a> {
    pub store_id: &'a str,
    pub invoice_id: Option<&'a str>,
    pub federation_id: &'a str,
    pub kind: &'a str,
    pub gross_grains: i64,
    pub fee_grains: i64,
    pub net_grains: i64,
    pub status: &'a str,
    pub request_id: Option<&'a str>,
    pub quote_id: Option<&'a str>,
    pub l1_txid: Option<&'a str>,
    pub memo: Option<&'a str>,
    pub destination: Option<&'a str>,
}

pub async fn insert_ecash_transaction(
    pool: &SqlitePool,
    t: NewEcashTransaction<'_>,
) -> AppResult<EcashTransactionRow> {
    let id = Uuid::new_v4().to_string();
    let now = now_rfc3339();
    sqlx::query(
        "INSERT INTO ecash_transactions (
            id, store_id, invoice_id, federation_id, kind,
            gross_grains, fee_grains, net_grains, status,
            request_id, quote_id, l1_txid, memo, destination,
            created_at, updated_at
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(t.store_id)
    .bind(t.invoice_id)
    .bind(t.federation_id)
    .bind(t.kind)
    .bind(t.gross_grains)
    .bind(t.fee_grains)
    .bind(t.net_grains)
    .bind(t.status)
    .bind(t.request_id)
    .bind(t.quote_id)
    .bind(t.l1_txid)
    .bind(t.memo)
    .bind(t.destination)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    let row =
        sqlx::query_as::<_, EcashTransactionRow>("SELECT * FROM ecash_transactions WHERE id = ?")
            .bind(&id)
            .fetch_one(pool)
            .await?;
    Ok(row)
}

pub async fn list_ecash_transactions(
    pool: &SqlitePool,
    store_id: &str,
    limit: i64,
) -> AppResult<Vec<EcashTransactionRow>> {
    let rows = sqlx::query_as::<_, EcashTransactionRow>(
        "SELECT * FROM ecash_transactions
         WHERE store_id = ?
         ORDER BY created_at DESC, rowid DESC
         LIMIT ?",
    )
    .bind(store_id)
    .bind(limit)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn list_pending_ecash_melts(pool: &SqlitePool) -> AppResult<Vec<EcashTransactionRow>> {
    let rows = sqlx::query_as::<_, EcashTransactionRow>(
        "SELECT * FROM ecash_transactions
         WHERE kind = 'melt'
           AND quote_id IS NOT NULL
           AND status IN ('pending', 'awaiting_refill', 'broadcast')
         ORDER BY created_at ASC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn update_ecash_transaction_status(
    pool: &SqlitePool,
    tx_id: &str,
    status: &str,
    l1_txid: Option<&str>,
) -> AppResult<()> {
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE ecash_transactions
         SET status = ?, l1_txid = COALESCE(?, l1_txid), updated_at = ?
         WHERE id = ?",
    )
    .bind(status)
    .bind(l1_txid)
    .bind(&now)
    .bind(tx_id)
    .execute(pool)
    .await?;
    Ok(())
}

// ============================================================================
// Helpers
// ============================================================================

fn is_unique_violation(err: &sqlx::Error) -> bool {
    if let sqlx::Error::Database(db_err) = err {
        if db_err.is_unique_violation() {
            return true;
        }
        let msg = db_err.message();
        return msg.contains("UNIQUE constraint failed");
    }
    false
}
