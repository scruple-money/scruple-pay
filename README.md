# ScruplePay

[![CI](https://img.shields.io/github/actions/workflow/status/scruple-money/scruple-pay/ci.yml?branch=main&label=CI)](https://github.com/scruple-money/scruple-pay/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-orange.svg?logo=rust)](backend/Cargo.toml)
[![Svelte 5](https://img.shields.io/badge/svelte-5-ff3e00.svg?logo=svelte)](frontend/package.json)
[![Docker](https://img.shields.io/badge/docker-ready-2496ed.svg?logo=docker)](Dockerfile)

[Architecture](docs/ARCHITECTURE.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Changelog](CHANGELOG.md) · [License](LICENSE)

Self-hosted payment processor and hosted checkout server for the **Scruple (`XSL` / `℈`)** cryptocurrency.

ScruplePay runs as a single Rust binary backed by SQLite (WAL mode) and a compiled Svelte 5 frontend, integrating with an embedded or external upstream `scruple` validating node (`v0.0.2`, unmodified). Choose strictly non-custodial **watch-only cold wallets** (zero private keys on the server) or an **optional per-store hot wallet** with 24-word BIP-39 HD auto-derivation, built-in Send/Receive, and mandatory TOTP 2FA protection.

## Features

- **Hosted Checkout (`/i/:id`)**: Offline QR rendering (`scruple:<addr>?amount=<xsl>`), copyable address and exact `XSL` amount, instant 0-conf settlement by default (configurable `0–12`), live Server-Sent Events (SSE) payment & confirmation updates, expiry countdown, double-spend warning, and automatic merchant redirect.
- **Three Flexible Wallet Modes (Per Store)**:
  - **Watch-Only Address Pool (Recommended Cold Wallet)**: Zero private keys on the server. Bulk-import pre-generated offline Bech32m (`xsl1p...` / `txsl1p...` / `dxsl1p...`) or legacy hex addresses; validates checksums, rejects previously seen on-chain/mempool addresses via `seen_addresses`, assigns one fresh address per invoice, and alerts on low pool counts.
  - **Watch-Only Static Address / Native `v2` Multisig Vault**: Zero private keys on the server. Receive directly into a single cold address (`xsl1p...`) or native M-of-N SQIsign multisig vault (`xsl1z...`), with automatic unique-amount conflict enforcement across concurrent invoices.
  - **Optional Hot Wallet (HD Auto-Derivation + Send/Receive)**: Create or import a 24-word BIP-39 Scruple HD wallet (SQIsign Round-3 Level 1) with automatic fresh receive-address derivation per invoice, AES-256-GCM encrypted master seed at rest, live balance breakdown, receive QR generator, transaction history, fee estimation, and 2FA-protected Send / Send Max sweeping.
- **TOTP Two-Factor Authentication (RFC 6238)**: Authenticator app setup (offline QR + Base32 secret), single-use recovery codes, atomic anti-replay protection, two-step login enforcement when enabled, and **strictly mandatory live TOTP verification on every hot-wallet coin send**.
- **Embedded or External Scruple Node**: One-command `docker compose up -d` boots an upstream validating `scruple node --txindex` alongside ScruplePay with shared cookie auth and internal-only RPC, or connect to an existing external node.
- **Merchant REST API & OpenAPI 3.1**: Scoped Bearer API keys (`sp_...`), exact integer `grains` (`1 XSL = 100,000,000 grains`) and decimal `XSL` string formatting, machine-readable spec at `/api/v1/openapi.json`, and interactive docs at `/api/docs`.
- **Signed Webhooks**: HMAC-SHA256 (`X-ScruplePay-Sig`), DNS-pinned SSRF protection, 8-attempt exponential backoff retries, delivery logs, test events, and one-click redelivery.
- **Native MCP Server (`/mcp`)**: Streamable HTTP JSON-RPC 2.0 endpoint allowing AI agents and integrations to create/inspect invoices, check store/node/wallet status, and manage webhooks with scoped API keys (never exposes wallet seeds or send capabilities).
- **Multi-User Admin Dashboard**: First-run admin bootstrap, Argon2id + HttpOnly session cookies + CSRF protection + TOTP 2FA, global admin/user roles, and per-store `owner`/`manager`/`viewer` access control.

---

## Quickstart (Docker Compose)

The default Compose stack builds and runs both the upstream Scruple validating node (`scruple-node`, pinned `v0.0.2`) and `scruple-pay`.

```bash
cp .env.example .env
# Edit .env to set SCRUPLEPAY_PUBLIC_URL (and SCRUPLE_NETWORK if using testnet/devnet)
docker compose up -d
```

1. Wait for both containers to become healthy (`docker compose ps`).
2. Open `http://localhost:8080` (or your configured `SCRUPLEPAY_PUBLIC_URL`) to complete first-run admin setup and create your initial store.
3. Configure your store wallet under **Store -> Wallet** (import watch-only addresses, set a static/multisig cold address, or create/import an optional hot wallet). If using a hot wallet, enable **TOTP 2FA** under **Account Security** (`/admin/security`) before sending coins.

> **Production HTTPS:** Place ScruplePay behind a TLS-terminating reverse proxy (Caddy, Nginx, or Traefik), set `SCRUPLEPAY_PUBLIC_URL=https://pay.example.com`, and set `SCRUPLEPAY_BIND_HOST=127.0.0.1` in `.env`. Session cookies automatically enable the `Secure` attribute whenever `SCRUPLEPAY_PUBLIC_URL` starts with `https://`.

### Default Ports & Volumes

| Component | Port / Volume | Exposure |
| --- | --- | --- |
| `scruple-pay` HTTP | `SCRUPLEPAY_BIND_PORT` (default `8080`) | Published to `SCRUPLEPAY_BIND_HOST` |
| `scruple-node` P2P | `SCRUPLE_P2P_PORT` (`18333` mainnet/devnet, `28333` testnet) | Published to `SCRUPLE_P2P_BIND` (disable with `SCRUPLE_NO_LISTEN=true`) |
| `scruple-node` RPC | `SCRUPLE_RPC_PORT` (`18332` mainnet/devnet, `28332` testnet) | **Internal Docker bridge only — never published to host** |
| `scruple-node-data` | `/data` on `scruple-node` | Persistent chain DB (`chain.redb`), txindex, peers |
| `scruple-cookie` | `/cookie` (RW on `scruple-node`, RO on `scruple-pay`) | Shared mode-`0600` RPC `.cookie` (both containers run as UID/GID `1000:1000`) |
| `scruplepay-data` | `/data` on `scruple-pay` | SQLite database (`scruplepay.db`) and auto-generated `.master_key` (`0600`) |

---

## Wallet Modes

Scruple uses post-quantum SQIsign (`sqisign-rs`), which has no homomorphic xpub or view-key derivation, and `scruple node` deliberately exposes zero wallet RPCs. ScruplePay supports three per-store wallet modes so you can match your exact security model:

| Mode | Private Keys on Server | Unique Address per Invoice | Built-in Send / Sweep | Best For |
| --- | --- | --- | --- | --- |
| `address_pool` | **None (Cold / Watch-Only)** | Yes (from pre-imported pool) | No | Production stores prioritizing cold-storage security |
| `static_address` | **None (Cold / Watch-Only)** | No (unique amount per active invoice) | No | Treasury / native `v2` M-of-N multisig vaults & low concurrency |
| `hot_wallet` | **AES-256-GCM Encrypted Seed** | Yes (automatic BIP-39 HD derivation) | Yes (**Owner + 2FA required**) | Zero-maintenance address derivation & operational balances |

### Mode 1: Watch-Only Address Pool (Recommended Cold Wallet)

Zero private keys or seeds ever touch the server. Generate a batch of receiving addresses on an offline or separate device using the official `scruple` CLI (or Scruple GUI / Android):

```bash
# 1. Create an encrypted HD wallet on your cold/merchant machine (back up the 24-word mnemonic!)
scruple wallet new --wallet merchant.json --encrypt

# 2. Derive additional fresh receiving addresses (repeat as many times as needed, e.g. 50-200)
for i in $(seq 1 50); do
  scruple wallet new --wallet merchant.json
done

# 3. Export checksummed Bech32m addresses (use --network testnet or devnet if applicable)
scruple wallet list --network mainnet --wallet merchant.json
```

Paste the resulting `xsl1p...` addresses (newline- or comma-separated) into **Admin -> Wallet -> Import Addresses**. ScruplePay verifies every Bech32m checksum and network prefix, checks `seen_addresses` on your node to skip any address already seen on-chain or in the mempool, and assigns one unique address per invoice. The dashboard warns when available addresses drop to or below `low_pool_threshold` (default `20`).

### Mode 2: Watch-Only Static Address or Native `v2` Multisig Vault

Zero private keys or seeds touch the server. For treasury/cold-vault setups or low-concurrency checkouts, switch the store wallet mode to `static_address` and enter either a single cold `v1` address (`xsl1p...`) or a native `v2` M-of-N SQIsign multisig address (`xsl1z...`):

```bash
# Each cosigner exports their 83-byte SQIsign public key hex (166 hex chars)
scruple wallet pubkey --wallet cosigner1.json
scruple wallet pubkey --wallet cosigner2.json
scruple wallet pubkey --wallet cosigner3.json

# Derive a canonical 2-of-3 Bech32m multisig address
scruple multisig address \
  --network mainnet \
  --threshold 2 \
  --pubkey <pubkey1_hex> \
  --pubkey <pubkey2_hex> \
  --pubkey <pubkey3_hex>
```

Paste the resulting `xsl1z...` address into **Admin -> Wallet -> Static Address**. To guarantee unambiguous payment attribution, ScruplePay rejects concurrent active invoices on the same static address that share an identical `amount_grains` (`409 Conflict`, `STATIC_ADDRESS_AMOUNT_CONFLICT`).

### Mode 3: Optional Hot Wallet (BIP-39 HD Auto-Derivation + Send/Receive)

For stores that want automatic infinite address derivation and built-in coin management without manually refilling an address pool, a store `owner` (or global `admin`) can initialize a per-store **Hot Wallet** under **Admin -> Wallet**:

- **Create or Import**:
  - **Create New Hot Wallet**: Generates a fresh 24-word English BIP-39 recovery phrase (`scruple v0.0.2` HD-compatible: `BLAKE3("scruple-hd-v1" || master_seed || index_u32_le)` -> `ChaCha20Rng` -> SQIsign Round-3 Level 1). The 24-word phrase is shown **once** and never stored in plaintext — write it down offline before dismissing.
  - **Import Existing Seed**: Paste an existing BIP-39 Scruple recovery phrase; ScruplePay runs a `seen_addresses` gap scan across receive (even indices `0, 2, 4...`) and change (odd indices `1, 3, 5...`) paths to restore address indexes automatically.
- **Automatic Invoice Derivation**: Every new invoice created via the Admin UI, REST API, or MCP automatically derives and assigns the next unused even HD receive address.
- **Built-in Balance, Receive, History & Send**:
  - **Balance**: Live breakdown of confirmed spendable, unconfirmed incoming/outgoing, and immature coinbase `XSL`, plus recommended mempool fee rate (`gr/B`).
  - **Receive**: View or generate fresh HD receive addresses with offline `scruple:<addr>` QR codes.
  - **Transaction History**: Combined on-chain/mempool history across all derived receive and change addresses alongside recorded outgoing broadcasts.
  - **Send / Sweep (Owner + TOTP 2FA Required)**: Send an exact `XSL` amount or **Send Max** (sweep funds to cold storage) with canonical consensus sorting, dust/fee validation (`5,000 grains` dust floor, `>= 1 gr/B` relay fee), SQIsign Level 1 signing, and per-store concurrency locking so simultaneous sends cannot double-select UTXOs.
- **Key Storage & Isolation**: Only the 64-byte master seed is persisted, encrypted at rest with **AES-256-GCM**. Derived public keys and Bech32m addresses are cached in SQLite so polling never runs keygen, and signing secret keys are derived ephemerally into zeroized memory (`zeroize`) only during spend signing. API keys and MCP endpoints can **never** create/import hot wallets or send coins.

---

## Two-Factor Authentication (TOTP 2FA)

ScruplePay includes built-in **RFC 6238 TOTP 2FA** (HMAC-SHA1, 6 digits, 30-second window, ±1 step clock drift tolerance) compatible with standard authenticator apps (Aegis, 1Password, Authy, Google Authenticator, etc.).

- **Setup (`/admin/security`)**: Generate a 2FA secret, scan the offline `otpauth://totp/ScruplePay:...` QR code (or copy the Base32 key), and confirm with a live 6-digit code. Upon enabling, ScruplePay generates **single-use recovery codes** shown **once** and stored strictly as SHA-256 hashes.
- **Login Enforcement**: When 2FA is enabled on an account, `POST /api/admin/auth/login` returns a short-lived two-step challenge instead of a session cookie. Complete sign-in with either a 6-digit authenticator code or a single-use recovery code.
- **Mandatory for Hot-Wallet Sends**: Sending funds from a store hot wallet **strictly requires** the store `owner` (or global `admin`) to have 2FA enabled and supply a fresh, live 6-digit TOTP code on every send. Recovery codes are accepted for login and disabling 2FA, but are **never** accepted to authorize coin sends.
- **Atomic Anti-Replay**: Each accepted 30-second TOTP step is recorded atomically in SQLite, preventing the same 6-digit code from being replayed within the same or earlier time window.
- **Manage / Regenerate**: Disabling 2FA or regenerating recovery codes requires both your current password and valid 2FA verification.

---

## External Scruple Node Setup

If you already operate a validating Scruple node (must be started with `--txindex`, which is mutually exclusive with `--prune`), use the standalone external-node Compose file instead of running `scruple-node`:

```bash
# Configure SCRUPLE_NETWORK, SCRUPLE_RPC_URL, and SCRUPLE_RPC_TOKEN (or mount .cookie) in .env
docker compose -f docker-compose.external-node.yml up -d
```

- **Cookie File (Recommended when node is on the same host):** Mount your node's `.cookie` read-only into `/cookie/.cookie:ro` (readable by UID/GID `1000:1000`) and set `SCRUPLE_RPC_COOKIE_PATH=/cookie/.cookie`. ScruplePay automatically re-reads the `.cookie` file and retries once on HTTP `401` whenever the node restarts.
- **Static Token:** Set `SCRUPLE_RPC_TOKEN=<64-hex-cookie>` in `.env` or configure/test the connection live under **Admin -> Node Settings** (stored AES-256-GCM encrypted in SQLite).

---

## REST API Quickstart

Create a store-scoped API key in **Admin -> API Keys**. Available scopes:

- `store:read` — read store metadata, wallet pool summary, and node status
- `invoices:read` — fetch and list invoices
- `invoices:write` — create invoices
- `webhooks:manage` — create, update, delete, test, and redeliver webhooks
- `mcp:access` — authenticate to `POST /mcp` (tools also enforce their domain scopes)

Interactive API docs are served at `GET /api/docs` and the OpenAPI 3.1 schema at `GET /api/v1/openapi.json`.

### Create an Invoice

Specify either `amount_xsl` (exact decimal string, up to 8 decimals) OR `amount_grains` (integer, minimum dust floor `5000` grains = `0.00005 XSL`):

```bash
curl -sS -X POST "http://localhost:8080/api/v1/stores/${STORE_ID}/invoices" \
  -H "Authorization: Bearer sp_your_api_key_here" \
  -H "Content-Type: application/json" \
  -d '{
    "amount_xsl": "2.5",
    "order_id": "ORD-1042",
    "description": "Mechanical Keyboard",
    "expiry_secs": 900,
    "redirect_url": "https://shop.example.com/orders/ORD-1042/thanks"
  }'
```

Redirect the customer to the returned `checkout_url` (`{SCRUPLEPAY_PUBLIC_URL}/i/{invoice_id}`).

### Check Invoice Status

```bash
curl -sS "http://localhost:8080/api/v1/stores/${STORE_ID}/invoices/${INVOICE_ID}" \
  -H "Authorization: Bearer sp_your_api_key_here"
```

Invoice statuses: `new` -> `processing` (mempool / confirming) -> `settled` (settled immediately at 0-conf by default, or once `required_confirmations` is reached), `expired`, or `invalid` (`underpaid`, `paid_after_expiry`, `payment_dropped`).

---

## Webhook Verification (HMAC-SHA256)

ScruplePay signs every webhook delivery (`invoice.created`, `invoice.processing`, `invoice.settled`, `invoice.expired`, `invoice.invalid`, `webhook.test`) with the endpoint's `whsec_...` secret.

### Headers

- `X-ScruplePay-Event`: event type (e.g. `invoice.settled`)
- `X-ScruplePay-Delivery`: unique delivery ID (`whd_...`)
- `X-ScruplePay-Timestamp`: Unix timestamp in seconds
- `X-ScruplePay-Sig`: `sha256=<lowercase_hex(HMAC-SHA256(secret, "{timestamp}.{raw_body}"))>`

### Retry Schedule

Up to 8 attempts: immediate (`0s`), `+30s`, `+2m`, `+10m`, `+30m`, `+2h`, `+6h`, `+12h`. HTTP `2xx` within `10s` succeeds; redirects are disabled and DNS targets are validated against private/loopback/metadata IP ranges.

### Verification Example (Node.js)

```js
import crypto from "node:crypto";

export function verifyScruplePayWebhook(rawBody, headers, secret, maxSkewSecs = 300) {
  const ts = headers["x-scruplepay-timestamp"];
  const sig = headers["x-scruplepay-sig"];
  if (!ts || !sig || !sig.startsWith("sha256=")) return false;

  const now = Math.floor(Date.now() / 1000);
  if (Math.abs(now - Number(ts)) > maxSkewSecs) return false;

  const expected = crypto
    .createHmac("sha256", secret)
    .update(`${ts}.${rawBody}`)
    .digest("hex");

  const actual = sig.slice("sha256=".length);
  const a = Buffer.from(actual, "hex");
  const b = Buffer.from(expected, "hex");
  return a.length === b.length && crypto.timingSafeEqual(a, b);
}
```

### Verification Example (Python)

```python
import hashlib
import hmac
import time


def verify_scruplepay_webhook(raw_body: bytes, headers: dict, secret: str, max_skew: int = 300) -> bool:
    ts = headers.get("X-ScruplePay-Timestamp") or headers.get("x-scruplepay-timestamp")
    sig = headers.get("X-ScruplePay-Sig") or headers.get("x-scruplepay-sig")
    if not ts or not sig or not sig.startswith("sha256="):
        return False
    if abs(int(time.time()) - int(ts)) > max_skew:
        return False

    signed_payload = f"{ts}.".encode("utf-8") + raw_body
    expected = hmac.new(secret.encode("utf-8"), signed_payload, hashlib.sha256).hexdigest()
    return hmac.compare_digest(sig.removeprefix("sha256="), expected)
```

---

## MCP Server (Streamable HTTP)

ScruplePay exposes a native Model Context Protocol server at `POST /mcp` (JSON-RPC 2.0 Streamable HTTP). Generate an API key with `mcp:access` plus the domain scopes you want to grant (`store:read`, `invoices:read`, `invoices:write`, `webhooks:manage`).

### Client Configuration Example

```json
{
  "mcpServers": {
    "scruplepay": {
      "type": "http",
      "url": "https://pay.example.com/mcp",
      "headers": {
        "Authorization": "Bearer sp_your_mcp_api_key_here"
      }
    }
  }
}
```

### Exposed MCP Tools

| Tool | Required Scope | Purpose |
| --- | --- | --- |
| `get_store_info` | `store:read` | Store configuration, wallet mode, and address pool counts |
| `create_invoice` | `invoices:write` | Create a new invoice and return `checkout_url`, `payment_address`, and `payment_uri` |
| `get_invoice` | `invoices:read` | Fetch invoice status, confirmations, and detected payments |
| `list_invoices` | `invoices:read` | Filter and list store invoices by status or `order_id` |
| `get_node_and_wallet_status` | `store:read` | Live Scruple node sync/height/network/dsproofs + wallet pool health |
| `list_webhooks` | `webhooks:manage` | List store webhooks and delivery summary |
| `create_webhook` | `webhooks:manage` | Register a webhook endpoint and return its signing secret |
| `test_webhook` | `webhooks:manage` | Dispatch a signed `webhook.test` event immediately |

---

## Security Model

- **Watch-Only Cold Storage vs. Optional Hot Wallet**:
  - Watch-only modes (`address_pool` and `static_address` / `v2` multisig) keep **zero private keys on the server**, so a server compromise cannot spend funds.
  - The optional `hot_wallet` mode stores only the AES-256-GCM encrypted 64-byte master seed (never the mnemonic), derives signing keys ephemerally into zeroized memory, and requires store `owner` / `admin` access plus live TOTP 2FA on every send. Keep only operational balances in a hot wallet and periodically sweep excess funds to cold storage or a `v2` multisig vault.
- **Critical Backups (Hot Wallet Users)**:
  - **Back up your 24-word BIP-39 recovery phrase offline**: Displayed once on hot-wallet creation and never stored on the server. Keep an offline paper or metal backup so you can always recover funds in ScruplePay or the upstream `scruple` CLI (`v0.0.2`).
  - **Back up `.master_key` / `SCRUPLEPAY_MASTER_KEY`**: If `SCRUPLEPAY_MASTER_KEY` is unset, ScruplePay generates a 32-byte CSPRNG key on first boot into `<SCRUPLEPAY_DATA_DIR>/.master_key` (`0600`) and refuses to start if malformed. Losing this master key makes AES-256-GCM encrypted hot-wallet seeds, TOTP 2FA secrets, webhook secrets, and external node RPC tokens in `scruplepay.db` unreadable — always back up `SCRUPLEPAY_MASTER_KEY` (or `.master_key`) securely alongside your database and offline 24-word seed.
- **Encryption at Rest**: Hot-wallet master seeds, TOTP 2FA secrets, webhook signing secrets, and external node RPC tokens are encrypted with AES-256-GCM using a unique random 96-bit nonce per value.
- **Session, 2FA & Credential Hygiene**: Argon2id password hashing (minimum 12 characters), SHA-256 hashed session tokens, API keys, and single-use 2FA recovery codes in SQLite, atomic TOTP anti-replay protection, `HttpOnly; SameSite=Lax` cookies (+ `Secure` on HTTPS), constant-time `X-CSRF-Token` validation on mutating admin routes, and per-IP token-bucket rate limiting. API keys and MCP endpoints can never access wallet seeds or send coins.
- **SSRF Protection**: Webhook URLs are DNS-resolved prior to connection, verified against loopback/RFC1918/link-local/CGNAT/ULA/metadata denylists, IP-pinned on the HTTP client to prevent DNS rebinding, and sent with redirects disabled (`SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS=true` opts out for local dev only).
- **Zero-Confirmation & Double-Spend Protection**: New stores default to `required_confirmations = 0` for instant settlement backed by Scruple's FSS-RBF mempool policy and `dsproofs` monitoring. Invoices with `double_spend_detected` are never allowed to settle at 0-conf and require at least 1 on-chain confirmation; merchants can raise `required_confirmations` (`1–12`) per store for high-value orders.
- **Container Hardening**: Both containers run as non-root UID/GID `1000:1000` with `cap_drop: [ALL]` and `no-new-privileges:true`, and the node RPC port is never published outside the internal Docker bridge network.

---

## Local Development

### Prerequisites

- Rust (`rustc` / `cargo` 1.80+)
- Node.js 22+ & `npm`
- Local `scruple` binary (`cargo build --release --bin scruple` from `github.com/scruple-money/scruple`)

### One-Command Devnet Launch

```bash
# Optionally set SCRUPLE_BIN if `scruple` is not in PATH or ../scruple/target/release/scruple
./scripts/dev-local.sh
```

This boots an isolated `scruple node --network devnet --txindex --no-listen --no-dns-seeds`, prints devnet wallet/mine/send helper commands, builds `frontend/dist` if missing, and runs `scruplepay` on `http://127.0.0.1:8080` with `SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS=true`. Press `Ctrl+C` to stop both cleanly.

### Frontend Hot-Reload Dev Server

With the backend running on `127.0.0.1:8080`, run Vite in another terminal (proxies `/api`, `/mcp`, and `/healthz` to `:8080`):

```bash
cd frontend
npm install
npm run dev
```

### Verification Commands

```bash
# Backend formatting, lints & tests
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked

# Frontend typecheck & production bundle
cd frontend && npm run check && npm run build

# Docker Compose validation
docker compose config --quiet
docker compose -f docker-compose.external-node.yml config --quiet
```

---

## Documentation, Community & License

- **Architecture & API Contracts:** [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
- **Contributing Guide:** [`CONTRIBUTING.md`](CONTRIBUTING.md)
- **Security Policy:** [`SECURITY.md`](SECURITY.md)
- **Code of Conduct:** [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md)
- **Release History:** [`CHANGELOG.md`](CHANGELOG.md)
- **License:** [MIT License](LICENSE)
