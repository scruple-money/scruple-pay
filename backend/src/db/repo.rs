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

    get_node_settings(pool)
        .await?
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("node_settings row missing after upsert")))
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
            logo_url, default_redirect_url, created_at, updated_at
         ) VALUES (?, ?, ?, 'address_pool', 20, ?, ?, ?, ?, ?, ?, ?, ?)",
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
            logo_url, default_redirect_url, created_at, updated_at
         ) VALUES (?, ?, ?, 'address_pool', 20, ?, ?, ?, ?, ?, ?, ?, ?)",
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
    let now = now_rfc3339();

    let res = sqlx::query(
        "UPDATE stores SET
            name = ?, slug = ?, low_pool_threshold = ?, default_expiry_secs = ?,
            required_confirmations = ?, underpayment_tolerance_grains = ?,
            brand_color = ?, logo_url = ?, default_redirect_url = ?, updated_at = ?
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

    let wallet_mode: WalletMode = store
        .wallet_mode
        .parse()
        .unwrap_or(WalletMode::AddressPool);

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
                "Hot wallet invoice allocation is scheduled for Phase B (core-wallet-2fa)",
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
            paid_at, settled_at, created_at, updated_at
         ) VALUES (
            ?, ?, ?, ?, ?, 0, 0, ?, ?, ?, ?, ?, 'new', NULL, 0, ?, ?, ?, NULL, NULL, ?, ?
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

pub async fn get_invoice_by_id(pool: &SqlitePool, invoice_id: &str) -> AppResult<Option<InvoiceRow>> {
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
    let mut count_qb = QueryBuilder::<Sqlite>::new("SELECT COUNT(*) FROM invoices WHERE store_id = ");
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
}

pub async fn update_invoice_state(
    pool: &SqlitePool,
    invoice_id: &str,
    upd: InvoiceStateUpdate<'_>,
) -> AppResult<InvoiceRow> {
    let now = now_rfc3339();
    sqlx::query(
        "UPDATE invoices SET
            received_grains = ?,
            confirmed_grains = ?,
            status = ?,
            status_reason = ?,
            double_spend_detected = ?,
            paid_at = ?,
            settled_at = ?,
            updated_at = ?
         WHERE id = ?",
    )
    .bind(upd.received_grains)
    .bind(upd.confirmed_grains)
    .bind(upd.status)
    .bind(upd.status_reason)
    .bind(i64::from(upd.double_spend_detected))
    .bind(upd.paid_at)
    .bind(upd.settled_at)
    .bind(&now)
    .bind(invoice_id)
    .execute(pool)
    .await?;

    get_invoice_by_id(pool, invoice_id)
        .await?
        .ok_or_else(|| AppError::not_found("INVOICE_NOT_FOUND", "Invoice not found"))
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

pub async fn revoke_api_key(
    pool: &SqlitePool,
    store_id: &str,
    key_id: &str,
) -> AppResult<bool> {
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
        return Err(AppError::not_found("WEBHOOK_NOT_FOUND", "Webhook not found"));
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

    let row = sqlx::query_as::<_, WebhookDeliveryRow>(
        "SELECT * FROM webhook_deliveries WHERE id = ?",
    )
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

    let row = sqlx::query_as::<_, WebhookDeliveryRow>(
        "SELECT * FROM webhook_deliveries WHERE id = ?",
    )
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
