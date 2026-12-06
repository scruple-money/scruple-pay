//! SQLite WAL database pool, migrations, models, and repositories.

pub mod models;
pub mod repo;

use std::str::FromStr;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::SqlitePool;

pub async fn init_pool(database_url: &str) -> Result<SqlitePool> {
    let base_options = SqliteConnectOptions::from_str(database_url)
        .with_context(|| format!("invalid SQLite database URL: {database_url}"))?
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_millis(5_000));

    // Run migrations on a dedicated single connection with `foreign_keys(false)` so SQLite
    // table-rebuild migrations (e.g., widening CHECK constraints in 0002) run atomically inside
    // sqlx's migration transaction without cascading deletes or rewriting child FK references.
    {
        let migration_pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(base_options.clone().foreign_keys(false))
            .await
            .context("failed to connect to SQLite database for migrations")?;

        sqlx::migrate!("./migrations")
            .run(&migration_pool)
            .await
            .context("failed to run SQLite database migrations")?;

        let fk_violations: Vec<(String, i64, String, i64)> =
            sqlx::query_as("PRAGMA foreign_key_check")
                .fetch_all(&migration_pool)
                .await
                .context("failed to run SQLite foreign_key_check after migrations")?;
        if !fk_violations.is_empty() {
            bail!(
                "SQLite foreign_key_check reported {} violation(s) after migrations: {:?}",
                fk_violations.len(),
                fk_violations
            );
        }

        migration_pool.close().await;
    }

    let pool = SqlitePoolOptions::new()
        .max_connections(16)
        .connect_with(base_options.foreign_keys(true))
        .await
        .context("failed to connect to SQLite database")?;

    Ok(pool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn migration_0002_rebuilds_stores_safely_with_existing_fk_children() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("upgrade_test.db");
        let db_url = format!("sqlite://{}", db_path.display());

        // Step 1: Simulate an existing production database previously migrated ONLY through 0001.
        let migrator = sqlx::migrate!("./migrations");
        let m1 = migrator
            .iter()
            .find(|m| m.version == 1)
            .expect("migration 1 exists");

        {
            let opts = SqliteConnectOptions::from_str(&db_url)
                .unwrap()
                .create_if_missing(true)
                .journal_mode(SqliteJournalMode::Wal)
                .foreign_keys(true);
            let pre_pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(opts)
                .await
                .unwrap();

            sqlx::raw_sql(m1.sql.as_ref())
                .execute(&pre_pool)
                .await
                .unwrap();

            // Record migration 1 in `_sqlx_migrations` exactly as sqlx 0.8 does.
            sqlx::query(
                "CREATE TABLE IF NOT EXISTS _sqlx_migrations (
                    version BIGINT PRIMARY KEY,
                    description TEXT NOT NULL,
                    installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
                    success BOOLEAN NOT NULL,
                    checksum BLOB NOT NULL,
                    execution_time BIGINT NOT NULL
                )",
            )
            .execute(&pre_pool)
            .await
            .unwrap();

            sqlx::query(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
                 VALUES (?, ?, 1, ?, 1)",
            )
            .bind(m1.version)
            .bind(m1.description.as_ref())
            .bind(m1.checksum.as_ref())
            .execute(&pre_pool)
            .await
            .unwrap();

            // Populate parent + child rows referencing stores(id) & users(id).
            let now = "2026-12-06T00:00:00Z";
            sqlx::query(
                "INSERT INTO users (id, email, name, password_hash, role, is_active, created_at, updated_at)
                 VALUES ('u1', 'admin@example.com', 'Admin', 'hash', 'admin', 1, ?, ?)",
            )
            .bind(now)
            .bind(now)
            .execute(&pre_pool)
            .await
            .unwrap();

            sqlx::query(
                "INSERT INTO stores (id, name, slug, wallet_mode, created_at, updated_at)
                 VALUES ('s1', 'Shop', 'shop', 'address_pool', ?, ?)",
            )
            .bind(now)
            .bind(now)
            .execute(&pre_pool)
            .await
            .unwrap();

            sqlx::query(
                "INSERT INTO store_members (store_id, user_id, role, created_at)
                 VALUES ('s1', 'u1', 'owner', ?)",
            )
            .bind(now)
            .execute(&pre_pool)
            .await
            .unwrap();

            sqlx::query(
                "INSERT INTO invoices (
                    id, store_id, amount_grains, payment_address, payment_addr_hash,
                    payment_addr_version, payment_uri, required_confirmations, status,
                    expires_at, created_at, updated_at
                 ) VALUES (
                    'inv_1', 's1', 50000, 'dxsl1p...', '00', 1, 'scruple:dxsl1p...?amount=0.0005',
                    1, 'new', ?, ?, ?
                 )",
            )
            .bind(now)
            .bind(now)
            .bind(now)
            .execute(&pre_pool)
            .await
            .unwrap();

            pre_pool.close().await;
        }

        // Step 2: Upgrade existing DB through real `init_pool` (`sqlx::migrate!`).
        let pool = init_pool(&db_url).await.unwrap();

        // Runtime pool must enforce foreign keys and have 0 FK violations.
        let fk_on: (i64,) = sqlx::query_as("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(fk_on.0, 1);

        let fk_violations: Vec<(String, i64, String, i64)> =
            sqlx::query_as("PRAGMA foreign_key_check")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(fk_violations.is_empty());

        // Existing parent and child rows must survive intact.
        let member_count: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM store_members WHERE store_id = 's1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let invoice_count: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM invoices WHERE store_id = 's1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(member_count.0, 1);
        assert_eq!(invoice_count.0, 1);

        // Updated CHECK constraint allows 'hot_wallet' and rejects invalid modes.
        sqlx::query("UPDATE stores SET wallet_mode = 'hot_wallet' WHERE id = 's1'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            sqlx::query("UPDATE stores SET wallet_mode = 'bogus' WHERE id = 's1'")
                .execute(&pool)
                .await
                .is_err()
        );

        // Deleting store still cascades to child tables (proving child FKs still target `stores`).
        sqlx::query("DELETE FROM stores WHERE id = 's1'")
            .execute(&pool)
            .await
            .unwrap();
        let remaining_invoices: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM invoices WHERE store_id = 's1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(remaining_invoices.0, 0);

        // Step 3: Fresh DB through `init_pool` also succeeds cleanly.
        pool.close().await;
        let fresh_url = format!("sqlite://{}", dir.path().join("fresh.db").display());
        let fresh_pool = init_pool(&fresh_url).await.unwrap();
        let fresh_fk: (i64,) = sqlx::query_as("PRAGMA foreign_keys")
            .fetch_one(&fresh_pool)
            .await
            .unwrap();
        assert_eq!(fresh_fk.0, 1);
    }
}
