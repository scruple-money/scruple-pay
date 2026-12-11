# ScruplePay Architecture Specification

ScruplePay is an open-source, self-hosted payment processor and hosted checkout server built exclusively for the **Scruple (`XSL` / `℈`)** cryptocurrency, supporting **SIP-0002 post-quantum Ecash (`scruple-mint`) as the default payment method** alongside **On-Chain XSL** (watch-only cold wallets or optional per-store hot wallet).

---

## 1. Design Principles & Tech Stack

- **Ecash-First with Full On-Chain Fallback**: New stores default to **SIP-0002 Ecash (`default_payment_method = "ecash"`)** backed by merchant-allowlisted `scruple-mint` federations for instant, sub-dust-capable checkout finality (verified via Winterfell FRI STARK proofs and NIST FIPS-204 ML-DSA-65 quorum attestations), while preserving full **On-Chain XSL** support (`address_pool`, `static_address` / `v2` multisig, and optional `hot_wallet`) — either dual-rail or single-rail.
- **Zero Modifications to Upstream Scruple Software**: Integrates exclusively with the upstream `scruple` validating node (`github.com/scruple-money/scruple`, pinned `v0.0.2`) over its native HTTP/1.1 JSON-RPC interface, and with `scruple-mint` federations (`github.com/scruple-money/scruple-mint`, SIP-0002 v1.1) via the pure-Rust `scruple-cash-{core,zk,wallet}` client crates over HTTP/JSON.
- **Minimal-Ops Self-Hosting**: Single Rust binary serves the REST API, SSE checkout event stream, MCP endpoint, webhook worker, chain/melt watcher, AND the compiled Svelte 5 frontend bundle. SQLite in WAL mode eliminates external database operations. `docker compose up` brings up `scruple-node` + `scruple-pay`, with optional `SCRUPLE_MINT_URL` / `SCRUPLE_MINT_URLS` wiring to any local or external `scruple-mint` federation.

### Stack Summary
| Layer | Choice | Notes |
| --- | --- | --- |
| Backend | Rust (`edition = "2021"`, `rustc 1.80+`), Axum `0.8`, Tokio `1` | 100% pure Rust, zero C/C++ build deps in ScruplePay (`sqisign-rs`, Winterfell STARKs, ML-DSA-65) |
| Ecash (L2 Default) | `scruple-cash-core`, `scruple-cash-zk`, `scruple-cash-wallet` (SIP-0002 v1.1) | Pure-Rust post-quantum ecash client SDK talking HTTP/JSON to external `scruple-mint` guardians |
| Database | SQLite via SQLx `0.8` | WAL mode, `foreign_keys = ON`, `busy_timeout = 5000ms`, embedded migrations (`0001`–`0003`) |
| Frontend | Svelte 5 + Vite + TypeScript | Static build (`frontend/dist`) served by Axum with SPA fallback; offline `qrcode` rendering |
| Node (L1) | Upstream `scruple node` (`v0.0.2`) | Embedded Docker service or external node, `--txindex` enabled |
| Auth & Crypto | `argon2` (Argon2id), `aes-gcm` (AES-256-GCM), `hmac`/`sha2` (HMAC-SHA256), `blake3`, `subtle` | Constant-time checks, RFC 6238 TOTP 2FA, no hardcoded default secrets |
| Tooling | `cargo`, `npm` (not pnpm/bun), `docker compose` | Verified on local toolchain |

---

## 2. Scruple Protocol & Cold / Watch-Only Wallet Design

