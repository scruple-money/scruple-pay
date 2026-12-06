# Security Policy

ScruplePay handles cryptocurrency payment detection, merchant authentication, signed webhooks, and optional per-store hot-wallet custody for **Scruple (`XSL` / `℈`)**. We treat every security report seriously and prioritize cryptographic, authentication, custody, SSRF, and checkout-integrity vulnerabilities.

---

## Reporting a Vulnerability

**Do NOT open a public GitHub issue, pull request, or discussion for any security vulnerability.**

Please report security vulnerabilities privately through **GitHub Security Advisories**:

1. Go to the **Security** tab of [`scruple-money/scruple-pay`](https://github.com/scruple-money/scruple-pay/security/advisories/new).
2. Click **"Report a vulnerability"** to open a private security advisory directly with the maintainers.

### What to Include in a Report

To help us reproduce, triage, and patch the issue promptly, please include:

- **Affected component(s):** e.g., authentication / TOTP 2FA (`backend/src/auth/`), hot-wallet cryptography or transaction signing (`backend/src/scruple/hd.rs`, `backend/src/scruple/tx.rs`, `backend/src/core/wallet.rs`), invoice settlement / watcher (`backend/src/core/`), webhook delivery / SSRF guards, REST API / MCP server (`backend/src/api/`, `backend/src/mcp/`), frontend (`frontend/`), or Docker configuration.
- **Version & environment:** Commit hash or release tag, deployment mode (embedded vs. external node), wallet mode (`address_pool`, `static_address`, `hot_wallet`), and Scruple network (`mainnet`, `testnet`, `devnet`).
- **Impact assessment:** What an attacker can achieve (e.g., unauthorized hot-wallet spend, 2FA bypass, key/seed extraction, false invoice settlement, SSRF, privilege escalation, or cross-store access).
- **Reproduction steps or PoC:** Minimal steps, HTTP requests, or test case demonstrating the vulnerability.

---

## Supported Versions

During the initial `0.1.x` series, security fixes are applied to the latest release and the `main` branch:

| Version | Supported |
| --- | --- |
| `0.1.x` (latest) / `main` | Yes |
| Older snapshots | No |

---

## Security Model Summary

ScruplePay is engineered around explicit defense-in-depth boundaries (see [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) for full details):

- **Watch-Only Cold Wallets (Recommended Default):** `address_pool` and `static_address` (including native `v2` M-of-N SQIsign multisig vaults) store **zero private keys or seeds** on the server. A full server compromise cannot spend funds received to cold wallets.
- **Encrypted Optional Hot Wallet:** Per-store `hot_wallet` mode encrypts only the 64-byte BIP-39 master seed at rest using **AES-256-GCM** with a unique random 96-bit nonce per ciphertext (the 24-word mnemonic is shown once on creation and never persisted). SQIsign signing keys are derived ephemerally into zeroized memory (`zeroize`) only during spend signing. API keys and MCP endpoints can never create/import hot wallets, read seeds, or send coins.
- **Mandatory TOTP 2FA (RFC 6238):** Two-step login enforcement when enabled, single-use SHA-256-hashed recovery codes, atomic per-step anti-replay tracking in SQLite, and **strictly mandatory live 6-digit TOTP verification on every hot-wallet coin send** (recovery codes are never accepted for sends).
- **SSRF-Pinned Signed Webhooks:** Outbound webhooks are signed with HMAC-SHA256 (`X-ScruplePay-Sig`), resolve DNS prior to connection, block loopback / RFC1918 / link-local / CGNAT / ULA / metadata IP ranges, pin the validated IP on the HTTP client to prevent DNS rebinding, and disable redirects (`SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS=true` is for local dev only).
- **Authentication, Double-Spend & Container Hardening:** Argon2id password hashing, SHA-256 hashed session tokens and API keys, `HttpOnly; SameSite=Lax` cookies (`+ Secure` on HTTPS), constant-time CSRF checks, per-IP rate limiting, 0-conf double-spend (`dsproofs`) guards, non-root UID/GID `1000:1000` containers with `cap_drop: [ALL]` and `no-new-privileges:true`, and internal-only Scruple node RPC.

---

## Severity Classification

| Severity | Scope & Examples |
| --- | --- |
| **Critical** | Unauthorized hot-wallet spend; 2FA or RBAC bypass allowing coin sends or cross-store admin access; extraction of AES-256-GCM master keys or hot-wallet seeds; remote code execution; forged invoice settlement (`settled` without valid on-chain/mempool payment). |
| **High** | Authentication or CSRF bypass; SSRF bypass reaching internal/metadata endpoints (such as the embedded node RPC); webhook signature forgery; double-spend protection bypass; SQL injection or stored XSS in admin/checkout views. |
| **Medium** | Rate-limit bypass, invoice status manipulation without fund loss, denial-of-service against the checkout or webhook worker, or file-permission regressions on `.master_key` / database files. |
| **Low** | Minor information disclosure, non-exploitable UI display bugs, or hardening improvements without direct security impact. |

---

## Response Expectations & Disclosure Process

- **Acknowledgment:** Within **48 hours** of receiving a report.
- **Initial triage & severity assessment:** Within **5 business days**.
- **Remediation & coordinated disclosure:**
  - For **Critical** and **High** vulnerabilities, we will develop a fix and regression test privately and coordinate a release before public disclosure.
  - Once a patched release is available, we will publish a GitHub Security Advisory (and request a CVE where appropriate) crediting the reporter unless anonymity is requested.

---

## Safe Harbor

We welcome good-faith security research. If you test exclusively against your own local `devnet` or isolated ScruplePay instances, do not access third-party servers or funds, and report findings privately via GitHub Security Advisories, we consider your research authorized and will not pursue legal action.

---

## Operational Security Checklist for Self-Hosters

- Deploy behind a TLS-terminating reverse proxy (Caddy, Nginx, or Traefik) with `SCRUPLEPAY_PUBLIC_URL=https://...` and `SCRUPLEPAY_BIND_HOST=127.0.0.1`.
- Prefer watch-only cold wallets (`address_pool` or `v2` multisig `static_address`) for high-value stores; if using a hot wallet, keep only operational balances and sweep regularly to cold storage.
- Back up both your offline 24-word recovery phrase and `<SCRUPLEPAY_DATA_DIR>/.master_key` (or `SCRUPLEPAY_MASTER_KEY`) securely.
- Never publish the Scruple node RPC port (`18332`/`28332`) to the public internet, and never enable `SCRUPLEPAY_ALLOW_LOCAL_WEBHOOKS=true` in production.
