-- ScruplePay Migration 0002: Optional Hot Wallet (SQIsign HD) & TOTP 2FA (RFC 6238)
--
-- Note: `db::init_pool` executes `sqlx::migrate!` on a dedicated connection with
-- `foreign_keys(false)` (per SQLite's documented table-rebuild procedure) and verifies
-- `PRAGMA foreign_key_check` before opening the runtime pool with `foreign_keys(true)`.

-- 1. Rebuild `stores` to allow `wallet_mode = 'hot_wallet'` alongside watch-only modes.
CREATE TABLE stores_new (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    wallet_mode TEXT NOT NULL DEFAULT 'address_pool' CHECK (wallet_mode IN ('address_pool', 'static_address', 'hot_wallet')),
    static_address TEXT,
    static_addr_hash TEXT,
    static_addr_version INTEGER CHECK (static_addr_version IS NULL OR static_addr_version IN (1, 2)),
    low_pool_threshold INTEGER NOT NULL DEFAULT 20,
    default_expiry_secs INTEGER NOT NULL DEFAULT 900 CHECK (default_expiry_secs >= 60 AND default_expiry_secs <= 86400),
    required_confirmations INTEGER NOT NULL DEFAULT 1 CHECK (required_confirmations >= 0 AND required_confirmations <= 12),
    underpayment_tolerance_grains INTEGER NOT NULL DEFAULT 0 CHECK (underpayment_tolerance_grains >= 0),
    brand_color TEXT NOT NULL DEFAULT '#0f766e',
    logo_url TEXT,
    default_redirect_url TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

INSERT INTO stores_new (
    id,
    name,
    slug,
    wallet_mode,
    static_address,
    static_addr_hash,
    static_addr_version,
    low_pool_threshold,
    default_expiry_secs,
    required_confirmations,
    underpayment_tolerance_grains,
    brand_color,
    logo_url,
    default_redirect_url,
    created_at,
    updated_at
)
SELECT
    id,
    name,
    slug,
    wallet_mode,
    static_address,
    static_addr_hash,
    static_addr_version,
    low_pool_threshold,
    default_expiry_secs,
    required_confirmations,
    underpayment_tolerance_grains,
    brand_color,
    logo_url,
    default_redirect_url,
    created_at,
    updated_at
FROM stores;

DROP TABLE stores;
ALTER TABLE stores_new RENAME TO stores;

-- 2. TOTP 2FA columns on `users` (RFC 6238, strict anti-replay via `totp_last_used_step`).
ALTER TABLE users ADD COLUMN totp_enabled INTEGER NOT NULL DEFAULT 0 CHECK (totp_enabled IN (0, 1));
ALTER TABLE users ADD COLUMN totp_secret_enc TEXT;
ALTER TABLE users ADD COLUMN totp_pending_secret_enc TEXT;
ALTER TABLE users ADD COLUMN totp_last_used_step INTEGER;
ALTER TABLE users ADD COLUMN totp_enabled_at TEXT;

-- 3. Single-use hashed 2FA recovery codes (login fallback only; never accepted for coin sends).
CREATE TABLE IF NOT EXISTS user_recovery_codes (
    id TEXT PRIMARY KEY NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash TEXT NOT NULL,
    used_at TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (user_id, code_hash)
);
CREATE INDEX IF NOT EXISTS idx_user_recovery_codes_user ON user_recovery_codes(user_id, used_at);

-- 4. Short-lived (5-min) single-use 2FA login challenge tokens.
CREATE TABLE IF NOT EXISTS auth_challenges (
    token_hash TEXT PRIMARY KEY NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    attempts INTEGER NOT NULL DEFAULT 0,
    expires_at TEXT NOT NULL,
    consumed_at TEXT,
    ip_address TEXT,
    user_agent TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_auth_challenges_user ON auth_challenges(user_id);
CREATE INDEX IF NOT EXISTS idx_auth_challenges_expires ON auth_challenges(expires_at);

-- 5. Per-store optional HD Hot Wallet state (AES-256-GCM encrypted 64-byte BIP-39 master seed).
-- Mnemonic phrases are NEVER persisted; secret keys are derived ephemerally & zeroized only when signing.
CREATE TABLE IF NOT EXISTS store_hot_wallets (
    store_id TEXT PRIMARY KEY NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    master_seed_encrypted TEXT NOT NULL,
    mnemonic_backed_up INTEGER NOT NULL DEFAULT 0 CHECK (mnemonic_backed_up IN (0, 1)),
    next_receive_index INTEGER NOT NULL DEFAULT 2 CHECK (next_receive_index >= 0 AND next_receive_index % 2 = 0),
    next_change_index INTEGER NOT NULL DEFAULT 1 CHECK (next_change_index >= 1 AND next_change_index % 2 = 1),
    created_by_user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

-- 6. Cached HD derived public keys & addresses (even hd_index = receive, odd hd_index = change).
-- Avoids re-running slow SQIsign keygen during watcher polling, balance checks, and invoice creation.
CREATE TABLE IF NOT EXISTS hot_wallet_addresses (
    id TEXT PRIMARY KEY NOT NULL,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    hd_index INTEGER NOT NULL CHECK (hd_index >= 0),
    is_change INTEGER NOT NULL CHECK (is_change IN (0, 1)),
    address TEXT NOT NULL,
    addr_hash TEXT NOT NULL,
    pubkey_hex TEXT NOT NULL,
    label TEXT,
    assigned_invoice_id TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (store_id, hd_index),
    UNIQUE (store_id, addr_hash)
);
CREATE INDEX IF NOT EXISTS idx_hot_wallet_addresses_store_change
    ON hot_wallet_addresses(store_id, is_change, hd_index);
CREATE INDEX IF NOT EXISTS idx_hot_wallet_addresses_addr_hash
    ON hot_wallet_addresses(addr_hash);

-- 7. Outgoing hot-wallet broadcast audit log & pending-spent outpoint lock table.
CREATE TABLE IF NOT EXISTS wallet_broadcasts (
    id TEXT PRIMARY KEY NOT NULL,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    txid TEXT NOT NULL,
    recipient_address TEXT NOT NULL,
    recipient_addr_hash TEXT NOT NULL,
    recipient_addr_version INTEGER NOT NULL CHECK (recipient_addr_version IN (1, 2)),
    amount_grains INTEGER NOT NULL CHECK (amount_grains >= 5000),
    fee_grains INTEGER NOT NULL CHECK (fee_grains >= 0),
    change_grains INTEGER NOT NULL DEFAULT 0 CHECK (change_grains >= 0),
    change_address TEXT,
    tx_bytes INTEGER NOT NULL CHECK (tx_bytes > 0),
    fast_fluff INTEGER NOT NULL DEFAULT 0 CHECK (fast_fluff IN (0, 1)),
    spent_outpoints_json TEXT NOT NULL DEFAULT '[]',
    status TEXT NOT NULL DEFAULT 'broadcast' CHECK (status IN ('broadcast', 'confirmed', 'dropped')),
    initiated_by_user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    note TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (store_id, txid)
);
CREATE INDEX IF NOT EXISTS idx_wallet_broadcasts_store_created
    ON wallet_broadcasts(store_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_wallet_broadcasts_status
    ON wallet_broadcasts(store_id, status);
