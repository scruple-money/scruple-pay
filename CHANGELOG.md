# Changelog

All notable changes to **ScruplePay** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-06

Initial open-source release of ScruplePay — a self-hosted payment processor and checkout server for **Scruple (`XSL` / `℈`)**, written in Rust (Axum + SQLite WAL) and Svelte 5.

### Added

- **Watch-Only Cold Wallet Modes (Zero Private Keys on Server):**
  - **Address Pool (`address_pool`):** Bulk import of offline Bech32m (`xsl1p...` / `txsl1p...` / `dxsl1p...`) or legacy hex addresses with checksum and network validation, `seen_addresses` on-chain/mempool reuse rejection, unique address assignment per invoice, and configurable `low_pool_threshold` alerts.
  - **Static Address & Native `v2` Multisig Vault (`static_address`):** Receive into a single cold `v1` address (`xsl1p...`) or native M-of-N SQIsign `v2` multisig vault (`xsl1z...`) with automatic concurrent active-invoice amount conflict enforcement (`409 Conflict`, `STATIC_ADDRESS_AMOUNT_CONFLICT`).
- **Optional Per-Store SQIsign HD Hot Wallet (`hot_wallet`):**
  - Create a fresh 24-word BIP-39 recovery phrase (`scruple v0.0.2` compatible: `BLAKE3("scruple-hd-v1" || master_seed || index_u32_le)` -> `ChaCha20Rng` -> SQIsign Round-3 Level 1) or import an existing phrase with automatic `seen_addresses` gap scanning across receive (even) and change (odd) paths.
  - Automatic fresh receive-address derivation per invoice, AES-256-GCM encrypted 64-byte master seed at rest (mnemonic shown once, never persisted), and ephemeral zeroized (`zeroize`) signing keys.
  - Built-in live balance breakdown (confirmed spendable, unconfirmed incoming/outgoing, immature coinbase), receive QR generator, combined on-chain/mempool/outgoing transaction history, mempool fee-rate estimation, and **2FA-enforced Send / Send Max** with canonical consensus sorting, dust/fee validation, and per-store spend locking.
- **Mandatory TOTP Two-Factor Authentication (RFC 6238):**
  - Authenticator app enrollment (`/admin/security`) with offline `otpauth://` QR code, Base32 secret, and single-use SHA-256-hashed recovery codes.
  - Two-step login enforcement when enabled, atomic per-step anti-replay protection in SQLite, and **strictly mandatory live 6-digit TOTP verification on every hot-wallet coin send** (recovery codes disallowed for sends).
- **Hosted Checkout (`/i/:id`) & Payment Watcher:**
  - Offline `scruple:<addr>?amount=<xsl>` QR code, copyable address and exact `XSL` amount, live Server-Sent Events (SSE) payment and confirmation updates, expiry countdown, double-spend (`dsproofs`) warnings requiring on-chain confirmation, and automatic merchant redirect.
- **Merchant REST API & OpenAPI 3.1:**
  - Scoped Bearer API keys (`sp_...` with `store:read`, `invoices:read`, `invoices:write`, `webhooks:manage`, `mcp:access`), exact integer `grains` and decimal `XSL` string formatting, machine-readable OpenAPI 3.1 schema at `/api/v1/openapi.json`, and interactive docs at `/api/docs`.
- **Signed SSRF-Safe Webhooks:**
  - HMAC-SHA256 signing (`X-ScruplePay-Sig`, `X-ScruplePay-Timestamp`, `X-ScruplePay-Delivery`, `X-ScruplePay-Event`), DNS-resolved IP denylist and IP-pinning against SSRF/DNS rebinding, redirects disabled, 8-attempt exponential backoff retries, delivery logs, test events, and one-click redelivery.
- **Native MCP Server (`/mcp`):**
  - Streamable HTTP JSON-RPC 2.0 endpoint exposing scoped tools (`get_store_info`, `create_invoice`, `get_invoice`, `list_invoices`, `get_node_and_wallet_status`, `list_webhooks`, `create_webhook`, `test_webhook`) while strictly isolating hot-wallet seeds and coin-send operations.
- **Multi-User Admin Dashboard & RBAC:**
  - First-run admin bootstrap, Argon2id password hashing, SHA-256 hashed `HttpOnly; SameSite=Lax` sessions (`+ Secure` on HTTPS), constant-time CSRF validation, per-IP rate limiting, global `admin`/`user` roles, and per-store `owner`/`manager`/`viewer` permissions.
- **Deployment & Developer Experience:**
  - Embedded upstream `scruple` (`v0.0.2`, unmodified) validating node Docker Compose stack (`docker-compose.yml`) with shared mode-`0600` `.cookie` auth, internal-only RPC, and non-root hardened UID `1000:1000` containers.
  - Standalone external-node Docker Compose stack (`docker-compose.external-node.yml`), multi-stage `Dockerfile`, and one-command local devnet launcher (`scripts/dev-local.sh`).
  - Open-source documentation, security policy, contributor guide, issue/PR templates, Dependabot configuration, and GitHub Actions CI/Release workflows.

[Unreleased]: https://github.com/scruple-money/scruple-pay/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/scruple-money/scruple-pay/releases/tag/v0.1.0