### 2.1 Scruple Currency Fundamentals
- **Ticker / Symbol**: `XSL` / `℈` (U+2108)
- **Atomic Unit**: `grains` — `1 XSL = 100,000,000 grains` (8 decimal places, stored as `i64` in SQLite / `u64` in domain logic, formatted as exact decimal strings in JSON & UI to avoid JS float precision loss).
- **Dust Floor**: `5,000 grains` (`0.00005 XSL`). Invoice creation rejects amounts below `5,000 grains`.
- **Block Time**: `300s` (5 minutes) on `mainnet`, `testnet`, and `devnet`.
- **Confirmations**: Default store setting = `0` confirmations (instant 0-conf settlement backed by Scruple's FSS-RBF mempool policy and double-spend proof monitoring; blocked whenever any double-spend proof exists). Configurable from `0` up to `12` (~5 min per block) per store for high-value orders.
- **Addresses**:
  - `v1` single-sig (SQIsign Round-3 Level 1): `addr_hash = BLAKE3("scruple-addr-v1" || pk_83)` (`addr_version = 1`).
  - `v2` native M-of-N multisig (`1 <= M <= N <= 15`): `addr_hash = BLAKE3("scruple-addr-v2" || M || N || sorted_pks)` (`addr_version = 2`).
  - **BIP-350 Bech32m** (canonical):
    - HRP: `"xsl"` (mainnet), `"txsl"` (testnet), `"dxsl"` (devnet).
    - Data words: `[addr_version & 31]` followed by `convert_bits(addr_hash_32, 8 -> 5, pad=true)` + 6-char Bech32m checksum (`BECH32M_CONST = 0x2bc830a3`).
    - Examples: `xsl1p...` (mainnet v1), `xsl1z...` (mainnet v2), `txsl1...` (testnet), `dxsl1...` (devnet).
  - **Legacy Hex** (accepted on import, normalized to Bech32m for display/QR): `xsl1:<64-hex>` or `xsl2:<64-hex>`.
- **Payment QR URI**: `scruple:<bech32m_addr>?amount=<trimmed_decimal_XSL>` (compatible with `scruple-android`'s `ScrupleQrParser`, e.g., `scruple:xsl1p...?amount=1.5`).

### 2.2 Cold Wallet / Watch-Only Decision
Scruple uses post-quantum SQIsign (`child_seed = BLAKE3("scruple-hd-v1" || master_seed_64 || index_u32_le)` -> `ChaCha20Rng` -> `sqisign_rs::generate`). Because SQIsign is isogeny-based without homomorphic public-key derivation, **xpub and view-keys do not exist**, and `scruple node` contains **zero wallet RPCs**.

Therefore, ScruplePay implements two **100% cold / watch-only wallet modes** with zero private keys on the server and zero modifications to Scruple:

1. **`address_pool` (Primary Recommended Cold-Wallet Mode)**:
   - Merchant pre-generates receiving addresses on an offline/separate device (e.g., `scruple wallet new` / `scruple wallet list`, Scruple GUI, or Scruple Android) and bulk-imports them into a store (textarea paste, CSV/newline upload, or API).
   - On import, ScruplePay:
     1. Parses each address (Bech32m or legacy hex), validates checksum and active node network match.
     2. Extracts `(addr_version, addr_hash_hex)` and canonicalizes to Bech32m.
     3. Deduplicates against existing `store_addresses` across the store.
     4. Queries node RPC `seen_addresses` (batched <= 1,000) and skips/reports any address already seen on-chain or in the mempool (with optional `skip_seen_check` only if node is temporarily offline, though default is strict check).
     5. Inserts fresh unused addresses into `store_addresses` (`status = 'available'`).
   - On invoice creation, ScruplePay atomically claims one `available` address (`BEGIN IMMEDIATE` / transactional `UPDATE ... RETURNING`) and binds it exclusively to the invoice.
   - Admin UI displays available pool count, alerts when `available <= low_pool_threshold` (default `20`), and lets merchants add more addresses anytime.

2. **`static_address` (Cold Single Address or Native `v2` Multisig Vault)**:
   - Merchant configures a single validated `v1` (`xsl1p...`) or `v2` M-of-N multisig (`xsl1z...`) address on the store.
   - All invoices use this address. To guarantee unambiguous payment attribution without unique addresses:
     - ScruplePay enforces that no two concurrently active (`new` or `processing`) invoices on the same static address share the same `amount_atomic` (returns `409 Conflict` with error code `STATIC_ADDRESS_AMOUNT_CONFLICT`).
     - Payment watcher only attributes transactions with `timestamp >= invoice.created_at - 60` (or unseen before invoice creation) whose output to `addr_hash` matches the invoice's expected `amount_atomic` (within tolerance) and has not already been bound to another invoice via `invoice_payments.txid`.
   - Admin UI clearly marks `address_pool` as recommended for concurrent checkouts and `static_address` as ideal for low-concurrency or multisig treasury setups.

### 2.3 Scruple Node RPC Integration
- **Wire Protocol**: Custom HTTP/1.1 JSON-RPC (NOT JSON-RPC 2.0 — no `jsonrpc` or `id` fields):
  - `POST /`
  - `Content-Type: application/json`
  - Explicit `Content-Length` header required (`Transfer-Encoding: chunked` is rejected by `scruple node`).
  - `Connection: close` (Scruple closes socket after each request; disable keep-alive pooling on the RPC client).
  - Request body: `{"method":"<name>","params":{...}}`
  - Response body: `{"ok":true,"result":...}` or `{"ok":false,"error":"..."}` (method errors return HTTP 200; auth/transport errors return HTTP 400/401/405/408/413/431/503).
- **Cookie Authentication & Auto-Reload**:
  - `scruple node` generates a fresh 32-byte random hex token in `<data-dir>/.cookie` (mode `0600`, or `--rpc-cookie <path>`) **on every restart**.
  - Send header `X-Scruple-Cookie: <64-hex>`.
  - **Mandatory behavior**: The RPC client caches the cookie in memory, and upon receiving HTTP `401 Unauthorized` (or on first request), immediately re-reads the cookie file from disk and retries the request once. For external nodes using a static token/cookie string stored encrypted in DB, send that token directly.
- **RPC Methods Consumed**:
  - `info` (`{}`): Node height, header height, sync status (`height >= header_height` and `header_height > 0` or `devnet`), `network`, `txindex`, `mempool_len`, `connected_peers`, `dust_floor`, `dsproof_count`, `clock_skew_warnings`.
  - `seen_addresses` (`{"addr_hashes":[...]}` max 1,000): Verify pool addresses have never been used on-chain or in mempool.
  - `address_history` (`{"addr_hashes":[...],"include_mempool":true,"limit":1000,"offset":0}`): Primary payment watcher query. Batches up to 1,000 active invoice `addr_hash`es per call. Returns mempool txs (`confirmations: 0, block_height: null`) followed by confirmed txs (`confirmations = tip - height + 1`), each with `wallet_outputs: [{out_index, addr_hash, amount}]`. Works even after the merchant sweeps/spends the received UTXOs from their cold wallet!
  - `dsproofs` (`{}`): Returns active 0-conf double-spend fraud proofs `[{outpoint, original_txid, conflicting_txid}]`. Any invoice tx matching `original_txid` or `conflicting_txid` is flagged `double_spend_detected = true` and CANNOT settle at 0-conf.
  - `get_tx` (`{"txid":"..."}`): On-demand verification / confirmation lookup (requires `--txindex` for confirmed txs).

---

## 3. Database Schema (SQLite WAL)

Configured on pool startup:
- `PRAGMA journal_mode = WAL;`
- `PRAGMA synchronous = NORMAL;`
- `PRAGMA foreign_keys = ON;`
- `PRAGMA busy_timeout = 5000;`

Initial migration lives at `backend/migrations/0001_initial_schema.sql`.

### Tables Overview
1. **`users`**:
   - `id TEXT PRIMARY KEY` (UUID v4)
   - `email TEXT NOT NULL UNIQUE COLLATE NOCASE`
   - `name TEXT NOT NULL`
   - `password_hash TEXT NOT NULL` (Argon2id PHC string)
   - `role TEXT NOT NULL CHECK (role IN ('admin', 'user'))`
   - `is_active INTEGER NOT NULL DEFAULT 1`
   - `created_at TEXT NOT NULL`, `updated_at TEXT NOT NULL`
2. **`sessions`**:
   - `token_hash TEXT PRIMARY KEY` (SHA-256 hex of 32-byte random cookie)
   - `user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE`
   - `csrf_token TEXT NOT NULL` (32-byte random hex)
   - `expires_at TEXT NOT NULL`
   - `ip_address TEXT`, `user_agent TEXT`
   - `created_at TEXT NOT NULL`
3. **`node_settings`** (singleton `id = 1`):
   - `id INTEGER PRIMARY KEY CHECK (id = 1)`
   - `mode TEXT NOT NULL CHECK (mode IN ('embedded', 'external'))`
   - `rpc_url TEXT NOT NULL`
   - `cookie_path TEXT` (for embedded/local cookie file auto-reload)
   - `rpc_token_encrypted TEXT` (AES-256-GCM base64 nonce+ciphertext for external manual cookie/token)
   - `network TEXT NOT NULL CHECK (network IN ('mainnet', 'testnet', 'devnet'))`
   - `updated_at TEXT NOT NULL`
4. **`stores`**:
   - `id TEXT PRIMARY KEY` (UUID v4)
   - `name TEXT NOT NULL`
   - `slug TEXT NOT NULL UNIQUE`
   - `wallet_mode TEXT NOT NULL DEFAULT 'address_pool' CHECK (wallet_mode IN ('address_pool', 'static_address'))`
   - `static_address TEXT` (canonical Bech32m if `static_address` mode)
   - `static_addr_hash TEXT` (64-hex `addr_hash` if `static_address` mode)
   - `static_addr_version INTEGER` (`1` or `2`)
   - `low_pool_threshold INTEGER NOT NULL DEFAULT 20`
   - `default_expiry_secs INTEGER NOT NULL DEFAULT 900` (15 minutes, range 60..86400)
   - `required_confirmations INTEGER NOT NULL DEFAULT 1` (range 0..12; application store-creation default is `0`, while legacy SQL schema default remains `1` for migration checksum compatibility)
   - `underpayment_tolerance_grains INTEGER NOT NULL DEFAULT 0`
   - `brand_color TEXT NOT NULL DEFAULT '#0f766e'`
   - `logo_url TEXT`
   - `default_redirect_url TEXT`
   - `created_at TEXT NOT NULL`, `updated_at TEXT NOT NULL`
5. **`store_members`**:
   - `store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE`
   - `user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE`
   - `role TEXT NOT NULL CHECK (role IN ('owner', 'manager', 'viewer'))`
   - `created_at TEXT NOT NULL`
   - `PRIMARY KEY (store_id, user_id)`
6. **`store_addresses`** (watch-only address pool):
   - `id TEXT PRIMARY KEY`
   - `store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE`
   - `address TEXT NOT NULL` (canonical Bech32m)
   - `addr_hash TEXT NOT NULL` (64-hex)
   - `addr_version INTEGER NOT NULL CHECK (addr_version IN (1, 2))`
   - `label TEXT`
   - `status TEXT NOT NULL DEFAULT 'available' CHECK (status IN ('available', 'assigned', 'retired'))`
   - `assigned_invoice_id TEXT`
   - `created_at TEXT NOT NULL`
   - `UNIQUE (store_id, addr_hash)`
7. **`invoices`**:
   - `id TEXT PRIMARY KEY` (`inv_` + 24 URL-safe random hex chars, e.g., `inv_8f3a...`)
   - `store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE`
   - `order_id TEXT` (merchant external order ID)
   - `description TEXT`
   - `amount_grains INTEGER NOT NULL CHECK (amount_grains >= 5000)`
   - `received_grains INTEGER NOT NULL DEFAULT 0`
   - `confirmed_grains INTEGER NOT NULL DEFAULT 0`
   - `payment_address TEXT NOT NULL` (canonical Bech32m)
   - `payment_addr_hash TEXT NOT NULL` (64-hex)
   - `payment_addr_version INTEGER NOT NULL CHECK (payment_addr_version IN (1, 2))`
   - `payment_uri TEXT NOT NULL` (`scruple:<addr>?amount=<xsl>`)
   - `required_confirmations INTEGER NOT NULL`
   - `status TEXT NOT NULL DEFAULT 'new' CHECK (status IN ('new', 'processing', 'settled', 'expired', 'invalid'))`
   - `status_reason TEXT` (`underpaid`, `paid_after_expiry`, `double_spend_detected`, `overpaid`, etc.)
   - `double_spend_detected INTEGER NOT NULL DEFAULT 0`
   - `metadata_json TEXT NOT NULL DEFAULT '{}'`
   - `redirect_url TEXT`
   - `expires_at TEXT NOT NULL`
   - `paid_at TEXT`
   - `settled_at TEXT`
   - `created_at TEXT NOT NULL`, `updated_at TEXT NOT NULL`
8. **`invoice_payments`**:
   - `id TEXT PRIMARY KEY`
   - `invoice_id TEXT NOT NULL REFERENCES invoices(id) ON DELETE CASCADE`
   - `txid TEXT NOT NULL`
   - `out_index INTEGER NOT NULL`
   - `amount_grains INTEGER NOT NULL`
   - `confirmations INTEGER NOT NULL DEFAULT 0`
   - `block_height INTEGER`
   - `double_spend_detected INTEGER NOT NULL DEFAULT 0`
   - `first_seen_at TEXT NOT NULL`
   - `confirmed_at TEXT`
   - `updated_at TEXT NOT NULL`
   - `UNIQUE (invoice_id, txid, out_index)`
9. **`api_keys`**:
   - `id TEXT PRIMARY KEY`
   - `store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE`
   - `created_by_user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE`
   - `label TEXT NOT NULL`
   - `key_prefix TEXT NOT NULL` (first 12 chars, e.g., `sp_a1b2c3d4`)
   - `key_hash TEXT NOT NULL UNIQUE` (SHA-256 hex of full token)
   - `scopes_json TEXT NOT NULL` (JSON array of strings)
   - `last_used_at TEXT`
   - `revoked_at TEXT`
   - `created_at TEXT NOT NULL`
10. **`webhooks`**:
    - `id TEXT PRIMARY KEY`
    - `store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE`
    - `url TEXT NOT NULL`
    - `secret_encrypted TEXT NOT NULL` (AES-256-GCM encrypted random `whsec_...` secret)
    - `events_json TEXT NOT NULL` (JSON array of event names)
    - `enabled INTEGER NOT NULL DEFAULT 1`
    - `created_at TEXT NOT NULL`, `updated_at TEXT NOT NULL`
11. **`webhook_deliveries`**:
    - `id TEXT PRIMARY KEY` (`whd_` + 24 hex chars)
    - `webhook_id TEXT NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE`
    - `store_id TEXT NOT NULL REFERENCES stores(id) ON DELETE CASCADE`
    - `invoice_id TEXT REFERENCES invoices(id) ON DELETE SET NULL`
    - `event_type TEXT NOT NULL`
    - `payload_json TEXT NOT NULL`
    - `attempt INTEGER NOT NULL DEFAULT 0`
    - `max_attempts INTEGER NOT NULL DEFAULT 8`
    - `status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'succeeded', 'failed', 'dead'))`
    - `http_status INTEGER`
    - `response_body_snippet TEXT`
    - `error_message TEXT`
    - `next_retry_at TEXT`
    - `created_at TEXT NOT NULL`, `completed_at TEXT`
12. **`audit_logs`**:
    - `id INTEGER PRIMARY KEY AUTOINCREMENT`
    - `actor_user_id TEXT REFERENCES users(id) ON DELETE SET NULL`
    - `store_id TEXT REFERENCES stores(id) ON DELETE SET NULL`
    - `action TEXT NOT NULL`
    - `details_json TEXT NOT NULL DEFAULT '{}'`
    - `ip_address TEXT`
    - `created_at TEXT NOT NULL`

---

## 4. Invoice State Machine

```
         ┌──────────────────────────────────────────┐
         │                                          ▼
       [new] ──(received >= min_due)──► [processing] ──(confirmed >= min_due & confs >= req)──► [settled]
         │                                    │
    (now >= expires_at                  (now >= expires_at
     & received == 0)                    & tx dropped / underpaid)
         │                                    │
         ▼                                    ▼
     [expired] ──(late payment seen)──► [invalid]
         ▲                                    ▲
         └─────(0 < received < min_due ───────┘
                at expires_at)
```

Where `min_due = amount_grains.saturating_sub(store.underpayment_tolerance_grains)`.

### Transition Rules
1. **`new` -> `processing`**:
   - Triggered before `expires_at` when `received_grains >= min_due` (mempool or `< required_confirmations`).
   - Sets `paid_at = now` if null.
   - If `required_confirmations == 0` AND `!double_spend_detected`, transitions immediately to `settled` (recording both `invoice.processing` and `invoice.settled` or directly `invoice.settled` — specifically: set `paid_at` and `settled_at`, transition to `settled`, emit `invoice.settled`).
   - If `double_spend_detected == true`, 0-conf settlement is BLOCKED; invoice stays in `processing` with `status_reason = "double_spend_detected"` until `confirmations >= 1`.
2. **`processing` -> `settled`** (terminal):
   - Triggered when `confirmed_grains >= min_due` where `confirmed_grains` sums outputs from payments with `confirmations >= invoice.required_confirmations` (or `>= 1` if `double_spend_detected` was ever set).
   - Sets `settled_at = now`. If `received_grains > amount_grains`, sets `status_reason = "overpaid"`.
3. **`new` -> `expired`**:
   - Triggered when `now >= expires_at` and `received_grains == 0`.
4. **`new` -> `invalid`**:
   - Triggered when `now >= expires_at` and `0 < received_grains < min_due` (`status_reason = "underpaid"`).
5. **`expired` -> `invalid`** (late payment grace monitoring for 15 minutes after expiry):
   - If a payment arrives on an `expired` invoice's dedicated pool address after expiry, transitions to `invalid` with `status_reason = "paid_after_expiry"` so the merchant receives a webhook and can refund or manually honor.
6. **`processing` -> `invalid`**:
   - If an unconfirmed mempool transaction is dropped/evicted and `now >= expires_at` with `received_grains < min_due`, transitions to `invalid` (`status_reason = "payment_dropped"`).
7. **Every state transition**:
   - Persisted atomically in SQLite.
   - Broadcast on the in-memory `tokio::sync::broadcast` checkout event bus (immediately pushing SSE updates to open checkout tabs).
   - Enqueues `webhook_deliveries` rows for every enabled store webhook subscribed to `invoice.<new_status>`.

---

## 5. REST API Contract

### Conventions
- All timestamps are RFC 3339 UTC strings (`2026-12-06T02:00:00Z`).
- All monetary amounts are returned in BOTH atomic integer grains (`amount_grains: 150000000`) AND formatted decimal XSL strings (`amount_xsl: "1.5"`). Requests accept either `amount_grains` (integer) OR `amount_xsl` (decimal string, e.g. `"1.25"`), rejecting if both or neither are provided.
- Unified error envelope:
  ```json
  { "error": { "code": "INVOICE_NOT_FOUND", "message": "Invoice not found" } }
  ```

### Authentication & Scopes
- **Admin UI (`/api/admin/*`)**: HttpOnly cookie `scruplepay_session` + `X-CSRF-Token` header on all `POST`/`PUT`/`PATCH`/`DELETE` requests.
- **Merchant API (`/api/v1/*`) & MCP (`/mcp`)**: `Authorization: Bearer sp_<token>` (scoped to a single store). Authenticated store members via session cookie + CSRF may also call `/api/v1/stores/{store_id}/*`.
- **API Key Scopes**:
  - `store:read` — read store metadata, node/wallet summary
  - `invoices:read` — get/list invoices
  - `invoices:write` — create invoices
  - `webhooks:manage` — list/create/update/delete/test/redeliver webhooks
  - `mcp:access` — allow authenticating to `/mcp` (tool execution also checks the underlying domain scope above)

### 5.1 Public Endpoints (No Auth, Rate-Limited)
- `GET /api/v1/health` -> `{ status: "ok", version, node: { connected, synced, network, height, header_height, txindex } }`
- `GET /api/v1/openapi.json` -> OpenAPI 3.1 JSON document
- `GET /api/docs` -> Minimal self-contained interactive API docs HTML page
- `GET /api/v1/checkout/{invoice_id}` -> Public checkout payload:
  ```json
  {
    "id": "inv_...",
    "store_name": "Acme Shop",
    "brand_color": "#0f766e",
    "logo_url": null,
    "order_id": "ORD-1042",
    "description": "Mechanical Keyboard",
    "amount_grains": 250000000,
    "amount_xsl": "2.5",
    "received_grains": 0,
    "received_xsl": "0",
    "confirmed_grains": 0,
    "confirmed_xsl": "0",
    "remaining_grains": 250000000,
    "remaining_xsl": "2.5",
    "payment_address": "xsl1p...",
    "payment_uri": "scruple:xsl1p...?amount=2.5",
    "network": "mainnet",
    "status": "new",
    "status_reason": null,
    "confirmations": 0,
    "required_confirmations": 0,
    "double_spend_detected": false,
    "overpaid": false,
    "redirect_url": "https://shop.example.com/thanks",
    "expires_at": "2026-12-06T02:15:00Z",
    "server_time": "2026-12-06T02:00:05Z",
    "paid_at": null,
    "settled_at": null,
    "payments": [
      { "txid": "...", "amount_grains": 250000000, "amount_xsl": "2.5", "confirmations": 0, "double_spend_detected": false }
    ]
  }
  ```
- `GET /api/v1/checkout/{invoice_id}/events` -> `text/event-stream` (SSE):
  - Immediately sends an `event: invoice` with the full checkout JSON snapshot.
  - Emits `event: invoice` on any payment/confirmation/status change.
  - Emits `: keep-alive` comment every 15 seconds.

### 5.2 Merchant REST API (`/api/v1/...`)
- `GET /api/v1/stores/{store_id}` (`store:read`) -> Store info + pool availability summary (`available_addresses`, `low_pool_warning`, `wallet_mode`).
- `POST /api/v1/stores/{store_id}/invoices` (`invoices:write`):
  - Body: `{ amount_xsl?: "1.5", amount_grains?: 150000000, order_id?: string, description?: string, expiry_secs?: number, redirect_url?: string, metadata?: object }`
  - Returns `201 Created` with full `InvoiceResponse` including `checkout_url` (`{public_url}/i/{invoice_id}`).
- `GET /api/v1/stores/{store_id}/invoices` (`invoices:read`):
  - Query: `?status=new|processing|settled|expired|invalid&order_id=...&limit=50&offset=0`
  - Returns `{ items: InvoiceResponse[], total: number, limit: number, offset: number }`.
- `GET /api/v1/stores/{store_id}/invoices/{invoice_id}` (`invoices:read`) -> `InvoiceResponse` with `payments[]`.
- `GET /api/v1/stores/{store_id}/webhooks` (`webhooks:manage`)
- `POST /api/v1/stores/{store_id}/webhooks` (`webhooks:manage`) -> Body `{ url, events: string[], enabled?: bool }`. Returns webhook + plaintext `secret` **once on creation** (also retrievable/rotatable via dedicated `POST .../rotate-secret`).
- `PATCH /api/v1/stores/{store_id}/webhooks/{webhook_id}` (`webhooks:manage`)
- `DELETE /api/v1/stores/{store_id}/webhooks/{webhook_id}` (`webhooks:manage`)
- `GET /api/v1/stores/{store_id}/webhooks/{webhook_id}/deliveries` (`webhooks:manage`)
- `POST /api/v1/stores/{store_id}/webhooks/{webhook_id}/test` (`webhooks:manage`) -> Sends signed `webhook.test` event immediately and returns delivery record.
- `POST /api/v1/stores/{store_id}/webhooks/deliveries/{delivery_id}/redeliver` (`webhooks:manage`) -> Clones/requeues delivery immediately.

### 5.3 Admin & Auth API (`/api/admin/...`)
- **Bootstrap & Auth**:
  - `GET /api/admin/bootstrap-status` -> `{ needs_setup: bool, network: string }` (public)
  - `POST /api/admin/setup` -> Creates initial `admin` user + default store (only succeeds when `users` table is empty; returns `403` thereafter). Sets session cookie + returns `{ user, csrf_token }`.
  - `POST /api/admin/auth/login` -> `{ email, password }` -> Sets HttpOnly session cookie + returns `{ user, csrf_token }`.
  - `POST /api/admin/auth/logout` -> Deletes session, clears cookie.
  - `GET /api/admin/auth/me` -> Returns `{ user, csrf_token }`.
- **Users (Global `admin` role only)**:
  - `GET /api/admin/users`
  - `POST /api/admin/users` (`{ email, name, password, role }`)
  - `PATCH /api/admin/users/{user_id}` (`{ name?, role?, is_active?, password? }`)
  - `DELETE /api/admin/users/{user_id}` (prevents deleting self or last active admin)
- **Stores & Membership**:
  - `GET /api/admin/stores` (admins see all; regular users see stores they belong to)
  - `POST /api/admin/stores` (creator becomes `owner`)
  - `GET /api/admin/stores/{store_id}`
  - `PATCH /api/admin/stores/{store_id}` (owner/manager/admin)
  - `DELETE /api/admin/stores/{store_id}` (owner/admin)
  - `GET /api/admin/stores/{store_id}/members`
  - `POST /api/admin/stores/{store_id}/members` (`{ email, role }`, owner/admin)
  - `DELETE /api/admin/stores/{store_id}/members/{user_id}` (owner/admin)
- **Watch-Only Wallet Management**:
  - `GET /api/admin/stores/{store_id}/wallet` -> Mode, static address, pool counts (`available`, `assigned`, `retired`), low-pool warning, recent addresses.
  - `PUT /api/admin/stores/{store_id}/wallet` -> Switch `wallet_mode` (`address_pool` | `static_address`), set `static_address`, `low_pool_threshold`. Validates Bech32m checksum + active network match.
  - `POST /api/admin/stores/{store_id}/wallet/addresses` -> Bulk import `{ addresses: string[], label?: string, skip_seen_check?: bool }`. Returns `{ imported: number, skipped_duplicate: number, skipped_used_on_chain: number, invalid: [{ address, reason }] }`.
  - `DELETE /api/admin/stores/{store_id}/wallet/addresses/{address_id}` -> Retire/delete an unused `available` pool address.
- **API Keys**:
  - `GET /api/admin/stores/{store_id}/api-keys`
  - `POST /api/admin/stores/{store_id}/api-keys` (`{ label, scopes }`) -> Returns key metadata + raw `token` (`sp_...`) **once**.
  - `DELETE /api/admin/stores/{store_id}/api-keys/{key_id}` -> Revokes key.
- **Node Configuration & Status**:
  - `GET /api/admin/node/status` -> Live `NodeStatus` from Scruple node (height, header_height, synced, network, mempool, peers, txindex, dsproof_count, clock_skew_warnings, last_error).
  - `GET /api/admin/node/settings` (admin only) -> Current mode (`embedded`|`external`), `rpc_url`, `cookie_path`, `network`, `has_manual_token: bool`.
  - `PUT /api/admin/node/settings` (admin only) -> Update node connection settings and test connectivity immediately.
- **Dashboard Overview**:
  - `GET /api/admin/stores/{store_id}/stats` -> Total settled XSL, counts by status, recent invoices, pool health, webhook health.

---

## 6. Webhook Specification

### 6.1 Events
- `invoice.created`
- `invoice.processing`
- `invoice.settled`
- `invoice.expired`
- `invoice.invalid`
- `webhook.test`

### 6.2 Payload Envelope
```json
{
  "id": "whd_01a2b3c4d5e6...",
  "event": "invoice.settled",
  "created_at": "2026-12-06T02:06:12Z",
  "store_id": "uuid",
  "data": {
    "invoice": { "...": "full InvoiceResponse object" }
  }
}
```

### 6.3 HTTP Headers & Signature
- `Content-Type: application/json`
- `User-Agent: ScruplePay-Webhook/1.0`
- `X-ScruplePay-Event: <event_type>`
- `X-ScruplePay-Delivery: <delivery_id>`
- `X-ScruplePay-Timestamp: <unix_seconds>`
- `X-ScruplePay-Sig: sha256=<lowercase_hex(HMAC-SHA256(secret, "{timestamp}.{raw_body}"))>`

Merchants verify by checking `|now - timestamp| <= 300s` and comparing `HMAC-SHA256(secret, "{timestamp}.{raw_body}")` in constant time.

### 6.4 Delivery, Retry Schedule & SSRF Protection
- **Retry Schedule (8 attempts)**: Attempt 1 immediate (`0s`), then `+30s`, `+2m`, `+10m`, `+30m`, `+2h`, `+6h`, `+12h`. After attempt 8 fails, status becomes `dead`.
- **Success Criteria**: HTTP `2xx` status within `10s` timeout. Response body snippet truncated to 1 KB.
- **Redirects**: Disabled (`reqwest::redirect::Policy::none()`) to prevent redirect-based SSRF bypasses.
- **SSRF Protection**:
  - Only `http://` and `https://` schemes allowed (in production, `https://` recommended).
  - Resolve DNS hostnames via `tokio::net::lookup_host` before connecting AND validate every resolved IP against denylists: loopback (`127.0.0.0/8`, `::1`), RFC1918 private (`10/8`, `172.16/12`, `192.168/16`), link-local/cloud metadata (`169.254/16`, `fe80::/10`), ULA (`fc00::/7`), CGNAT (`100.64/10`), unspecified (`0.0.0.0/8`, `::`), multicast, broadcast, IPv4-mapped IPv6 equivalents.
  - Pin the validated resolved `SocketAddr` via `reqwest::ClientBuilder::resolve(...)` to prevent DNS rebinding (TOCTOU).
  - Local dev/test opt-in: `SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS=true` (default `false`).

---

## 7. MCP Server Specification

ScruplePay exposes a native **Model Context Protocol (MCP)** server over **Streamable HTTP** (`2025-03-26` JSON-RPC 2.0 specification) at `/mcp`.

### 7.1 Transport & Auth
- Endpoint: `POST /mcp` (returns `application/json` JSON-RPC 2.0 response; `202 Accepted` for notifications). `GET /mcp` returns `405 Method Not Allowed` (stateless request/response Streamable HTTP).
- Authentication: `Authorization: Bearer sp_<api_key>`. Key MUST include `mcp:access` scope; each tool invocation additionally checks the corresponding domain scope (`store:read`, `invoices:read`, `invoices:write`, `webhooks:manage`). The authenticated key scopes all tool calls to that key's `store_id`.
- JSON-RPC methods supported: `initialize`, `notifications/initialized`, `ping`, `tools/list`, `tools/call`.

### 7.2 Tools
> **Read-Only Ecash & Wallet Isolation:** All MCP tools are strictly scoped to the API key's `store_id` and surface ecash readiness, mint summaries, and invoice ecash payment details (`default_payment_method`, `ecash_enabled`, `onchain_enabled`, `paid_method`, `ecash`) cleanly alongside on-chain fields. API keys and MCP endpoints **never** expose ecash wallet seeds/notes, hot-wallet seeds, or outgoing send/melt capabilities.

| Tool Name | Required Scope | Inputs | Output |
| --- | --- | --- | --- |
| `get_store_info` | `store:read` | `{}` | Store details, `default_payment_method`, `ecash_enabled`, `onchain_enabled`, ecash mint count/readiness/balance, on-chain wallet mode & pool availability |
| `create_invoice` | `invoices:write` | `{ amount_xsl?: string, amount_grains?: int, order_id?: string, description?: string, expiry_secs?: int, redirect_url?: string, payment_methods?: ("ecash" \| "onchain")[], default_payment_method?: "ecash" \| "onchain" }` | Created invoice + `checkout_url` + ecash payment details (`ecash`) and/or nullable `payment_address` + `payment_uri` |
| `get_invoice` | `invoices:read` | `{ invoice_id: string }` | Invoice details, `default_payment_method`, `paid_method`, `ecash`, status, confirmations, ecash & on-chain payments |
| `list_invoices` | `invoices:read` | `{ status?: string, order_id?: string, limit?: int }` | Matching invoices list (including `paid_method` & payment method flags) + total |
| `get_node_and_wallet_status` | `store:read` | `{}` | Live Scruple node sync/height/network/txindex/dsproof status + store ecash mint readiness/balance & on-chain wallet pool counts |
| `list_webhooks` | `webhooks:manage` | `{}` | Store webhooks + recent delivery summary |
| `create_webhook` | `webhooks:manage` | `{ url: string, events: string[] }` | Created webhook + signing secret |
| `test_webhook` | `webhooks:manage` | `{ webhook_id: string }` | Delivery result (HTTP status, success/error) |

---

## 8. Security Architecture

1. **Zero Hardcoded Weak Secrets**:
   - Encryption master key (`32 bytes`) loaded from `SCRUPLEPAY_MASTER_KEY` (64-hex).
   - If unset, ScruplePay automatically generates a CSPRNG 32-byte key on first boot and writes it atomically to `<SCRUPLEPAY_DATA_DIR>/.master_key` with Unix mode `0600` (loaded on subsequent restarts). If the key file exists with invalid format, the server refuses to start.
2. **Encryption at Rest**: AES-256-GCM (random 96-bit nonce per encryption, stored as `v1:<base64(nonce || ciphertext)>`) for `webhooks.secret_encrypted`, `node_settings.rpc_token_encrypted`, `store_hot_wallets.master_seed_encrypted`, and `users.totp_*_secret_enc`. Per-store SIP-0002 ecash wallet files (`<data_dir>/ecash/<store_id>/wallet.json`) are encrypted using a store-specific key derived from `SCRUPLEPAY_MASTER_KEY` / `.master_key` (see Section 12.5).
3. **Password & Token Hygiene**:
   - Passwords hashed with Argon2id (`m=19456 KiB, t=2, p=1`, random 16-byte salt). Minimum password length 12 chars.
   - Session cookies (`32-byte` CSPRNG hex) and API keys (`sp_` + `32-byte` CSPRNG hex) are stored strictly as SHA-256 hashes in SQLite.
   - Cookie flags: `HttpOnly; SameSite=Lax; Path=/` (+ `Secure` automatically when `SCRUPLEPAY_PUBLIC_URL` starts with `https://` or `SCRUPLEPAY_SECURE_COOKIES=true`).
4. **CSRF Protection**: Every authenticated session has a unique 32-byte `csrf_token` returned on login / `/api/admin/auth/me`. All mutating cookie-authenticated requests MUST include matching `X-CSRF-Token` verified with `subtle::ConstantTimeEq`.
5. **Rate Limiting**: In-memory token-bucket rate limiter keyed by client IP:
   - Auth login / setup: `10 req / min`
   - Public checkout ecash redemption (`POST /api/v1/checkout/{invoice_id}/ecash`): `10 req / min` (plus bounded STARK proving semaphore of `4` concurrent proofs)
   - Heavy admin ecash wallet operations (`receive`, `consolidate`, `migrate`): `15 req / min`
   - Public checkout API & SSE connects: `120 req / min`
   - Merchant API & MCP: `300 req / min`
6. **Input, Header & URL Safety**:
   - `redirect_url` and `logo_url` validated to allow only `http://` or `https://` (blocks `javascript:`, `data:`, etc.).
   - Security response headers on all responses: `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: strict-origin-when-cross-origin`, `Content-Security-Policy` allowing self scripts/styles/images/connect.
   - Secret-bearing API responses (`/api/admin/setup`, `/ecash/init`, `/ecash/mints`, `/ecash/send`, `/wallet/hot/create`, `/wallet/hot/import`) additionally set `Cache-Control: no-store, private`.
   - Request body size limit: `1 MiB` via `tower_http::limit::RequestBodyLimitLayer`.

---

## 9. Deployment & Docker Architecture

- **Embedded Node (Default `docker compose up`)**:
  - `scruple-node`: Multi-stage Dockerfile building upstream `github.com/scruple-money/scruple` (`v0.0.2`, `cargo build --release --bin scruple --locked`), running as UID/GID `1000:1000`. Command:
    `scruple node --network ${SCRUPLE_NETWORK:-mainnet} --data-dir /data --p2p 0.0.0.0:${SCRUPLE_P2P_PORT:-18333} --rpc 0.0.0.0:${SCRUPLE_RPC_PORT:-18332} --rpc-cookie /cookie/.cookie --txindex`
  - P2P port exposed optionally (`18333`), RPC port (`18332`) stays **strictly internal** to the Docker network (never published to host).
  - `scruplepay`: Multi-stage Dockerfile (builds Svelte 5 `frontend/dist` + Rust release binary `scruplepay`; the `rust:1-bookworm` builder stage explicitly installs `git` and `ca-certificates` so `cargo build --release --locked` fetches pinned `scruple-mint` git crates cleanly from build context `.`), runs as UID/GID `1000:1000`, mounts shared `scruple-cookie:/cookie:ro` and persistent `scruplepay-data:/data`. Publishes HTTP port `${SCRUPLEPAY_PORT:-8080}`.
- **External Node Option**:
  - Run `docker compose -f docker-compose.external-node.yml up -d` (setting `SCRUPLE_NODE_MODE=external`, `SCRUPLE_RPC_URL=http://...`, `SCRUPLE_RPC_TOKEN=...` or mounting an external `.cookie` path) — or update node settings live in the Admin UI.
- **SIP-0002 Ecash Mint Wiring (`scruple-mint`)**:
  - Both `docker-compose.yml` and `docker-compose.external-node.yml` pass optional `SCRUPLE_MINT_URL` and `SCRUPLE_MINT_URLS` through to `scruple-pay` and configure `extra_hosts: ["host.docker.internal:host-gateway"]` so `scruple-pay` can connect to either an external HTTPS `scruple-mint` federation or a local/host `scruple-mint` (`http://host.docker.internal:<port>`, requiring `SCRUPLE_MINT_ALLOW_LOCAL=true` on `testnet`/`mainnet`; defaults to `true` on `devnet`). Mints are explicitly joined and allowlisted per store in Admin -> Wallet -> Ecash (or during initial setup via `SetupRequest.ecash_mint_url`).

---

## 10. Phase 2 Parallel Worker Ownership Boundaries

To enable parallel development with zero merge conflicts, files are strictly partitioned:

| Worker | Owned Paths (Exclusive Write) | Read-Only Shared Contracts |
| --- | --- | --- |
| `backend-scruple` | `backend/src/scruple/**` | `backend/Cargo.toml`, `backend/src/types.rs`, `backend/src/traits.rs`, `backend/src/error.rs`, `docs/ARCHITECTURE.md` |
| `backend-core` | `backend/src/db/**`, `backend/src/auth/**`, `backend/src/core/**`, `backend/src/webhooks/**`, `backend/src/mcp/**`, `backend/src/api/**`, `backend/src/main.rs` | `backend/Cargo.toml`, `backend/migrations/**`, `backend/src/config.rs`, `backend/src/types.rs`, `backend/src/traits.rs`, `backend/src/error.rs`, `docs/ARCHITECTURE.md` |
| `frontend` | `frontend/**` | `docs/ARCHITECTURE.md` |
| `devops` | `Dockerfile`, `docker/**`, `docker-compose.yml`, `.env.example`, `README.md`, `scripts/**` | `docs/ARCHITECTURE.md`, `backend/Cargo.toml`, `frontend/package.json` |

### Shared Contract Stability Rule
- `backend/Cargo.toml`, `backend/migrations/0001_initial_schema.sql`, `backend/src/lib.rs`, `backend/src/config.rs`, `backend/src/error.rs`, `backend/src/types.rs`, and `backend/src/traits.rs` are finalized in Phase 1 and MUST NOT be edited concurrently by multiple Phase 2 workers.
- `backend-scruple` implements `scruple::build_gateway(...) -> Arc<dyn ScrupleGateway>` plus `scruple::address::*` helpers declared in `backend/src/scruple/mod.rs`.
- `backend-core` consumes `Arc<dyn ScrupleGateway>` and `scruple::address::*` exclusively through their public signatures.

---

## 11. Phase 2 Addendum: Hot Wallet, Send/Receive & TOTP 2FA

This addendum freezes the cryptographic, database, RPC, REST API, and worker-ownership contracts for adding:
1. **Optional per-store Hot Wallet mode (`wallet_mode = 'hot_wallet'`) + full Wallet Send/Receive/Balance/Tx History** alongside existing Watch-Only Address Pool (`address_pool`) and Static / `v2` Multisig (`static_address`) modes — requiring **zero modifications** to upstream Scruple node software.
2. **TOTP 2FA (RFC 6238)** required for **login** (when enabled on the user account) and **mandatory on every hot-wallet coin send** (a user MUST have 2FA enabled and supply a valid, non-replayed 6-digit TOTP code on every spend).

### 11.1 Verified Upstream Scruple Protocol & Native Build Dependencies

Verified directly against upstream `scruple` (`v0.0.2`):

- **Crate & Native Build Deps**:
  - `sqisign-rs = "0.6"` (`0.6.1`) is **100% pure Rust** (`no_std`, `build = false`, zero C/CMake/GMP dependencies).
  - `blake3 = "1.5"`, `bip39 = "2"`, `rand_chacha = "0.3"`, `zeroize = { version = "1", features = ["derive"] }`, `sha1 = "0.10"`, `data-encoding = "2"` match upstream `scruple` (`randomx-rs` is NOT needed in ScruplePay).
  - `rust:1-bookworm` already ships `gcc`/`g++`/`make`; `devops-2` should verify `cmake`/`g++` availability only if any transitive crate requires it and confirm `cargo build --release --locked` succeeds cleanly in Docker.
- **Deterministic HD Derivation (`scruple::hd`)**:
  - 24-word English BIP-39 mnemonic (256-bit `OsRng` entropy) -> 64-byte master seed via `mnemonic.to_seed("")` (empty passphrase).
  - `child_seed = BLAKE3("scruple-hd-v1" || master_seed[64] || index.to_le_bytes()[4])` (32 bytes).
  - `rng = ChaCha20Rng::from_seed(child_seed)` -> `sqisign_rs::generate::<Level1>(&mut rng)` -> `(pk: [u8; 83], sk: Vec<u8>)`.
  - `addr_hash = BLAKE3("scruple-addr-v1" || pk[83])`.
  - **Index parity convention**: even indices (`0, 2, 4, ...`) are **receive** addresses; odd indices (`1, 3, 5, ...`) are **change** addresses. Initial creation derives index `0` immediately (`next_receive_index = 2`, `next_change_index = 1`).
  - **Key-storage invariant**: Only the AES-256-GCM encrypted 64-byte `master_seed` is stored in `store_hot_wallets`. Mnemonics are NEVER stored. Derived public keys & Bech32m addresses are cached in `hot_wallet_addresses` so polling/balance/invoice allocation never re-run slow SQIsign keygen. Secret keys are derived ephemerally into `Zeroizing<Vec<u8>>` ONLY during `build_and_sign_spend` and zeroized on drop.
- **Canonical Transaction Wire Format & Signing (`scruple::tx`)**:
  - Unsigned LEB128 canonical varints (matching `scruple/src/codec.rs`).
  - `Outpoint`: `varint(height) || varint(tx_index) || varint(out_index)`.
  - `Output`: `u8(addr_version) || [u8; 32](addr_hash) || varint(amount)`.
  - `TxAuth::SingleSig` (260 bytes fixed): `u8(1) || [u8; 83](pubkey) || [u8; 176](compressed_sig)`.
  - Unsigned body (`encode_body`): `u8(0)` (normal tx flag) || `varint(inputs.len())` || inputs || `varint(outputs.len())` || outputs.
  - Full tx (`encode`): `encode_body` || `varint(auth.len())` || auth entries.
  - **Mandatory canonical sorting (consensus rules)**:
    - `inputs`: strictly ascending by `Outpoint` `(height, tx_index, out_index)` (no duplicates).
    - `outputs`: non-decreasing by `(addr_version, addr_hash, amount)` (prevents change-position fingerprinting).
    - `auth`: deduplicated 1 entry per unique spent `(addr_version, addr_hash)`, strictly ascending by `(addr_version, addr_hash)`.
  - **Hashes**:
    - Non-malleable `txid = BLAKE3("scruple-txid-v1" || encode_body)`.
    - Reorg-safe `sighash = BLAKE3("scruple-sighash-v1" || txid || for u in spent_utxos { u.txid[32] || u.output.encode() })` (in the exact canonically sorted input order!).
    - Signing: `SigningKey::<Level1>::from_bytes(&sk)` -> `sk.sign(&sighash, &mut OsRng)` -> `sig.compress().to_bytes()` (176 bytes).
  - **Policy & Consensus Limits**:
    - `DUST_FLOOR_GRAINS = 5_000` (every output must be `>= 5_000`; change `< 5_000` is absorbed into fee and `used_change_output = false`).
    - `MIN_RELAY_FEE_PER_BYTE = 1` grain/byte (`fee >= exact_tx_bytes * fee_rate_grains_per_byte`).
    - `MAX_TX_SIZE_BYTES = 100_000`, `MAX_TX_IO = 1_024`.
    - Coinbase maturity enforced by node (`24` mainnet, `6` testnet, `2` devnet); `utxos` RPC returns `mature: bool` for each UTXO. Only `mature == true` and `addr_version == 1` UTXOs are spendable by a v1 hot wallet.
- **New Scruple Node RPC Wire Schemas (`ScrupleGateway`)**:
  - `utxos`:
    - Request: `{"method":"utxos","params":{"addr_hashes":["<64-hex>", ...]}}` (chunked `<= 1,000`, never omitted/null; empty input skips RPC).
    - Wire response: array of `{"outpoint":{"height":u64,"tx_index":u32,"out_index":u32},"utxo":{"txid":[u8;32],"output":{"addr_version":u8,"addr_hash":[u8;32],"amount":u64},"is_coinbase":bool},"mature":bool}`.
    - **Wire quirk**: `utxo.txid` and `utxo.output.addr_hash` are serialized as **JSON arrays of 32 integers (`[u8; 32]`)**, NOT hex strings! `RpcScrupleGateway::utxos` decodes `[u8; 32]` and normalizes both to 64-char lowercase hex in `NodeUtxo`.
  - `mempool`:
    - Request: `{"method":"mempool","params":{}}`.
    - Wire response: `{"count":usize,"bytes":usize,"txs":[{"txid":"...","fee":u64,"bytes":usize,"fee_per_byte":f64,"inputs":usize,"outputs":usize}]}`.
    - `RpcScrupleGateway::mempool_fee_rate` computes `MempoolStats { tx_count, total_bytes, min_fee_per_byte: 1, recommended_fee_per_byte }` (using median/75th-percentile `ceil(fee_per_byte)` when mempool exceeds 200 KB, else `MIN_RELAY_FEE_PER_BYTE = 1`).
  - `submit_tx`:
    - Request: `{"method":"submit_tx","params":{"tx_hex":"<hex>","fast_fluff":bool}}`.
    - Wire response: `{"txid":"<64-hex>","fee":u64,"bytes":usize,"fast_fluff":bool}`.

### 11.2 Database Migration `0002_hot_wallet_and_2fa.sql`

- `db::init_pool` executes `sqlx::migrate!` on a dedicated single connection with `foreign_keys(false)` and verifies `PRAGMA foreign_key_check` before opening the `foreign_keys(true)` runtime pool — safely rebuilding `stores` atomically inside sqlx's migration transaction with `CHECK (wallet_mode IN ('address_pool', 'static_address', 'hot_wallet'))` while preserving all existing rows and child FK references (`store_members`, `store_addresses`, `invoices`, `api_keys`, `webhooks`, `webhook_deliveries`, `audit_logs`).
- Extends `users` with:
  - `totp_enabled INTEGER NOT NULL DEFAULT 0 CHECK (totp_enabled IN (0, 1))`
  - `totp_secret_enc TEXT` (AES-256-GCM encrypted active Base32/hex secret)
  - `totp_pending_secret_enc TEXT` (AES-256-GCM encrypted unverified setup secret)
  - `totp_last_used_step INTEGER` (last accepted 30-sec RFC 6238 time-step for atomic anti-replay)
  - `totp_enabled_at TEXT`
- Adds tables:
  - `user_recovery_codes (id, user_id, code_hash, used_at, created_at)` — 10 hashed single-use login recovery codes.
  - `auth_challenges (token_hash, user_id, attempts, expires_at, consumed_at, ip_address, user_agent, created_at)` — 5-minute single-use 2FA login step tokens (max 5 failed attempts).
  - `store_hot_wallets (store_id, master_seed_encrypted, mnemonic_backed_up, next_receive_index, next_change_index, created_by_user_id, created_at, updated_at)`.
  - `hot_wallet_addresses (id, store_id, hd_index, is_change, address, addr_hash, pubkey_hex, label, assigned_invoice_id, created_at)`.
  - `wallet_broadcasts (id, store_id, txid, recipient_address, recipient_addr_hash, recipient_addr_version, amount_grains, fee_grains, change_grains, change_address, tx_bytes, fast_fluff, spent_outpoints_json, status, initiated_by_user_id, note, created_at, updated_at)`.

### 11.3 TOTP 2FA (RFC 6238) Contract & Endpoints

- **Algorithm**: HMAC-SHA1, 6 digits, 30-second period, ±1 step window (`-1, 0, +1`), 20-byte CSPRNG secret (`BASE32_NOPAD` in `otpauth://totp/ScruplePay:<email>?secret=<BASE32>&issuer=ScruplePay&algorithm=SHA1&digits=6&period=30`).
- **Atomic anti-replay**: Every TOTP verification MUST execute a conditional SQLite update `UPDATE users SET totp_last_used_step = ? WHERE id = ? AND totp_enabled = 1 AND (totp_last_used_step IS NULL OR totp_last_used_step < ?)` and require `rows_affected == 1`. Reusing a code from the same or earlier 30s window returns `401 TOTP_INVALID`.
- **Recovery codes**: 10 single-use codes formatted `XXXXX-XXXXX` from unambiguous 32-char alphabet (`ABCDEFGHJKLMNPQRSTUVWXYZ23456789`), stored as `SHA-256("scruplepay-recovery-v1:" || user_id || ":" || normalized_alnum_upper)`. Accepted for **login** (`/api/admin/auth/login/2fa`) and `/api/admin/account/2fa/disable`, **NEVER** accepted for `/wallet/send` (sending coins strictly requires a live 6-digit TOTP code!).

| Method & Path | Auth | Request Body | Response (`200`/`201`) |
| --- | --- | --- | --- |
| `POST /api/admin/auth/login` | Public (rate-limited) | `{ "email", "password" }` | If 2FA disabled: `{ "requires_2fa": false, "user": { ..., "totp_enabled": false }, "csrf_token" }` + `Set-Cookie`. If 2FA enabled: **no cookie**, `{ "requires_2fa": true, "challenge_token", "expires_in_secs": 300 }`. |
| `POST /api/admin/auth/login/2fa` | Public (rate-limited) | `{ "challenge_token", "code" }` (6-digit TOTP or recovery code) | Sets HttpOnly session cookie; returns `{ "user": { ..., "totp_enabled": true }, "csrf_token", "used_recovery_code": bool, "remaining_recovery_codes": i64 }`. |
| `GET /api/admin/auth/me` | Session | — | `{ "user": { ..., "totp_enabled": bool }, "csrf_token", "stores": [...] }`. |
| `GET /api/admin/account/2fa` | Session | — | `{ "totp_enabled": bool, "totp_enabled_at": string\|null, "remaining_recovery_codes": i64, "has_pending_setup": bool }`. |
| `POST /api/admin/account/2fa/setup` | Session + CSRF | `{}` | `{ "secret_base32", "otpauth_uri", "issuer": "ScruplePay", "account", "digits": 6, "period_secs": 30 }`. |
| `POST /api/admin/account/2fa/enable` | Session + CSRF | `{ "code": "123456" }` | `{ "totp_enabled": true, "recovery_codes": ["XXXXX-XXXXX", ...] }` (10 codes, shown ONCE). |
| `POST /api/admin/account/2fa/disable` | Session + CSRF | `{ "password", "code" }` | `{ "totp_enabled": false }`. |
| `POST /api/admin/account/2fa/recovery-codes/regenerate` | Session + CSRF | `{ "password", "code" }` (live TOTP) | `{ "recovery_codes": ["XXXXX-XXXXX", ...] }` (10 fresh codes, shown ONCE). |

### 11.4 Hot Wallet & Send/Receive API Contract

All endpoints live under `/api/admin/stores/{store_id}/wallet...` and require `AdminSession` (API keys can **never** create/import hot wallets or send coins).

| Method & Path | Store Role | Request Body | Response |
| --- | --- | --- | --- |
| `GET .../wallet` | Viewer+ | — | Existing `WalletResponse` + `hot_wallet_initialized: bool`, `hot_wallet_backed_up: bool`, `hot_wallet_next_receive_index: u32\|null`, `hot_wallet_next_change_index: u32\|null`, `hot_wallet_address_count: i64`. |
| `PUT .../wallet` | Owner / Admin + CSRF | `{ "wallet_mode": "address_pool" \| "static_address" \| "hot_wallet", ... }` | Updated `WalletResponse`. Switching to `hot_wallet` requires an initialized `store_hot_wallets` row. |
| `POST .../wallet/hot/create` | Owner / Admin + CSRF | `{ "activate": true }` (optional, default `true`) | `201`: `{ "mnemonic": "24 words...", "first_address", "addr_hash", "wallet_mode", "mnemonic_backed_up": false }`. Mnemonic returned ONCE, never stored. |
| `POST .../wallet/hot/import` | Owner / Admin + CSRF | `{ "mnemonic": "24 words...", "activate": true, "gap_limit": 20 }` | `201`: `{ "first_address", "discovered_receive_count", "discovered_change_count", "wallet_mode", "mnemonic_backed_up": true }`. Runs `seen_addresses` gap scan on even & odd indices. |
| `POST .../wallet/hot/confirm-backup` | Owner / Admin + CSRF | `{}` | `200`: `{ "mnemonic_backed_up": true }`. |
| `GET .../wallet/balance` | Viewer+ | — | `{ "wallet_mode", "can_send": bool, "confirmed_spendable_grains", "confirmed_spendable_xsl", "immature_grains", "immature_xsl", "unconfirmed_incoming_grains", "unconfirmed_incoming_xsl", "pending_outgoing_grains", "pending_outgoing_xsl", "total_grains", "total_xsl", "utxo_count", "spendable_utxo_count", "recommended_fee_per_byte" }`. Works for all 3 wallet modes (`can_send: true` only when hot wallet initialized). |
| `GET .../wallet/receive` | Viewer+ | — | `{ "wallet_mode", "current_address": string\|null, "current_addr_hash": string\|null, "payment_uri": string\|null, "can_generate": bool, "addresses": [ { "id", "hd_index": u32\|null, "address", "addr_hash", "label", "assigned_invoice_id", "created_at" } ] }`. |
| `POST .../wallet/receive` | Owner / Admin + CSRF | `{ "label": string\|null }` | `201` (hot wallet only): derives next unused even HD address via `spawn_blocking`, caches in `hot_wallet_addresses`, returns `{ "id", "hd_index", "address", "addr_hash", "label", "payment_uri", "created_at" }`. |
| `GET .../wallet/transactions` | Viewer+ | — | `{ "items": [ { "txid", "direction", "amount_grains": i64, "amount_xsl", "fee_grains", "fee_xsl", "block_height": u64\|null, "timestamp": u64\|null, "confirmations", "coinbase", "status", "recipient_address": string\|null, "note": string\|null } ] }`. |
| `POST .../wallet/estimate-fee` | Viewer+ | `{ "recipient_address", "amount_xsl"?: string, "amount_grains"?: u64, "fee_rate_grains_per_byte"?: u64 }` | `{ "tx_bytes", "fee_grains", "fee_xsl", "fee_rate_grains_per_byte", "input_count", "has_change", "change_grains", "change_xsl", "max_sendable_grains", "max_sendable_xsl" }`. |
| `POST .../wallet/send` | Owner / Admin + CSRF + **Mandatory 2FA** | `{ "recipient_address", "amount_xsl"?: string, "amount_grains"?: u64, "fee_rate_grains_per_byte"?: u64, "fast_fluff"?: bool, "note"?: string, "totp_code": "123456" }` | `201`: `{ "txid", "recipient_address", "amount_grains", "amount_xsl", "fee_grains", "fee_xsl", "change_grains", "change_xsl", "tx_bytes", "fast_fluff" }`. |

#### Hot-Wallet Invoice Allocation & Payment Watcher Behavior
- When `store.wallet_mode == 'hot_wallet'` and an invoice is created (REST API, Admin UI, or MCP):
  - First look for an unassigned, unused `hot_wallet_addresses` receive address (`is_change = 0 AND assigned_invoice_id IS NULL`) not already seen on-chain; if none available, derive a fresh even HD address via `tokio::task::spawn_blocking` outside the DB write transaction, verify unused via `seen_addresses`, then atomically cache it with `assigned_invoice_id = invoice.id`, increment `next_receive_index += 2`, and insert the invoice.
- `PaymentWatcher` automatically watches hot-wallet invoices (via `invoices.payment_addr_hash`) AND reconciles `wallet_broadcasts` rows (`status = 'broadcast'`) against confirmed `address_history` so confirmed outgoing txs move to `status = 'confirmed'` and release their pending-spent outpoint locks.
- Concurrent sends for the same store are serialized via an in-memory per-store async mutex map on `AppState` so two simultaneous sends cannot double-select the same UTXOs.

#### Phase 2 Error Codes
- `TOTP_REQUIRED` (`400`) — `totp_code` missing or malformed on send / 2FA verification.
- `TOTP_INVALID` (`401`) — wrong or replayed TOTP code / invalid recovery code.
- `TOTP_SETUP_REQUIRED` (`403`) — user attempted `/wallet/send` without 2FA enabled on their account.
- `TOTP_ALREADY_ENABLED` (`409`) — `/account/2fa/setup` called when 2FA is already enabled.
- `TOTP_NOT_PENDING` (`400`) — `/account/2fa/enable` called without a pending setup secret.
- `TOTP_NOT_ENABLED` (`400`) — disable or regenerate called when 2FA is not enabled.
- `AUTH_CHALLENGE_EXPIRED` (`401`) — missing, expired, consumed, or max-attempts-exceeded 2FA login challenge.
- `HOT_WALLET_ALREADY_EXISTS` (`409`) — store already has an initialized hot wallet.
- `HOT_WALLET_NOT_INITIALIZED` (`400`) — store does not have an initialized hot wallet.
- `INVALID_MNEMONIC` (`400`) — invalid BIP-39 recovery phrase.
- `INSUFFICIENT_FUNDS` (`400`) — insufficient mature, unspent, non-locked UTXOs for amount + fee.
- `AMOUNT_BELOW_DUST` (`400`) — amount `< 5,000` grains (`DUST_FLOOR_GRAINS`).

### 11.5 Phase B Parallel Worker Ownership Boundaries

| Worker | Owned Paths (Exclusive Write) | Frozen Shared Contracts (Read-Only in Phase B) |
| --- | --- | --- |
| `scruple-tx` | `backend/src/scruple/**` (`hd.rs`, `tx.rs`, `gateway.rs`, `rpc.rs`, `address.rs`, `mod.rs`) | `backend/Cargo.toml`, `backend/src/types.rs`, `backend/src/traits.rs`, `backend/src/error.rs`, `docs/ARCHITECTURE.md` |
| `core-wallet-2fa` | `backend/src/db/**`, `backend/src/auth/**`, `backend/src/core/**`, `backend/src/api/**`, `backend/src/mcp/**`, `backend/tests/**` | `backend/Cargo.toml`, `backend/migrations/**`, `backend/src/types.rs`, `backend/src/traits.rs`, `backend/src/scruple/{hd,tx,address}.rs`, `docs/ARCHITECTURE.md` |
| `ui-wallet-2fa` | `frontend/**` | `docs/ARCHITECTURE.md` |
| `devops-2` | `Dockerfile`, `README.md`, `docker-compose.yml`, `.env.example` | `docs/ARCHITECTURE.md`, `backend/Cargo.toml` |

#### Shared Contract Stability Rules (Phase B)
- `backend/Cargo.toml`, `Cargo.lock`, `backend/migrations/0002_hot_wallet_and_2fa.sql`, `backend/src/types.rs`, `backend/src/traits.rs`, and the public signatures in `backend/src/scruple/{hd,tx}.rs` are **frozen** in Phase A.
- `scruple-tx` implements the bodies of `scruple::hd::*`, `scruple::tx::*`, and `RpcScrupleGateway::{utxos, mempool_fee_rate, submit_tx}` plus unit tests and an ignored/runnable live devnet end-to-end spend test against a local `scruple` (`v0.0.2`) binary (`SCRUPLE_BIN`).
- `core-wallet-2fa` builds TOTP 2FA, login challenges, recovery codes, hot-wallet lifecycle, balance/receive/transactions/fee-estimate/2FA-enforced send, hot-wallet invoice allocation, watcher broadcast reconciliation, and full integration tests using the frozen `scruple::{hd,tx}` and `ScrupleGateway` contracts.
- `ui-wallet-2fa` builds the 2FA login challenge step, Account Security (2FA setup QR/URI, confirm, recovery codes modal, disable/regenerate), and full Wallet Send / Receive / Balance / Tx History + Hot Wallet Create (with 24-word backup confirmation) & Import UI strictly against Sections 11.3–11.4.


---

## 12. Phase 3 Addendum: SIP-0002 Ecash as Default Payment Method (`scruple-mint`)

This addendum locks the protocol, database, checkout, admin wallet, security, and environment configuration contracts that make **post-quantum SIP-0002 Ecash** (via external `scruple-mint` federations) the **default payment method** in ScruplePay, seamlessly coexisting with **On-Chain XSL**.

### 12.1 SIP-0002 v1.1 Protocol & Pure-Rust Crate Integration

ScruplePay integrates with `scruple-mint` (`github.com/scruple-money/scruple-mint`, SIP-0002 v1.1 — 100% pure Rust, zero C/C++ dependencies, 100% post-quantum). **Important: SIP-0002 is NOT Cashu** — there are no Cashu keysets or power-of-2 blind signatures:

- **Arbitrary-Amount Notes & STARK Spends**: Notes hold arbitrary integer grain amounts (`1 <= amount < 2^62`, `1 XSL = 100,000,000 grains`) hidden inside BLAKE3 commitments in depth-28 append-only Merkle trees (`2^28 = 268,435,456` leaves per `tree_id`, auto-rotating at 75% capacity), spent via **Winterfell FRI STARK proofs** (`suite_id = 0x01`, `<= 65,536` B raw) and `cm`-bound nullifiers.
- **BFT Federation Consensus & Attestations**: Federations consist of `N` guardians (`1..=15`) with strict BFT quorum `3M > 2N` (`FederatedXsl2Tiered`, e.g., 3-of-4 or 5-of-7) or `1-of-1` (`SingleNodeDev`). Each federation is uniquely identified by an immutable `federation_id = BLAKE3("scruple-ecash-fed-v1" || M || N || suite_id || sorted_guardian_descriptors)`. Every root/mint/swap response carries `>= M` NIST **FIPS-204 ML-DSA-65** guardian signatures over `EpochAttestation`, verified locally before funds are credited.
- **Bearer Token Wire Format (`TokenV1`)**:
  - `scashA<unpadded-base64url(payload || blake3_4byte_checksum)>` (~125–150 chars for 1 note).
  - Strict canonical LEB128 + EOF + 4-byte `BLAKE3("scruple-ecash-token-v1" || payload)` checksum enforced by `TokenV1::decode_string`.
  - Swap/melt limits: `1 <= inputs <= 4` (all within a single `in_tree_id`) and `<= 4` outputs (`MAX_SWAP_INPUTS = 4`, `MAX_SWAP_OUTPUTS = 4`).
  - Default `swap_fee_grains = 1` grain; L1 `DUST_FLOOR = 5,000` grains (enforced on L1 mint and melt quotes; default `min_melt_fee_reserve_grains = 5,000`).
- **Crate Wiring & Build Profile**:
  - `backend/Cargo.toml` pins `scruple-cash-core`, `scruple-cash-zk`, and `scruple-cash-wallet` (plus `scruple-mint-api` and `scruple-mint-fed` in `[dev-dependencies]` for live in-process HTTP E2E tests) via GitHub commit `rev` (`git = "https://github.com/scruple-money/scruple-mint.git", rev = "9833026ede8fb1286cd94a2a4328a334c9170764"`), so `cargo test --locked`, CI, and `docker build .` work standalone with no sibling repository checkout.
  - For local co-development against a sibling `../scruple-mint` checkout, use an untracked local `.cargo/config.toml` patch override:
    ```toml
    [patch."https://github.com/scruple-money/scruple-mint.git"]
    scruple-cash-core = { path = "../scruple-mint/crates/scruple-cash-core" }
    scruple-cash-zk = { path = "../scruple-mint/crates/scruple-cash-zk" }
    scruple-cash-wallet = { path = "../scruple-mint/crates/scruple-cash-wallet" }
    scruple-mint-api = { path = "../scruple-mint/crates/scruple-mint-api" }
    scruple-mint-fed = { path = "../scruple-mint/crates/scruple-mint-fed" }
    ```
  - Root `Cargo.toml` sets `opt-level = 3` under `[profile.dev.package.*]` for `winterfell`, `winter-prover`, `winter-math`, `winter-fri`, `winter-crypto`, `scruple-cash-zk`, and `blake3` so debug/test STARK proving runs in ~1.3s instead of ~25s.
- **Network Safety**: Wallets enforce strict `info.network == active_network` (`Mainnet` `xsl1...`, `Testnet` `txsl1...`, `Devnet` `dxsl1...`).

### 12.2 Ecash-as-Default Semantics & Checkout Flow

- **Payment Method Enum**: `PaymentMethod` is `"ecash" | "onchain"`.
- **Store Defaults**:
  - New stores default to `default_payment_method = "ecash"`, `ecash_enabled = true`, `onchain_enabled = true`.
  - Existing stores migrated by `0003_ecash.sql` receive `default_payment_method = 'ecash'`, `ecash_enabled = 1`, `onchain_enabled = 1`.
- **Invoice Creation (`core::invoice::create_invoice`)**:
  - Readiness checks:
    - **Ecash ready**: store has `>= 1` explicitly joined and enabled mint.
    - **On-chain ready**: store has an available `address_pool` address, a configured `static_address`, or an initialized `hot_wallet`.
  - **Sub-dust Ecash Support**: If `amount_grains < 5,000` (below L1 `DUST_FLOOR`), ScruplePay permits **ecash-only** invoices down to `amount_grains >= 2` (so `amount > swap_fee_grains = 1`) whenever ecash is ready; if only on-chain is requested or ready, creation fails with `AMOUNT_BELOW_DUST_FLOOR`.
  - **Ecash-Only Stores**: Stores with an enabled mint and no on-chain wallet configured can create invoices cleanly (`payment_address`, `payment_addr_hash`, `payment_addr_version`, and `payment_uri` are nullable).
  - **On-Chain-Only Backward Compatibility**: Stores with an on-chain wallet and no mint connected yet fall back cleanly to on-chain invoices.
  - **Dual-Rail Invoices**: When both rails are enabled and ready (and `amount_grains >= 5,000`), invoices expose both rails with `default_payment_method` set to the store's default (`"ecash"` by default). Callers may override per invoice with optional `payment_methods?: ("ecash" | "onchain")[]` and `default_payment_method?: "ecash" | "onchain"` on `CreateInvoiceRequest`.
- **Checkout Fee Policy & Settlement**:
  - Customer submits a `scashA...` bearer token via `POST /api/v1/checkout/{invoice_id}/ecash`.
  - Requirement: `total_in >= invoice.amount_grains` and `total_in > swap_fee_grains`. The merchant absorbs the swap fee (`net_grains = total_in - swap_fee_grains`, typically 1 grain) so customers send the exact invoice amount.
  - Underpayments (`total_in < invoice.amount_grains`) are **rejected BEFORE swapping**, leaving the customer's bearer token unspent.
  - On valid submission, ScruplePay immediately executes `POST /v1/swap` against the allowlisted federation, verifies `>= M` ML-DSA-65 guardian signatures over `EpochAttestation`, credits the newly minted merchant-owned note(s), atomically marks the invoice `settled` (`paid_method = "ecash"` — instant finality, zero L1 confirmations needed), broadcasts an SSE `event: invoice` update, and enqueues the `invoice.settled` webhook.

### 12.3 Database Migration `0003_ecash.sql`

Executed via the single-connection `foreign_keys(false)` migration path in `db::init_pool` followed by `PRAGMA foreign_key_check`:

1. **`stores` extensions**: Adds `default_payment_method TEXT NOT NULL DEFAULT 'ecash' CHECK (default_payment_method IN ('ecash', 'onchain'))`, `ecash_enabled INTEGER NOT NULL DEFAULT 1`, `onchain_enabled INTEGER NOT NULL DEFAULT 1`.
2. **`invoices` rebuild**: Makes `payment_address`, `payment_addr_hash`, `payment_addr_version`, and `payment_uri` nullable (supporting ecash-only invoices), relaxes `amount_grains CHECK (amount_grains >= 1)`, and adds `default_payment_method`, `ecash_enabled`, `onchain_enabled`, and `paid_method` (`'ecash' | 'onchain' | NULL`).
3. **New Tables**:
   - `store_ecash_mints`: Store's explicit mint allowlist (`store_id`, `federation_id`, `name`, `urls_json`, `enabled`, `is_primary`, `network`, `swap_fee_grains`, `min_melt_fee_reserve_grains`, `soft_balance_cap_grains`, `status`, `reserves_healthy`, `last_synced_at`, `last_error`, timestamps).
   - `invoice_ecash_payments`: Recorded ecash invoice redemptions (`id`, `invoice_id`, `store_id`, `federation_id`, `request_id`, `out_tree_id`, `leaf_index`, `gross_grains`, `fee_grains`, `net_grains`, `settled_at`).
   - `ecash_transactions`: Persistent merchant ecash ledger (since `scruple-cash-wallet`'s `WalletData` stores notes and pending WAL records rather than historical logs) recording `checkout_receive`, `checkout_unapplied`, `admin_receive`, `send_token`, `melt`, `mint`, `consolidate`, and `migrate` events with `invoice_id`, `federation_id`, gross/fee/net grains, `status`, `request_id`, `quote_id`, `l1_txid`, `memo`, `destination`, and timestamps.
4. **Background Watcher (`core::watcher`)**: Safely expires ecash-only invoices (with nullable `payment_addr_hash`) and polls pending melt quotes (`wallet.poll_melt`) to track `PENDING -> AWAITING_REFILL -> BROADCAST -> CONFIRMED | REFUNDED` and reconcile change/refund notes automatically.

### 12.4 Public Checkout, Store/Invoice/Stats & Admin Ecash Wallet API Contracts

#### Public Checkout Endpoints
- **`GET /api/v1/checkout/{invoice_id}`** (`CheckoutResponse`): Preserves existing fields (`payment_address: string | null`, `payment_uri: string | null`) and adds:
  - `default_payment_method: "ecash" | "onchain"`
  - `ecash_enabled: boolean`, `onchain_enabled: boolean`
  - `paid_method: "ecash" | "onchain" | null`
  - `ecash: CheckoutEcashInfo | null`:
    ```json
    {
      "enabled": true,
      "accepted_mints": [{ "federation_id": "<64-hex>", "name": "...", "urls": ["..."], "swap_fee_grains": 1 }],
      "amount_grains": 100000000,
      "amount_xsl": "1.00000000",
      "memo": "inv_...",
      "cli_command": "scruple-cash send --fed-id <64-hex> --amount 100000000 --memo inv_...",
      "payment_request_uri": "scruple-ecash:<64-hex>?amount=100000000&mint=...&memo=inv_..."
    }
    ```
  - Each entry in `payments[]` includes `payment_method: "ecash" | "onchain"`, `federation_id?: string | null`, and `fee_grains?: number | null`.
- **`POST /api/v1/checkout/{invoice_id}/ecash`** (public, dedicated `10 req/min/IP` rate limit + bounded `4`-permit STARK proving semaphore):
  - Request: `{ "token": "scashA..." }`
  - Response (`200`): `{ "invoice": CheckoutResponse, "receipt": { "federation_id", "request_id", "gross_grains", "gross_xsl", "fee_grains", "net_grains", "net_xsl", "settled_at" } }`
  - Structured error codes: `ECASH_INVALID_TOKEN`, `ECASH_UNTRUSTED_MINT`, `ECASH_LOCKED_TOKEN_UNSUPPORTED`, `ECASH_UNDERPAID`, `ECASH_TOKEN_ALREADY_SPENT`, `ECASH_TOKEN_PENDING`, `ECASH_NOT_ENABLED`, `ECASH_CONFLICT_AFTER_SWAP` (`409 Conflict`, when a mint swap succeeded but a concurrent state transition such as on-chain finality prevented settlement — the received funds are unconditionally logged as `checkout_unapplied` in `ecash_transactions` and the error includes the receipt ID), `INVOICE_NOT_PAYABLE`, `INVOICE_EXPIRED`.

#### Store, Invoice & Stats DTO Extensions
- **`StoreResponse`**: Adds `default_payment_method`, `ecash_enabled`, `onchain_enabled`, `ecash_mint_count`, `ecash_ready`, `ecash_balance_grains`, `ecash_balance_xsl`.
- **`CreateStoreRequest` / `UpdateStoreRequest`**: Optional `default_payment_method`, `ecash_enabled`, `onchain_enabled`.
- **`SetupRequest` / `AuthSessionResponse`**: Optional `ecash_mint_url?: string` on `SetupRequest` joins the specified mint during initial admin setup and returns the one-time 24-word `ecash_mnemonic?: string | null` (with `Cache-Control: no-store, private`). If joining fails, any freshly initialized `wallet.json` is rolled back (preserving the one-time mnemonic for retry) and `AuthSessionResponse` includes `ecash_setup_error?: string | null` so the setup UI warns the admin explicitly.
- **`InvoiceResponse`**: Adds `default_payment_method`, `ecash_enabled`, `onchain_enabled`, `paid_method`, `ecash: CheckoutEcashInfo | null`, and nullable `payment_address`, `payment_uri`.
- **`StoreStatsResponse`**: Adds `ecash_balance_grains`, `ecash_balance_xsl`, `ecash_mint_count`, `ecash_ready`, `settled_ecash_grains`, `settled_ecash_xsl`, `settled_onchain_grains`, `settled_onchain_xsl`, `settled_ecash_count`, `settled_onchain_count`.

#### Admin Ecash Wallet API (`/api/admin/stores/{store_id}/ecash/...`)
All endpoints require `AdminSession` (cookie + CSRF on mutations; never accessible via API keys or MCP). Secret-bearing responses (`init`, `mints`, `send`) set `Cache-Control: no-store, private`. Custody-altering mutations marked **2FA if enabled** require a live 6-digit TOTP code (via JSON `totp_code` or `X-TOTP-Code` header) whenever `user.totp_enabled == true` and emit `audit_logs` entries:

| Method & Path | Role / Auth | Request Body | Response |
| --- | --- | --- | --- |
| `GET .../ecash` | Store Member | — | `EcashWalletOverview`: `{ initialized, ecash_enabled, default_payment_method, default_mint_url, default_mint_urls, total_balance_grains, total_balance_xsl, total_unspent_notes, mints: EcashMintSummary[], notes_needing_consolidation, retired_tree_warning, can_spend, totp_enabled }` (`default_mint_url` joins all configured URLs by `"\n"`) |
| `POST .../ecash/init` | Owner + CSRF (+ **2FA if enabled** when `mnemonic` supplied) | `{ mnemonic?: string, totp_code?: string }` | `{ initialized: true, mnemonic?: string }` (24-word BIP-39 phrase returned once on fresh generation; `Cache-Control: no-store, private`) |
| `POST .../ecash/mints` | Owner + CSRF + **2FA if enabled** | `{ urls: string[], name?: string, soft_balance_cap_grains?: number, make_primary?: boolean, totp_code?: string }` | `{ mint: EcashMintSummary, mnemonic?: string }` (`Cache-Control: no-store, private`; rolls back fresh `wallet.json` on failure) |
| `PATCH .../ecash/mints/{federation_id}` | Owner + CSRF + **2FA if enabled** | `{ name?: string, enabled?: boolean, is_primary?: boolean, soft_balance_cap_grains?: number, totp_code?: string }` | `{ mint: EcashMintSummary }` |
| `DELETE .../ecash/mints/{federation_id}` | Owner + CSRF + **2FA if enabled** (`X-TOTP-Code`) | — | `{ deleted: true }` (refuses if unspent balance `> 0`) |
| `POST .../ecash/mints/{federation_id}/sync` | Owner / Manager + CSRF | `{}` | `{ mint: EcashMintSummary }` (syncs federation info, reserves health, note states, and `swap_fee_grains`; preserves previous `last_synced_at` and persists `last_error` on failure) |
| `POST .../ecash/receive` | Owner / Manager + CSRF (`15 req/min/IP`) | `{ token: string }` | `{ federation_id, gross_grains, gross_xsl, fee_grains, net_grains, net_xsl, transaction_id }` |
| `POST .../ecash/send` | Owner + CSRF + **Mandatory 2FA** | `{ federation_id, amount_grains, memo?, totp_code }` | `{ token, federation_id, amount_grains, amount_xsl, fee_grains, change_grains, transaction_id }` (`Cache-Control: no-store, private`; minimum `1` grain) |
| `POST .../ecash/melt` | Owner + CSRF + **Mandatory 2FA** | `{ federation_id, address, amount_grains, speed?: "batched" \| "immediate", totp_code }` | `{ quote_id, status, federation_id, amount_grains, amount_xsl, fee_reserve_grains, l1_txid, transaction_id }` |
| `POST .../ecash/mint-quote` | Owner + CSRF | `{ federation_id, amount_grains }` | `{ quote_id, address, amount_grains, amount_xsl, state, required_confirmations, expiry_unix }` |
| `POST .../ecash/mint-claim` | Owner + CSRF | `{ federation_id, quote_id }` (`quote_id` validated `1..=128` `[A-Za-z0-9_-]`) | `{ federation_id, quote_id, state, minted_grains, minted_xsl, transaction_id }` |
| `POST .../ecash/consolidate` | Owner + CSRF (`15 req/min/IP`) | `{ federation_id }` | `{ federation_id, inputs_merged, fee_grains, output_grains, output_xsl, transaction_id }` |
| `POST .../ecash/migrate` | Owner + CSRF (`15 req/min/IP`) | `{ federation_id }` | `{ federation_id, migrated_notes, migrated_grains, migrated_xsl, transaction_id }` |
| `GET .../ecash/transactions` | Store Member | — | `{ transactions: EcashTransactionResponse[] }` |

Where `EcashMintSummary` contains: `federation_id`, `name`, `urls`, `enabled`, `is_primary`, `network`, `status`, `balance_grains`, `balance_xsl`, `unspent_note_count`, `max_single_send_grains`, `max_single_send_xsl`, `swap_fee_grains`, `min_melt_fee_reserve_grains`, `soft_balance_cap_grains`, `retired_tree_grains`, `reserves_healthy`, `last_synced_at`, `last_error`.

### 12.5 Ecash Security Model & Operational Invariants

1. **Explicit Mint Allowlist (Prevents Rogue-Mint Theft)**: `scruple-cash-wallet::Wallet::receive()` auto-joins unknown federations referenced in a token's `gateway_url`. ScruplePay **strictly decodes `TokenV1::decode_string` first** and rejects any `token.fed_id` not present and enabled in the store's `store_ecash_mints` allowlist (`ECASH_UNTRUSTED_MINT`) BEFORE invoking `Wallet::receive()`.
2. **Strict Token Pre-Validation, Checkout DoS Hardening & Pre-Swap `/v1/checkstate`**:
   - `POST /api/v1/checkout/{invoice_id}/ecash` enforces a dedicated `10 req/min/IP` rate limit and a bounded STARK proving concurrency semaphore (`MAX_CONCURRENT_STARK_PROOFS = 4`).
   - Before contacting a mint, checkout and admin receive reject malformed/non-canonical tokens (`ECASH_INVALID_TOKEN`), duplicate `(tree_id, leaf_index)` / duplicate nullifiers, locked tokens (`note.lock_desc.is_some()` -> `ECASH_LOCKED_TOKEN_UNSUPPORTED`), empty or `> 4`-note tokens, mixed `tree_id` tokens, and underpayments (`total_in < invoice.amount_grains` -> `ECASH_UNDERPAID`, preserving the customer's unspent token).
   - Before acquiring the per-store write `Mutex<Wallet>`, allocating HD counters, saving `wallet.json`, or generating a STARK proof, ScruplePay queries the allowlisted mint's `/v1/checkstate` endpoint to reject already-spent (`ECASH_TOKEN_ALREADY_SPENT`) or in-flight (`ECASH_TOKEN_PENDING`) nullifiers in milliseconds. Definitive mint rejections (`4001`/`4002`) remove lingering `pending_receives` entries to prevent `wallet.json` bloat, and `InvalidSubtree` maps cleanly to `400 ECASH_INVALID_TOKEN`.
3. **Immediate Swap-on-Receipt, Shared Invoice Locks & Unconditional Post-Swap Ledger Persistence**:
   - Bearer `scashA...` tokens are never treated as paid prior to swapping because the sender knows each note's `secret`.
   - `pay_invoice_with_ecash`, `PaymentWatcher` invoice reconciliation/expiry, and `invalidate_invoice` share a bounded, auto-evicting `Weak<AsyncMutex<()>>` `InvoiceLocks` map (verifying invoice existence before locking to prevent unauthenticated memory DoS).
   - After executing `POST /v1/swap` (Winterfell FRI STARK proof) and verifying `>= M` NIST FIPS-204 ML-DSA-65 guardian signatures over `EpochAttestation`, ScruplePay **unconditionally persists** the `ecash_transactions` record (never rolling back received funds). If the invoice clock ticked past `expires_at` while locked, settlement still completes; if an extreme concurrent on-chain settlement already finalized the invoice, ScruplePay records `kind = 'checkout_unapplied'` and returns `409 ECASH_CONFLICT_AFTER_SWAP` with the receipt ID.
4. **Encrypted Per-Store Wallet Store, Atomic First-Join Rollback & WAL Crash Recovery**:
   - Each store's SIP-0002 wallet directory (`<data_dir>/ecash/<store_id>`, mode `0700`) and encrypted `wallet.json` (mode `0600`, encrypted with a store-specific key derived from `AppConfig.master_key`) are protected by per-store async init/open and mutation locks.
   - `recover_all_existing_wallets()` runs asynchronously in a background `tokio::spawn` task after `TcpListener::bind` (never blocking server startup), reconciling interrupted `wallet.json` operations and a pre-swap `consolidate_wal.json` crash-recovery WAL.
   - If the first `join_federation` fails (including optional mint join during `POST /api/admin/setup`, which surfaces `ecash_setup_error`), any freshly created `wallet.json` is deleted and evicted from cache so retrying cleanly generates and returns the one-time 24-word mnemonic.
5. **Strict Multi-Vector Mint & Guardian SSRF Protection**:
   - Outbound mint HTTP clients disable HTTP redirects (`reqwest::redirect::Policy::none()`).
   - `validate_mint_url` performs trailing-dot normalization and async DNS resolution + IP validation (reusing the webhook SSRF denylist for loopback, RFC1918, CGNAT, ULA, multicast, broadcast, unspecified, and IPv4-mapped private addresses).
   - Link-local and cloud metadata IPs (`169.254.0.0/16`, `fe80::/10`, `::ffff:169.254.0.0/112`) are **unconditionally blocked** in all modes.
   - Local/private `http://` mint URLs require `SCRUPLE_MINT_ALLOW_LOCAL=true` (defaults to `true` on `devnet`, `false` on `testnet` and `mainnet`, independent of `SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS`).
   - After `join_federation` and `sync_federation`, every `guardian_url` merged from `/v1/info` is validated against `validate_mint_url` before saving or calling `check_reserves_health`.
6. **Mandatory Spend/Melt 2FA, Custody-Altering 2FA Gating & Audit Logging**:
   - Outgoing `POST .../ecash/send` and `POST .../ecash/melt` (minimum `5,000` grains on L1 melts) **strictly require** store `owner` (or global `admin`) role + CSRF + a fresh, live 6-digit RFC 6238 TOTP code verified via atomic `totp_last_used_step` anti-replay (recovery codes are never accepted).
   - When `user.totp_enabled == true`, custody-altering ecash mutations — mnemonic import (`POST .../ecash/init` with `mnemonic`) and mint allowlist mutations (`POST / PATCH / DELETE .../ecash/mints`) — also require a live 6-digit TOTP code (`totp_code` in JSON or `X-TOTP-Code` header). All ecash wallet and mint mutations emit `audit_logs` entries.
   - Heavy admin ecash endpoints (`receive`, `consolidate`, `migrate`) are rate-limited at `15 req/min/IP`, and `claim_ecash_mint` validates `quote_id` (`1..=128` `[A-Za-z0-9_-]`) against path traversal.
7. **Secret Hygiene, Safe Integer Accounting & 4-Input Consolidation**:
   - Secret-bearing responses set `Cache-Control: no-store, private`; sensitive structs redact `Debug` output; mnemonics are wrapped in `Zeroizing<String>`.
   - All `u64` grain/fee/cap conversions use checked `i64::try_from` before mutating wallet state or SQLite; `store_ecash_mints.swap_fee_grains` refreshes on sync; dual-rail settlement accumulates `received_grains = received_grains + ?`.
   - Merchant mints default to a configurable `10,000 XSL` (`1,000,000,000,000` grains) soft balance cap, surface `notes_needing_consolidation` and `max_single_send_grains` (`MAX_SWAP_INPUTS = 4`), and provide 4-into-1 `POST .../ecash/consolidate` and sunsetting-tree `POST .../ecash/migrate`.
8. **Environment Configuration**: Optional `SCRUPLE_MINT_URL` (single guardian URL), `SCRUPLE_MINT_URLS` (comma-separated guardian URLs for multi-guardian BFT failover), and `SCRUPLE_MINT_ALLOW_LOCAL` (explicit local/private mint opt-in; defaults to `true` on `devnet`, `false` on `testnet`/`mainnet`) are loaded by `AppConfig`. All configured URLs from `SCRUPLE_MINT_URLS` and `SCRUPLE_MINT_URL` are deduplicated and surfaced in `EcashWalletOverview` as `default_mint_urls` (and newline-joined in `default_mint_url`) to streamline multi-guardian store onboarding without ever bypassing explicit store allowlisting.
