-- ScruplePay Migration 0003: SIP-0002 Ecash as Default Payment Method
--
-- Note: `db::init_pool` executes `sqlx::migrate!` on a dedicated connection with
-- `foreign_keys(false)` and verifies `PRAGMA foreign_key_check` before opening the
-- runtime pool with `foreign_keys(true)`.

-- 1. Add ecash-as-default payment method settings to `stores`.
ALTER TABLE stores ADD COLUMN default_payment_method TEXT NOT NULL DEFAULT 'ecash' CHECK (default_payment_method IN ('ecash', 'onchain'));
ALTER TABLE stores ADD COLUMN ecash_enabled INTEGER NOT NULL DEFAULT 1 CHECK (ecash_enabled IN (0, 1));
ALTER TABLE stores ADD COLUMN onchain_enabled INTEGER NOT NULL DEFAULT 1 CHECK (onchain_enabled IN (0, 1));

-- 2. Rebuild `invoices` so on-chain address columns are nullable (supporting ecash-only stores),
--    lower `amount_grains` CHECK to `>= 1` for micro-invoices, and add payment-method tracking columns.
CREATE TABLE invoices_new (
    id TEXT PRIMARY KEY NOT NULL,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    order_id TEXT,
    description TEXT,
    amount_grains INTEGER NOT NULL CHECK (amount_grains >= 1),
    received_grains INTEGER NOT NULL DEFAULT 0,
    confirmed_grains INTEGER NOT NULL DEFAULT 0,
    payment_address TEXT,
    payment_addr_hash TEXT,
    payment_addr_version INTEGER CHECK (payment_addr_version IS NULL OR payment_addr_version IN (1, 2)),
    payment_uri TEXT,
    required_confirmations INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'new' CHECK (status IN ('new', 'processing', 'settled', 'expired', 'invalid')),
    status_reason TEXT,
    double_spend_detected INTEGER NOT NULL DEFAULT 0,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    redirect_url TEXT,
    expires_at TEXT NOT NULL,
    paid_at TEXT,
    settled_at TEXT,
    default_payment_method TEXT NOT NULL DEFAULT 'ecash' CHECK (default_payment_method IN ('ecash', 'onchain')),
    ecash_enabled INTEGER NOT NULL DEFAULT 0 CHECK (ecash_enabled IN (0, 1)),
    onchain_enabled INTEGER NOT NULL DEFAULT 1 CHECK (onchain_enabled IN (0, 1)),
    paid_method TEXT CHECK (paid_method IS NULL OR paid_method IN ('ecash', 'onchain')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

INSERT INTO invoices_new (
    id,
    store_id,
    order_id,
    description,
    amount_grains,
    received_grains,
    confirmed_grains,
    payment_address,
    payment_addr_hash,
    payment_addr_version,
    payment_uri,
    required_confirmations,
    status,
    status_reason,
    double_spend_detected,
    metadata_json,
    redirect_url,
    expires_at,
    paid_at,
    settled_at,
    default_payment_method,
    ecash_enabled,
    onchain_enabled,
    paid_method,
    created_at,
    updated_at
)
SELECT
    id,
    store_id,
    order_id,
    description,
    amount_grains,
    received_grains,
    confirmed_grains,
    payment_address,
    payment_addr_hash,
    payment_addr_version,
    payment_uri,
    required_confirmations,
    status,
    status_reason,
    double_spend_detected,
    metadata_json,
    redirect_url,
    expires_at,
    paid_at,
    settled_at,
    'onchain',
    0,
    1,
    CASE WHEN status = 'settled' THEN 'onchain' ELSE NULL END,
    created_at,
    updated_at
FROM invoices;

DROP TABLE invoices;
ALTER TABLE invoices_new RENAME TO invoices;

CREATE INDEX IF NOT EXISTS idx_invoices_store_created ON invoices(store_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_invoices_status_expires ON invoices(status, expires_at);
CREATE INDEX IF NOT EXISTS idx_invoices_addr_hash ON invoices(payment_addr_hash);
CREATE INDEX IF NOT EXISTS idx_invoices_order_id ON invoices(store_id, order_id);

-- 3. Per-store explicit SIP-0002 mint federation allowlist & cached health/policy metadata.
CREATE TABLE IF NOT EXISTS store_ecash_mints (
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    federation_id TEXT NOT NULL,
    name TEXT NOT NULL,
    urls_json TEXT NOT NULL,
    enabled INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    is_primary INTEGER NOT NULL DEFAULT 0 CHECK (is_primary IN (0, 1)),
    network TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'active',
    swap_fee_grains INTEGER NOT NULL DEFAULT 1 CHECK (swap_fee_grains >= 0),
    min_melt_fee_reserve_grains INTEGER NOT NULL DEFAULT 5000 CHECK (min_melt_fee_reserve_grains >= 0),
    soft_balance_cap_grains INTEGER NOT NULL DEFAULT 1000000000000 CHECK (soft_balance_cap_grains >= 0),
    reserves_healthy INTEGER CHECK (reserves_healthy IS NULL OR reserves_healthy IN (0, 1)),
    last_synced_at TEXT,
    last_error TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (store_id, federation_id)
);
CREATE INDEX IF NOT EXISTS idx_store_ecash_mints_store_enabled
    ON store_ecash_mints(store_id, enabled, is_primary DESC);

-- 4. Settled ecash checkout payment receipts bound to invoices.
CREATE TABLE IF NOT EXISTS invoice_ecash_payments (
    id TEXT PRIMARY KEY NOT NULL,
    invoice_id TEXT NOT NULL REFERENCES invoices(id) ON DELETE CASCADE,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    federation_id TEXT NOT NULL,
    request_id TEXT NOT NULL,
    out_tree_id INTEGER NOT NULL,
    leaf_index INTEGER NOT NULL,
    gross_grains INTEGER NOT NULL CHECK (gross_grains >= 1),
    fee_grains INTEGER NOT NULL CHECK (fee_grains >= 0),
    net_grains INTEGER NOT NULL CHECK (net_grains >= 1),
    settled_at TEXT NOT NULL,
    UNIQUE (invoice_id, request_id)
);
CREATE INDEX IF NOT EXISTS idx_invoice_ecash_payments_invoice
    ON invoice_ecash_payments(invoice_id);
CREATE INDEX IF NOT EXISTS idx_invoice_ecash_payments_store
    ON invoice_ecash_payments(store_id, settled_at DESC);

-- 5. Historical merchant ecash ledger (checkout receives, admin receives, sends, melts, mints, consolidations, migrations).
CREATE TABLE IF NOT EXISTS ecash_transactions (
    id TEXT PRIMARY KEY NOT NULL,
    store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE,
    invoice_id TEXT REFERENCES invoices(id) ON DELETE SET NULL,
    federation_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('checkout_receive', 'checkout_unapplied', 'admin_receive', 'send_token', 'melt', 'mint', 'consolidate', 'migrate')),
    gross_grains INTEGER NOT NULL CHECK (gross_grains >= 0),
    fee_grains INTEGER NOT NULL DEFAULT 0 CHECK (fee_grains >= 0),
    net_grains INTEGER NOT NULL CHECK (net_grains >= 0),
    status TEXT NOT NULL,
    request_id TEXT,
    quote_id TEXT,
    l1_txid TEXT,
    memo TEXT,
    destination TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_ecash_transactions_store_created
    ON ecash_transactions(store_id, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_ecash_transactions_kind_status
    ON ecash_transactions(kind, status);
