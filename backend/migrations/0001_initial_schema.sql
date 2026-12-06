-- ScruplePay Initial Schema (SQLite WAL)

CREATE TABLE IF NOT EXISTS users (
    id TEXT PRIMARY KEY NOT NULL,
    email TEXT NOT NULL UNIQUE COLLATE NOCASE,
    name TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('admin', 'user')),
    is_active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    csrf_token TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    ip_address TEXT,
    user_agent TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_user_id ON sessions(user_id);
CREATE INDEX IF NOT EXISTS idx_sessions_expires_at ON sessions(expires_at);

CREATE TABLE IF NOT EXISTS node_settings (
    id INTEGER PRIMARY KEY NOT NULL CHECK (id = 1),
    mode TEXT NOT NULL CHECK (mode IN ('embedded', 'external')),
    rpc_url TEXT NOT NULL,
    cookie_path TEXT,
    rpc_token_encrypted TEXT,
    network TEXT NOT NULL CHECK (network IN ('mainnet', 'testnet', 'devnet')),
    updated_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS stores (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    slug TEXT NOT NULL UNIQUE,
    wallet_mode TEXT NOT NULL DEFAULT 'address_pool' CHECK (wallet_mode IN ('address_pool', 'static_address')),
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

CREATE TABLE IF NOT EXISTS store_members (
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role TEXT NOT NULL CHECK (role IN ('owner', 'manager', 'viewer')),
    created_at TEXT NOT NULL,
    PRIMARY KEY (store_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_store_members_user_id ON store_members(user_id);

CREATE TABLE IF NOT EXISTS store_addresses (
    id TEXT PRIMARY KEY NOT NULL,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    address TEXT NOT NULL,
    addr_hash TEXT NOT NULL,
    addr_version INTEGER NOT NULL CHECK (addr_version IN (1, 2)),
    label TEXT,
    status TEXT NOT NULL DEFAULT 'available' CHECK (status IN ('available', 'assigned', 'retired')),
    assigned_invoice_id TEXT,
    created_at TEXT NOT NULL,
    UNIQUE (store_id, addr_hash)
);
CREATE INDEX IF NOT EXISTS idx_store_addresses_pool ON store_addresses(store_id, status, created_at);

CREATE TABLE IF NOT EXISTS invoices (
    id TEXT PRIMARY KEY NOT NULL,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    order_id TEXT,
    description TEXT,
    amount_grains INTEGER NOT NULL CHECK (amount_grains >= 5000),
    received_grains INTEGER NOT NULL DEFAULT 0,
    confirmed_grains INTEGER NOT NULL DEFAULT 0,
    payment_address TEXT NOT NULL,
    payment_addr_hash TEXT NOT NULL,
    payment_addr_version INTEGER NOT NULL CHECK (payment_addr_version IN (1, 2)),
    payment_uri TEXT NOT NULL,
    required_confirmations INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'new' CHECK (status IN ('new', 'processing', 'settled', 'expired', 'invalid')),
    status_reason TEXT,
    double_spend_detected INTEGER NOT NULL DEFAULT 0,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    redirect_url TEXT,
    expires_at TEXT NOT NULL,
    paid_at TEXT,
    settled_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_invoices_store_created ON invoices(store_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_invoices_status_expires ON invoices(status, expires_at);
CREATE INDEX IF NOT EXISTS idx_invoices_addr_hash ON invoices(payment_addr_hash);
CREATE INDEX IF NOT EXISTS idx_invoices_order_id ON invoices(store_id, order_id);

CREATE TABLE IF NOT EXISTS invoice_payments (
    id TEXT PRIMARY KEY NOT NULL,
    invoice_id TEXT NOT NULL REFERENCES invoices(id) ON DELETE CASCADE,
    txid TEXT NOT NULL,
    out_index INTEGER NOT NULL,
    amount_grains INTEGER NOT NULL,
    confirmations INTEGER NOT NULL DEFAULT 0,
    block_height INTEGER,
    double_spend_detected INTEGER NOT NULL DEFAULT 0,
    first_seen_at TEXT NOT NULL,
    confirmed_at TEXT,
    updated_at TEXT NOT NULL,
    UNIQUE (invoice_id, txid, out_index)
);
CREATE INDEX IF NOT EXISTS idx_invoice_payments_invoice_id ON invoice_payments(invoice_id);
CREATE INDEX IF NOT EXISTS idx_invoice_payments_txid ON invoice_payments(txid);

CREATE TABLE IF NOT EXISTS api_keys (
    id TEXT PRIMARY KEY NOT NULL,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    created_by_user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    label TEXT NOT NULL,
    key_prefix TEXT NOT NULL,
    key_hash TEXT NOT NULL UNIQUE,
    scopes_json TEXT NOT NULL,
    last_used_at TEXT,
    revoked_at TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_api_keys_store_id ON api_keys(store_id);

CREATE TABLE IF NOT EXISTS webhooks (
    id TEXT PRIMARY KEY NOT NULL,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    url TEXT NOT NULL,
    secret_encrypted TEXT NOT NULL,
    events_json TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_webhooks_store_id ON webhooks(store_id);

CREATE TABLE IF NOT EXISTS webhook_deliveries (
    id TEXT PRIMARY KEY NOT NULL,
    webhook_id TEXT NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    invoice_id TEXT REFERENCES invoices(id) ON DELETE SET NULL,
    event_type TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    attempt INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 8,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'succeeded', 'failed', 'dead')),
    http_status INTEGER,
    response_body_snippet TEXT,
    error_message TEXT,
    next_retry_at TEXT,
    created_at TEXT NOT NULL,
    completed_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_pending ON webhook_deliveries(status, next_retry_at);
CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_webhook ON webhook_deliveries(webhook_id, created_at DESC);

CREATE TABLE IF NOT EXISTS audit_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    actor_user_id TEXT REFERENCES users(id) ON DELETE SET NULL,
    store_id TEXT REFERENCES stores(id) ON DELETE SET NULL,
    action TEXT NOT NULL,
    details_json TEXT NOT NULL DEFAULT '{}',
    ip_address TEXT,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audit_logs_created ON audit_logs(created_at DESC);
