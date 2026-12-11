# ScruplePay

[![CI](https://img.shields.io/github/actions/workflow/status/scruple-money/scruple-pay/ci.yml?branch=main&label=CI)](https://github.com/scruple-money/scruple-pay/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.80%2B-orange.svg?logo=rust)](backend/Cargo.toml)
[![Svelte 5](https://img.shields.io/badge/svelte-5-ff3e00.svg?logo=svelte)](frontend/package.json)
[![Docker](https://img.shields.io/badge/docker-ready-2496ed.svg?logo=docker)](Dockerfile)

[Architecture](docs/ARCHITECTURE.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [Changelog](CHANGELOG.md) · [License](LICENSE)

Self-hosted payment processor and hosted checkout server for the **Scruple (`XSL` / `℈`)** cryptocurrency, with **SIP-0002 post-quantum Ecash (`scruple-mint`) as the default payment method** and full **On-Chain XSL** support.

ScruplePay runs as a single pure-Rust binary backed by SQLite (WAL mode) and a compiled Svelte 5 frontend. It connects to external or local **`scruple-mint` federations** (SIP-0002 v1.1: Winterfell FRI STARK proofs, BLAKE3 Merkle commitments, and NIST FIPS-204 ML-DSA-65 quorum attestations) for instant, sub-dust-capable ecash payments, AND integrates with an embedded or external upstream **`scruple` validating node** (`v0.0.2`, unmodified) for strictly non-custodial watch-only cold wallets or an optional per-store hot wallet — with mandatory TOTP 2FA protecting all outgoing ecash sends, melts, and on-chain hot-wallet spends.

## Features

- **Ecash-First Hosted Checkout (`/i/:id`)**: Defaults to **Ecash (Instant)** whenever a store has an enabled `scruple-mint` federation, with a clean tab switcher to **On-Chain XSL** on dual-rail invoices (or single-rail for ecash-only / on-chain-only stores):
  - **Ecash (Default)**: Displays accepted federation details, exact `XSL` / `grains` amount, payment request QR (`scruple-ecash:...`), copyable `scruple-cash send` CLI helper, and a `scashA...` bearer token submission box. Tokens are swapped immediately on receipt with verified ML-DSA-65 quorum attestation for instant finality (0 L1 confirmations needed), supporting micro-payments down to `2 grains` (below the `5,000 grains` L1 dust floor).
  - **On-Chain XSL**: Offline QR rendering (`scruple:<addr>?amount=<xsl>`), copyable address and exact `XSL` amount, instant 0-conf settlement by default (configurable `0–12`), double-spend warning, live Server-Sent Events (SSE) updates, expiry countdown, and automatic merchant redirect.
- **Built-In SIP-0002 Ecash Wallet (Primary Store Wallet)**:
  - **Explicit Mint Allowlist**: Join one or more `scruple-mint` BFT federations (single URL or multi-guardian failover URLs), inspect proof-of-reserves health, configure per-mint soft balance caps (default `10,000 XSL`), and manage primary/enabled mints. Untrusted mints are never auto-joined.
  - **Full Merchant Ecash Lifecycle**: Encrypted per-store wallet store (`<data_dir>/ecash/<store_id>/wallet.json`) with startup WAL crash recovery (`recover_pending`), manual `scashA...` receive, **2FA-protected Send** (issue bearer `scashA...` tokens), **2FA-protected Melt** (redeem ecash to any L1 `xsl1...` address with background status polling), **Mint from L1** (`mint-quote` / `mint-claim`), **4-input note consolidation** (`MAX_SWAP_INPUTS = 4`), **retired-tree migration**, and a persistent SQLite ecash transaction ledger.
- **Three On-Chain XSL Wallet Modes (Per Store)**:
  - **Watch-Only Address Pool (Recommended Cold Wallet)**: Zero private keys on the server. Bulk-import pre-generated offline Bech32m (`xsl1p...` / `txsl1p...` / `dxsl1p...`) or legacy hex addresses; validates checksums, rejects previously seen on-chain/mempool addresses via `seen_addresses`, assigns one fresh address per invoice, and alerts on low pool counts.
  - **Watch-Only Static Address / Native `v2` Multisig Vault**: Zero private keys on the server. Receive directly into a single cold address (`xsl1p...`) or native M-of-N SQIsign multisig vault (`xsl1z...`), with automatic unique-amount conflict enforcement across concurrent invoices.
  - **Optional Hot Wallet (HD Auto-Derivation + Send/Receive)**: Create or import a 24-word BIP-39 Scruple HD wallet (SQIsign Round-3 Level 1) with automatic fresh receive-address derivation per invoice, AES-256-GCM encrypted master seed at rest, live balance breakdown, receive QR generator, transaction history, fee estimation, and 2FA-protected Send / Send Max sweeping.
- **TOTP Two-Factor Authentication (RFC 6238)**: Authenticator app setup (offline QR + Base32 secret), single-use recovery codes, atomic anti-replay protection, two-step login enforcement when enabled, and **strictly mandatory live TOTP verification on every outgoing ecash send, ecash melt, and hot-wallet coin send**.
- **Embedded or External Scruple Node + Mint Configuration**: One-command `docker compose up -d` boots an upstream validating `scruple node --txindex` alongside ScruplePay with shared cookie auth and internal-only RPC, and passes optional `SCRUPLE_MINT_URL` / `SCRUPLE_MINT_URLS` through to connect to a local or external `scruple-mint` federation.
- **Merchant REST API & OpenAPI 3.1**: Scoped Bearer API keys (`sp_...`), exact integer `grains` (`1 XSL = 100,000,000 grains`) and decimal `XSL` string formatting, ecash-default invoice creation (with optional `payment_methods` / `default_payment_method` overrides), public `POST /api/v1/checkout/{invoice_id}/ecash` redemption endpoint, machine-readable spec at `/api/v1/openapi.json`, and interactive docs at `/api/docs`.
- **Signed Webhooks**: HMAC-SHA256 (`X-ScruplePay-Sig`), DNS-pinned SSRF protection, 8-attempt exponential backoff retries, delivery logs, test events, and one-click redelivery (carrying `paid_method: "ecash" | "onchain"` and payment receipts).
- **Native MCP Server (`/mcp`)**: Streamable HTTP JSON-RPC 2.0 endpoint allowing AI agents and integrations to create/inspect ecash & on-chain invoices, check store/mint/node/wallet status, and manage webhooks with scoped API keys (strictly read-only for wallet status — never exposes ecash notes/seeds, hot-wallet seeds, or send/melt capabilities).
- **Multi-User Admin Dashboard**: First-run admin bootstrap (with optional initial mint URL), Argon2id + HttpOnly session cookies + CSRF protection + TOTP 2FA, global admin/user roles, and per-store `owner`/`manager`/`viewer` access control.

---

## Quickstart (Docker Compose)

The default Compose stack builds and runs both the upstream Scruple validating node (`scruple-node`, pinned `v0.0.2`) and `scruple-pay`.

```bash
cp .env.example .env
# Edit .env to set SCRUPLEPAY_PUBLIC_URL, optional SCRUPLE_MINT_URL (or SCRUPLE_MINT_URLS)
# for SIP-0002 ecash, and SCRUPLE_NETWORK if using testnet/devnet
docker compose up -d
```

1. Wait for both containers to become healthy (`docker compose ps`).
2. Open `http://localhost:8080` (or your configured `SCRUPLEPAY_PUBLIC_URL`) to complete first-run admin setup and create your initial store (you can optionally provide a `scruple-mint` URL right during setup; if joining that mint fails, setup returns `ecash_setup_error`, rolls back any freshly created wallet file so your one-time 24-word mnemonic is preserved for retry, and warns you in the UI).
3. Under **Store -> Wallet**:
   - **Ecash Wallet (Default Payment Method)**: Join one or more trusted `scruple-mint` federations (pre-filled from `SCRUPLE_MINT_URL` / `SCRUPLE_MINT_URLS` if configured) and back up the store's 24-word ecash recovery phrase offline. Once at least one mint is joined and enabled, the store can immediately create and settle instant ecash invoices — even without an on-chain wallet configured!
   - **On-Chain Wallet (Optional / Dual-Rail)**: Optionally configure a watch-only address pool, static/multisig cold address, or hot wallet to also accept on-chain `XSL` on dual-rail or on-chain-only invoices.
4. Enable **TOTP 2FA** under **Account Security** (`/admin/security`) before sending/melting ecash or sending from an on-chain hot wallet.

> **Production HTTPS:** Place ScruplePay behind a TLS-terminating reverse proxy (Caddy, Nginx, or Traefik), set `SCRUPLEPAY_PUBLIC_URL=https://pay.example.com`, and set `SCRUPLEPAY_BIND_HOST=127.0.0.1` in `.env`. Session cookies automatically enable the `Secure` attribute whenever `SCRUPLEPAY_PUBLIC_URL` starts with `https://`.

### Default Ports & Volumes

| Component | Port / Volume | Exposure |
| --- | --- | --- |
| `scruple-pay` HTTP | `SCRUPLEPAY_BIND_PORT` (default `8080`) | Published to `SCRUPLEPAY_BIND_HOST` |
| `scruple-node` P2P | `SCRUPLE_P2P_PORT` (`18333` mainnet/devnet, `28333` testnet) | Published to `SCRUPLE_P2P_BIND` (disable with `SCRUPLE_NO_LISTEN=true`) |
| `scruple-node` RPC | `SCRUPLE_RPC_PORT` (`18332` mainnet/devnet, `28332` testnet) | **Internal Docker bridge only — never published to host** |
| `scruple-node-data` | `/data` on `scruple-node` | Persistent chain DB (`chain.redb`), txindex, peers |
| `scruple-cookie` | `/cookie` (RW on `scruple-node`, RO on `scruple-pay`) | Shared mode-`0600` RPC `.cookie` (both containers run as UID/GID `1000:1000`) |
| `scruplepay-data` | `/data` on `scruple-pay` | SQLite database (`scruplepay.db`), encrypted per-store ecash wallets (`ecash/<store_id>/wallet.json`), and auto-generated `.master_key` (`0600`) |

---

## Payment Methods & Wallet Management

New stores default to **`default_payment_method = "ecash"`** with both **Ecash (`ecash_enabled = true`)** and **On-Chain (`onchain_enabled = true`)** enabled, configurable per store under **Admin -> Store Settings** or overridden per invoice via the API.

| Rail | Finality | Minimum Amount | Protocol / Custody |
| --- | --- | --- | --- |
| **Ecash (Default)** | **Instant** (immediate swap-on-receipt with ML-DSA-65 quorum attestation) | `2 grains` (merchant absorbs `1 grain` swap fee) | SIP-0002 v1.1 (`scruple-mint` BFT federation, Winterfell FRI STARKs, encrypted per-store wallet) |
| **On-Chain XSL** | `0-conf` default (FSS-RBF + `dsproofs`) or `1–12` blocks (~5 min/block) | `5,000 grains` (`0.00005 XSL` dust floor) | Watch-only Cold (`address_pool`, `static_address` / `v2` multisig) or Optional `hot_wallet` |

### Ecash Wallet (SIP-0002 via `scruple-mint` — Default)

`scruple-mint` implements **SIP-0002 v1.1** (100% pure Rust, post-quantum — NOT Cashu). Notes carry arbitrary integer grain amounts inside BLAKE3 commitments in depth-28 Merkle trees, spent with Winterfell FRI STARK proofs and verified against `>= M` NIST FIPS-204 ML-DSA-65 guardian signatures.

- **Connecting Mints**: Set `SCRUPLE_MINT_URL` and/or comma-separated `SCRUPLE_MINT_URLS` (all configured guardian URLs are deduplicated and pre-filled together for multi-guardian BFT failover) in `.env`, or join any trusted federation directly under **Admin -> Wallet -> Ecash**. Every mint must be explicitly joined and allowlisted by a store `owner` (or global `admin`); untrusted mints from customer tokens are never auto-joined. For local/private `http://` mints on `testnet`/`mainnet`, explicitly set `SCRUPLE_MINT_ALLOW_LOCAL=true` (defaults to `true` only on `devnet`).
- **Checkout Redemption**: Customers generate a `scashA...` bearer token from their wallet (e.g. `scruple-cash send --fed-id <FED_ID> --amount <GRAINS> --memo <INV_ID>`) and paste/submit it on the hosted checkout page (`POST /api/v1/checkout/{invoice_id}/ecash`). ScruplePay strictly pre-validates the token (including duplicate-note rejection), verifies the mint is allowlisted, rejects underpayments before swapping, pre-checks nullifier state via `/v1/checkstate` before STARK proving, immediately swaps the token into merchant-owned notes via `POST /v1/swap`, verifies the ML-DSA-65 quorum attestation, and transitions the invoice straight to `settled` (emitting SSE updates and `invoice.settled` webhooks). In the rare event a swap succeeds on the mint after a concurrent invoice state conflict (such as simultaneous on-chain settlement), ScruplePay unconditionally records the receipt (`checkout_unapplied`) and returns `409 ECASH_CONFLICT_AFTER_SWAP` with the receipt ID.
- **Merchant Operations (`Admin -> Wallet -> Ecash`)**:
  - **Balances & Reserves**: Per-mint balance, unspent note count, `max_single_send` (4-input cap), federation status, proof-of-reserves health (`/v1/reserves`), and configurable soft balance cap (default `10,000 XSL`).
  - **Receive / Deposit**: Manually redeem `scashA...` tokens into the store's ecash wallet, or deposit L1 `XSL` via `mint-quote` / `mint-claim`.
  - **Send & Melt (Owner + Live TOTP 2FA Required)**: Issue outgoing `scashA...` bearer tokens (`POST .../ecash/send`) or melt ecash directly to an L1 `xsl1...` cold/treasury address (`POST .../ecash/melt`, `batched` or `immediate`, minimum `5,000 grains`), with automatic background polling (`PENDING -> AWAITING_REFILL -> BROADCAST -> CONFIRMED | REFUNDED`).
  - **4-Input Note Consolidation & Retired-Tree Migration**: Because SIP-0002 limits each swap/melt to at most `4` input notes (`MAX_SWAP_INPUTS = 4`), ScruplePay highlights fragmented notes (`notes_needing_consolidation`) with one-click **Consolidate** (merging 4 small notes into 1 larger note) and alerts when sunsetting Merkle trees need **Migrate** before pruning.
  - **Transaction Ledger**: Full persistent SQLite history of every `checkout_receive`, `checkout_unapplied`, `admin_receive`, `send_token`, `melt`, `mint`, `consolidate`, and `migrate` event.

### On-Chain XSL Wallet Modes

Scruple uses post-quantum SQIsign (`sqisign-rs`), which has no homomorphic xpub or view-key derivation, and `scruple node` deliberately exposes zero wallet RPCs. ScruplePay supports three per-store wallet modes so you can match your exact security model:

| Mode | Private Keys on Server | Unique Address per Invoice | Built-in Send / Sweep | Best For |
| --- | --- | --- | --- | --- |
| `address_pool` | **None (Cold / Watch-Only)** | Yes (from pre-imported pool) | No | Production stores prioritizing cold-storage security |
| `static_address` | **None (Cold / Watch-Only)** | No (unique amount per active invoice) | No | Treasury / native `v2` M-of-N multisig vaults & low concurrency |
| `hot_wallet` | **AES-256-GCM Encrypted Seed** | Yes (automatic BIP-39 HD derivation) | Yes (**Owner + 2FA required**) | Zero-maintenance address derivation & operational balances |

#### Mode 1: Watch-Only Address Pool (Recommended Cold Wallet)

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

#### Mode 2: Watch-Only Static Address or Native `v2` Multisig Vault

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

#### Mode 3: Optional Hot Wallet (BIP-39 HD Auto-Derivation + Send/Receive)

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
- **Mandatory for Outgoing Sends & Melts**: Sending funds from a store on-chain hot wallet, issuing outgoing ecash bearer tokens (`POST .../ecash/send`), or melting ecash to an L1 address (`POST .../ecash/melt`) **strictly requires** the store `owner` (or global `admin`) to have 2FA enabled and supply a fresh, live 6-digit TOTP code on every operation. Recovery codes are accepted for login and disabling 2FA, but are **never** accepted to authorize spends or melts.
- **Custody-Altering Ecash Mutations (When 2FA Is Enabled)**: Once TOTP 2FA is enabled on an account, restoring/importing a 24-word ecash mnemonic (`POST .../ecash/init` with `mnemonic`) and modifying the store's mint allowlist (`POST / PATCH / DELETE .../ecash/mints`) also require a live 6-digit TOTP code (via `totp_code` in JSON or the `X-TOTP-Code` header) and record entries in `audit_logs`. When 2FA is not yet enabled, these onboarding actions remain unblocked so fresh-store setup stays smooth.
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

Specify either `amount_xsl` (exact decimal string, up to 8 decimals) OR `amount_grains` (integer — minimum `2` grains for ecash-only invoices when ecash is enabled; `5,000` grains = `0.00005 XSL` minimum for on-chain invoices). New invoices inherit the store's defaults (`default_payment_method = "ecash"`, dual-rail when both ecash and on-chain are configured) and accept optional `payment_methods` (`["ecash"]`, `["onchain"]`, or `["ecash", "onchain"]`) and `default_payment_method` overrides:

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

### Submit an Ecash Token (Public Checkout API)

Custom checkout integrations can also submit a customer's `scashA...` SIP-0002 bearer token directly (dedicated rate limit `10 req/min/IP`, no API key required):

```bash
curl -sS -X POST "http://localhost:8080/api/v1/checkout/${INVOICE_ID}/ecash" \
  -H "Content-Type: application/json" \
  -d '{"token": "scashA..."}'
```

On success (`200 OK`), the token has been pre-checked via `/v1/checkstate`, swapped with the allowlisted mint federation, and verified via ML-DSA-65 quorum attestation; the response returns the settled `invoice` (`paid_method: "ecash"`) and cryptographic swap `receipt`. If a mint swap completes but a concurrent invoice state change prevents settlement (e.g. simultaneous on-chain finality), the endpoint unconditionally persists the received funds in `ecash_transactions` (`checkout_unapplied`) and returns `409 Conflict` with error code `ECASH_CONFLICT_AFTER_SWAP` and the receipt ID.

### Check Invoice Status

```bash
curl -sS "http://localhost:8080/api/v1/stores/${STORE_ID}/invoices/${INVOICE_ID}" \
  -H "Authorization: Bearer sp_your_api_key_here"
```

Invoice statuses: `new` -> `processing` (on-chain mempool / confirming) -> `settled` (instant on ecash swap-on-receipt, or on-chain at `required_confirmations`, default `0-conf`), `expired`, or `invalid` (`underpaid`, `paid_after_expiry`, `payment_dropped`).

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

All MCP tools are strictly read-only with respect to wallet funds — API keys and MCP endpoints never expose ecash notes/seeds, hot-wallet seeds, or outgoing send/melt capabilities.

| Tool | Required Scope | Purpose |
| --- | --- | --- |
| `get_store_info` | `store:read` | Store configuration, default payment method (`ecash` / `onchain`), ecash mint readiness & balance, and on-chain wallet pool counts |
| `create_invoice` | `invoices:write` | Create a new ecash/on-chain invoice (optional `payment_methods` / `default_payment_method`) and return `checkout_url`, `ecash` payment details, and nullable `payment_address` / `payment_uri` |
| `get_invoice` | `invoices:read` | Fetch invoice status, `paid_method`, `ecash` details, confirmations, and detected ecash/on-chain payments |
| `list_invoices` | `invoices:read` | Filter and list store invoices by status or `order_id` (including `paid_method`) |
| `get_node_and_wallet_status` | `store:read` | Live Scruple node sync/height/network/dsproofs + store ecash mint status/balance & on-chain wallet pool health |
| `list_webhooks` | `webhooks:manage` | List store webhooks and delivery summary |
| `create_webhook` | `webhooks:manage` | Register a webhook endpoint and return its signing secret |
| `test_webhook` | `webhooks:manage` | Dispatch a signed `webhook.test` event immediately |

---

## Security Model

- **SIP-0002 Ecash Checkout & Custody Controls**:
  - **Explicit Mint Allowlist (No Auto-Join)**: Submitted `scashA...` tokens are strictly decoded (`TokenV1::decode_string`) and checked against the store's explicitly joined and enabled mint allowlist BEFORE touching `scruple-cash-wallet`. Tokens from untrusted/rogue mints (`ECASH_UNTRUSTED_MINT`), locked tokens (`ECASH_LOCKED_TOKEN_UNSUPPORTED`), invalid/duplicate-note/over-limit tokens (`> 4` notes or mixed trees), and underpayments (`ECASH_UNDERPAID`) are rejected before any swap occurs (preserving the customer's unspent token on underpayment).
  - **Checkout DoS Hardening & Pre-Swap `/v1/checkstate`**: `POST /api/v1/checkout/{invoice_id}/ecash` enforces a dedicated `10 req/min/IP` rate limiter and a bounded STARK proving concurrency semaphore (`4` concurrent proofs). Before acquiring the per-store wallet lock, mutating `wallet.json`, or generating a STARK proof, ScruplePay pre-checks input nullifiers against the allowlisted mint's `/v1/checkstate` endpoint so already-spent or pending tokens fail immediately in milliseconds with zero proving work or disk mutation. Definitive mint rejections (`4001`/`4002`) clean up pending receive records, and startup wallet recovery runs asynchronously after server bind.
  - **Immediate Swap-on-Receipt, Shared Invoice Locks & Honest Conflict Accounting**: Bearer `scashA...` tokens are never accepted as paid without swapping. ScruplePay coordinates checkout swaps, `PaymentWatcher` expiry/reconciliation, and invoice invalidation under bounded per-invoice locks, executes `POST /v1/swap` (Winterfell FRI STARK proof), verifies `>= M` NIST FIPS-204 ML-DSA-65 guardian signatures over `EpochAttestation`, and settles the invoice only once new merchant-owned notes are attested. Once a swap succeeds on the mint, the ledger entry is persisted unconditionally; if an extreme concurrent on-chain settlement prevents ecash invoice settlement, ScruplePay logs `checkout_unapplied` and returns `409 ECASH_CONFLICT_AFTER_SWAP` with the receipt ID (never falsely claiming the token is unspent).
  - **Strict Mint & Guardian SSRF Protection**: Outbound mint HTTP clients disable redirects (`Policy::none()`) and validate URLs via async DNS resolution and IP denylists (blocking loopback, RFC1918, CGNAT, ULA, multicast, and IPv4-mapped private ranges). On `mainnet`/`testnet`, `https://` and public IPs are required unless `SCRUPLE_MINT_ALLOW_LOCAL=true` is explicitly set (`devnet` defaults to `true`, independent of `SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS`); link-local and cloud metadata IPs (`169.254.0.0/16`, `fe80::/10`, `::ffff:169.254.0.0/112`) remain unconditionally blocked. Every `guardian_url` discovered via `/v1/info` on join/sync is also validated before saving or calling `/v1/reserves`.
  - **Encrypted Ecash Wallet Store, WAL Crash Recovery & Atomic First-Join Rollback**: Each store's SIP-0002 wallet directory (`<data_dir>/ecash/<store_id>`, mode `0700`) and encrypted `wallet.json` (mode `0600`, encrypted with a store-specific key derived from `SCRUPLEPAY_MASTER_KEY` / `.master_key`) are serialized under per-store async locks with startup `recover_pending()` and a consolidation WAL. If the first mint join fails (including optional mint setup during `POST /api/admin/setup`, which surfaces `ecash_setup_error`), freshly created wallet state is rolled back so retrying cleanly returns the one-time 24-word mnemonic.
  - **2FA Gating, Audit Logs & Rate-Limited Wallet Ops**: Outgoing `send` and `melt` strictly require store `owner` / `admin` access, CSRF verification, and a live 6-digit TOTP code with atomic anti-replay. When TOTP 2FA is enabled on the caller's account, custody-altering ecash operations — mnemonic import (`POST .../ecash/init` with `mnemonic`) and mint allowlist mutations (`POST / PATCH / DELETE .../ecash/mints`) — also require a live TOTP code (`totp_code` or `X-TOTP-Code`) and emit `audit_logs` entries. Heavy admin ecash operations (`consolidate`, `migrate`, `receive`) are rate-limited (`15 req/min/IP`), mint `quote_id` parameters are strictly validated against path traversal, and stores default to a configurable `10,000 XSL` soft balance cap alongside 4-input consolidation (`MAX_SWAP_INPUTS = 4`) and retired-tree migration.
  - **Secret-Bearing Response Hygiene**: All API endpoints that return mnemonics or live bearer tokens (`/api/admin/setup`, `/ecash/init`, `/ecash/mints`, `/ecash/send`, `/wallet/hot/create`, `/wallet/hot/import`) emit `Cache-Control: no-store, private`, redact secrets from `Debug` formatting, and wrap mnemonics in `Zeroizing<String>`.
- **On-Chain Watch-Only Cold Storage vs. Optional Hot Wallet**:
  - Watch-only modes (`address_pool` and `static_address` / `v2` multisig) keep **zero private keys on the server**, so a server compromise cannot spend on-chain funds.
  - The optional `hot_wallet` mode stores only the AES-256-GCM encrypted 64-byte master seed (never the mnemonic), derives signing keys ephemerally into zeroized memory, and requires store `owner` / `admin` access plus live TOTP 2FA on every send. Keep only operational balances in hot/ecash wallets and periodically melt or sweep excess funds to cold storage or a `v2` multisig vault.
- **Critical Backups**:
  - **Back up your 24-word BIP-39 recovery phrases offline**: Displayed once on ecash wallet or on-chain hot-wallet creation and never stored in plaintext on the server. Keep offline paper or metal backups so you can always recover funds.
  - **Back up `.master_key` / `SCRUPLEPAY_MASTER_KEY`**: If `SCRUPLEPAY_MASTER_KEY` is unset, ScruplePay generates a 32-byte CSPRNG key on first boot into `<SCRUPLEPAY_DATA_DIR>/.master_key` (`0600`) and refuses to start if malformed. Losing this master key makes encrypted per-store ecash wallet stores, hot-wallet seeds, TOTP 2FA secrets, webhook secrets, and external node RPC tokens unreadable — always back up `SCRUPLEPAY_MASTER_KEY` (or `.master_key`) securely alongside your database and offline 24-word seeds.
- **Encryption at Rest**: Hot-wallet master seeds, TOTP 2FA secrets, webhook signing secrets, and external node RPC tokens are encrypted with AES-256-GCM using a unique random 96-bit nonce per value, and per-store ecash wallet files are encrypted using a key derived from the same master key.
- **Session, 2FA & Credential Hygiene**: Argon2id password hashing (minimum 12 characters), SHA-256 hashed session tokens, API keys, and single-use 2FA recovery codes in SQLite, atomic TOTP anti-replay protection, `HttpOnly; SameSite=Lax` cookies (+ `Secure` on HTTPS), constant-time `X-CSRF-Token` validation on mutating admin routes, and per-IP token-bucket rate limiting. API keys and MCP endpoints can never access ecash/hot-wallet seeds or initiate sends/melts.
- **SSRF Protection**: Webhook URLs are DNS-resolved prior to connection, verified against loopback/RFC1918/link-local/CGNAT/ULA/metadata denylists, IP-pinned on the HTTP client to prevent DNS rebinding, and sent with redirects disabled (`SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS=true` opts out for local dev only).
- **Zero-Confirmation & Double-Spend Protection (On-Chain)**: New stores default to `required_confirmations = 0` for instant on-chain settlement backed by Scruple's FSS-RBF mempool policy and `dsproofs` monitoring. Invoices with `double_spend_detected` are never allowed to settle at 0-conf and require at least 1 on-chain confirmation; merchants can raise `required_confirmations` (`1–12`) per store for high-value orders.
- **Container Hardening**: Both containers run as non-root UID/GID `1000:1000` with `cap_drop: [ALL]` and `no-new-privileges:true`, and the node RPC port is never published outside the internal Docker bridge network.

---

## Local Development

### Prerequisites

- Rust (`rustc` / `cargo` 1.80+) and `git` (for fetching pinned `scruple-mint` git crates)
- Node.js 22+ & `npm`
- Local `scruple` binary (`cargo build --release --bin scruple` from `github.com/scruple-money/scruple`)
- Optional local `scruple-mint` federation (`github.com/scruple-money/scruple-mint`) for testing live SIP-0002 ecash checkouts

### `scruple-mint` Dependency Pinning & Local Override

`backend/Cargo.toml` pins the `scruple-mint` client and test crates (`scruple-cash-core`, `scruple-cash-zk`, `scruple-cash-wallet`, and dev-deps `scruple-mint-api`, `scruple-mint-fed`) to a specific GitHub commit `rev` of `https://github.com/scruple-money/scruple-mint.git`, so standalone builds, CI, and `docker build .` work cleanly without a sibling checkout.

When developing simultaneously against a local sibling `../scruple-mint` checkout, add an untracked local `.cargo/config.toml` override:

```toml
[patch."https://github.com/scruple-money/scruple-mint.git"]
scruple-cash-core = { path = "../scruple-mint/crates/scruple-cash-core" }
scruple-cash-zk = { path = "../scruple-mint/crates/scruple-cash-zk" }
scruple-cash-wallet = { path = "../scruple-mint/crates/scruple-cash-wallet" }
scruple-mint-api = { path = "../scruple-mint/crates/scruple-mint-api" }
scruple-mint-fed = { path = "../scruple-mint/crates/scruple-mint-fed" }
```

### One-Command Devnet Launch

```bash
# Optionally set SCRUPLE_BIN if `scruple` is not in PATH or ../scruple/target/release/scruple
# Optionally set SCRUPLE_MINT_URL (or SCRUPLE_MINT_URLS) if running a local devnet scruple-mint
SCRUPLE_MINT_URL=http://127.0.0.1:8090 ./scripts/dev-local.sh
```

This boots an isolated `scruple node --network devnet --txindex --no-listen --no-dns-seeds`, passes any configured `SCRUPLE_MINT_URL` / `SCRUPLE_MINT_URLS` through to ScruplePay, prints ready-to-paste devnet ecash (`scruple-cash send`) and on-chain wallet/mine/send helper commands, builds `frontend/dist` if missing, and runs `scruplepay` on `http://127.0.0.1:8080` with `SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS=true`. Press `Ctrl+C` to stop both cleanly.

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
