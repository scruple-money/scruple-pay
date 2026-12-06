# ScruplePay

Self-hosted, non-custodial payment processor and hosted checkout server for the **Scruple (`XSL` / `℈`)** cryptocurrency.

ScruplePay runs as a single Rust binary backed by SQLite (WAL mode) and a compiled Svelte 5 frontend. Private keys never touch the server: payment detection runs exclusively in watch-only mode against an embedded or external upstream `scruple` validating node (`v0.0.2`, unmodified).

## Features

- **Hosted Checkout (`/i/:id`)**: Offline QR rendering (`scruple:<addr>?amount=<xsl>`), copyable address and exact `XSL` amount, live Server-Sent Events (SSE) payment & confirmation updates, expiry countdown, double-spend warning, and automatic merchant redirect.
- **Strictly Non-Custodial Watch-Only Wallets**:
  - **Address Pool (Recommended)**: Bulk-import pre-generated offline Bech32m (`xsl1p...` / `txsl1p...` / `dxsl1p...`) or legacy hex addresses; validates checksums, rejects previously seen on-chain/mempool addresses via `seen_addresses`, assigns one fresh address per invoice, and alerts on low pool counts.
  - **Static Address / Native `v2` Multisig Vault**: Receive directly into a single cold address (`xsl1p...`) or native M-of-N SQIsign multisig vault (`xsl1z...`), with automatic unique-amount conflict enforcement across concurrent invoices.
- **Embedded or External Scruple Node**: One-command `docker compose up -d` boots an upstream validating `scruple node --txindex` alongside ScruplePay with shared cookie auth and internal-only RPC, or connect to an existing external node.
- **Merchant REST API & OpenAPI 3.1**: Scoped Bearer API keys (`sp_...`), exact integer `grains` (`1 XSL = 100,000,000 grains`) and decimal `XSL` string formatting, machine-readable spec at `/api/v1/openapi.json`, and interactive docs at `/api/docs`.
- **Signed Webhooks**: HMAC-SHA256 (`X-ScruplePay-Sig`), DNS-pinned SSRF protection, 8-attempt exponential backoff retries, delivery logs, test events, and one-click redelivery.
- **Native MCP Server (`/mcp`)**: Streamable HTTP JSON-RPC 2.0 endpoint allowing AI agents and integrations to create/inspect invoices, check store/node/wallet status, and manage webhooks with scoped API keys.
- **Multi-User Admin Dashboard**: First-run admin bootstrap, Argon2id + HttpOnly session cookies + CSRF protection, global admin/user roles, and per-store `owner`/`manager`/`viewer` access control.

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
3. Import watch-only receiving addresses under **Store -> Wallet** before creating invoices.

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

## Cold / Watch-Only Wallet Workflow

Scruple uses post-quantum SQIsign (`sqisign-rs`), which has no homomorphic xpub or view-key derivation, and `scruple node` deliberately exposes zero wallet RPCs. ScruplePay therefore never stores private keys or seeds.

### Mode 1: Watch-Only Address Pool (Recommended)

Generate a batch of receiving addresses on an offline or separate device using the official `scruple` CLI (or Scruple GUI / Android):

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

### Mode 2: Static Address or Native `v2` Multisig Vault

For treasury/cold-vault setups or low-concurrency checkouts, switch the store wallet mode to `static_address` and enter either a single cold `v1` address (`xsl1p...`) or a native `v2` M-of-N SQIsign multisig address (`xsl1z...`):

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

Invoice statuses: `new` -> `processing` (mempool / confirming) -> `settled` (confirmed), `expired`, or `invalid` (`underpaid`, `paid_after_expiry`, `payment_dropped`).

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

- **Zero Private Keys on Server**: Watch-only address pools and static/multisig cold addresses ensure server compromise cannot spend funds.
- **No Hardcoded Weak Secrets**: If `SCRUPLEPAY_MASTER_KEY` is unset, ScruplePay generates a 32-byte CSPRNG key on first boot into `<SCRUPLEPAY_DATA_DIR>/.master_key` (`0600`) and refuses to start if malformed.
- **Encryption at Rest**: Webhook signing secrets and external node RPC tokens are encrypted with AES-256-GCM (random 96-bit nonce per value).
- **Session & Credential Hygiene**: Argon2id password hashing (minimum 12 characters), SHA-256 hashed session tokens and API keys in SQLite, `HttpOnly; SameSite=Lax` cookies (+ `Secure` on HTTPS), constant-time `X-CSRF-Token` validation on mutating admin routes, and per-IP token-bucket rate limiting.
- **SSRF Protection**: Webhook URLs are DNS-resolved prior to connection, verified against loopback/RFC1918/link-local/CGNAT/ULA/metadata denylists, IP-pinned on the HTTP client to prevent DNS rebinding, and sent with redirects disabled (`SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS=true` opts out for local dev only).
- **Double-Spend Protection**: Monitors `dsproofs` from the Scruple node; invoices with `double_spend_detected` are never allowed to settle at 0-conf and require at least 1 on-chain confirmation.
- **Container Hardening**: Both containers run as non-root UID/GID `1000:1000` with `cap_drop: [ALL]` and `no-new-privileges:true`, and the node RPC port is never published outside the internal Docker bridge network.

---

## Local Development

### Prerequisites

- Rust (`rustc` / `cargo` 1.80+)
- Node.js 22+ & `npm`
- Local `scruple` binary (`cargo build --release --bin scruple` from `github.com/scruple-money/scruple`)

### One-Command Devnet Launch

```bash
# Optionally override SCRUPLE_BIN if not at /home/barry/Projects/scruple/target/release/scruple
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
# Backend checks & tests
cargo check --all-targets
cargo test
cargo clippy --all-targets

# Frontend typecheck & production bundle
cd frontend && npm run check && npm run build
```

---

## Documentation & License

- Detailed system design, DB schema, invoice state machine, and API contracts: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
- Licensed under the [MIT License](LICENSE).
