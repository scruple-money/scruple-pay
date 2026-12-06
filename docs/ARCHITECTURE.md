# ScruplePay Architecture Specification

ScruplePay is an open-source, self-hosted, non-custodial payment processor and hosted checkout server built exclusively for the **Scruple (`XSL` / `℈`)** cryptocurrency.

---

## 1. Design Principles & Tech Stack

- **Strictly Non-Custodial / Watch-Only**: Private keys and wallet seeds never touch the ScruplePay server. Payment reception uses pre-generated watch-only address pools or static/multisig cold addresses verified against a validating Scruple node.
- **Zero Modifications to Scruple Node Software**: Integrates exclusively with the upstream `scruple` validating node (`github.com/scruple-money/scruple`, pinned `v0.0.2`) over its native HTTP/1.1 JSON-RPC interface.
- **Minimal-Ops Self-Hosting**: Single Rust binary serves the REST API, SSE checkout event stream, MCP endpoint, webhook worker, chain watcher, AND the compiled Svelte 5 frontend bundle. SQLite in WAL mode eliminates external database operations. `docker compose up` brings up the entire stack (`scruple-node` + `scruplepay`).

### Stack Summary
| Layer | Choice | Notes |
| --- | --- | --- |
| Backend | Rust (`edition = "2021"`, `rustc 1.98+`), Axum `0.8`, Tokio `1` | Pure Rust, zero C++/SQIsign/RandomX build deps in ScruplePay itself |
| Database | SQLite via SQLx `0.8` | WAL mode, `foreign_keys = ON`, `busy_timeout = 5000ms`, embedded migrations |
| Frontend | Svelte 5 + Vite + TypeScript | Static build (`frontend/dist`) served by Axum with SPA fallback; offline `qrcode` rendering |
| Node | Upstream `scruple node` (`v0.0.2`) | Embedded Docker service or external node, `--txindex` enabled |
| Auth & Crypto | `argon2` (Argon2id), `aes-gcm` (AES-256-GCM), `hmac`/`sha2` (HMAC-SHA256), `subtle` | Constant-time checks, no hardcoded default secrets |
| Tooling | `cargo`, `npm` (not pnpm/bun), `docker compose` | Verified on local toolchain |

---

## 2. Scruple Protocol & Cold / Watch-Only Wallet Design

### 2.1 Scruple Currency Fundamentals
- **Ticker / Symbol**: `XSL` / `℈` (U+2108)
- **Atomic Unit**: `grains` — `1 XSL = 100,000,000 grains` (8 decimal places, stored as `i64` in SQLite / `u64` in domain logic, formatted as exact decimal strings in JSON & UI to avoid JS float precision loss).
- **Dust Floor**: `5,000 grains` (`0.00005 XSL`). Invoice creation rejects amounts below `5,000 grains`.
- **Block Time**: `300s` (5 minutes) on `mainnet`, `testnet`, and `devnet`.
- **Confirmations**: Default store setting = `1` confirmation (~5 min). Configurable from `0` (accepts 0-conf only when no double-spend proof exists) up to `12`.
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
   - `required_confirmations INTEGER NOT NULL DEFAULT 1` (range 0..12)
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
    "required_confirmations": 1,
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
| Tool Name | Required Scope | Inputs | Output |
| --- | --- | --- | --- |
| `get_store_info` | `store:read` | `{}` | Store details, wallet mode, pool availability, settings |
| `create_invoice` | `invoices:write` | `{ amount_xsl?: string, amount_grains?: int, order_id?: string, description?: string, expiry_secs?: int, redirect_url?: string }` | Created invoice + `checkout_url` + `payment_address` + `payment_uri` |
| `get_invoice` | `invoices:read` | `{ invoice_id: string }` | Invoice details, status, confirmations, payments |
| `list_invoices` | `invoices:read` | `{ status?: string, order_id?: string, limit?: int }` | Matching invoices list + total |
| `get_node_and_wallet_status` | `store:read` | `{}` | Live Scruple node sync/height/network/txindex/dsproof status + store wallet pool counts |
| `list_webhooks` | `webhooks:manage` | `{}` | Store webhooks + recent delivery summary |
| `create_webhook` | `webhooks:manage` | `{ url: string, events: string[] }` | Created webhook + signing secret |
| `test_webhook` | `webhooks:manage` | `{ webhook_id: string }` | Delivery result (HTTP status, success/error) |

---

## 8. Security Architecture

1. **Zero Hardcoded Weak Secrets**:
   - Encryption master key (`32 bytes`) loaded from `SCRUPLEPAY_MASTER_KEY` (64-hex).
   - If unset, ScruplePay automatically generates a CSPRNG 32-byte key on first boot and writes it atomically to `<SCRUPLEPAY_DATA_DIR>/.master_key` with Unix mode `0600` (loaded on subsequent restarts). If the key file exists with invalid format, the server refuses to start.
2. **Encryption at Rest**: AES-256-GCM (random 96-bit nonce per encryption, stored as `v1:<base64(nonce || ciphertext)>`) for `webhooks.secret_encrypted` and `node_settings.rpc_token_encrypted`.
3. **Password & Token Hygiene**:
   - Passwords hashed with Argon2id (`m=19456 KiB, t=2, p=1`, random 16-byte salt). Minimum password length 12 chars.
   - Session cookies (`32-byte` CSPRNG hex) and API keys (`sp_` + `32-byte` CSPRNG hex) are stored strictly as SHA-256 hashes in SQLite.
   - Cookie flags: `HttpOnly; SameSite=Lax; Path=/` (+ `Secure` automatically when `SCRUPLEPAY_PUBLIC_URL` starts with `https://` or `SCRUPLEPAY_SECURE_COOKIES=true`).
4. **CSRF Protection**: Every authenticated session has a unique 32-byte `csrf_token` returned on login / `/api/admin/auth/me`. All mutating cookie-authenticated requests MUST include matching `X-CSRF-Token` verified with `subtle::ConstantTimeEq`.
5. **Rate Limiting**: In-memory token-bucket rate limiter keyed by client IP:
   - Auth login / setup: `10 req / min`
   - Public checkout API & SSE connects: `120 req / min`
   - Merchant API & MCP: `300 req / min`
6. **Input & URL Safety**:
   - `redirect_url` and `logo_url` validated to allow only `http://` or `https://` (blocks `javascript:`, `data:`, etc.).
   - Security response headers on all responses: `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Referrer-Policy: strict-origin-when-cross-origin`, `Content-Security-Policy` allowing self scripts/styles/images/connect.
   - Request body size limit: `1 MiB` via `tower_http::limit::RequestBodyLimitLayer`.

---

## 9. Deployment & Docker Architecture

- **Embedded Node (Default `docker compose up`)**:
  - `scruple-node`: Multi-stage Dockerfile building upstream `github.com/scruple-money/scruple` (`v0.0.2`, `cargo build --release --bin scruple --locked`), running as UID/GID `1000:1000`. Command:
    `scruple node --network ${SCRUPLE_NETWORK:-mainnet} --data-dir /data --p2p 0.0.0.0:${SCRUPLE_P2P_PORT:-18333} --rpc 0.0.0.0:${SCRUPLE_RPC_PORT:-18332} --rpc-cookie /cookie/.cookie --txindex`
  - P2P port exposed optionally (`18333`), RPC port (`18332`) stays **strictly internal** to the Docker network (never published to host).
  - `scruplepay`: Multi-stage Dockerfile (builds Svelte 5 `frontend/dist` + Rust release binary `scruplepay`), runs as UID/GID `1000:1000`, mounts shared `scruple-cookie:/cookie:ro` and persistent `scruplepay-data:/data`. Publishes HTTP port `${SCRUPLEPAY_PORT:-8080}`.
- **External Node Option**:
  - Run `docker compose up scruplepay` (or set `SCRUPLE_NODE_MODE=external`, `SCRUPLE_RPC_URL=http://...`, `SCRUPLE_RPC_TOKEN=...` or mount external cookie path) — or update node settings live in the Admin UI.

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
