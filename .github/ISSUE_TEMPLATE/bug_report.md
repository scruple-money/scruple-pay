---
name: Bug report
about: Report a reproducible bug in ScruplePay (do NOT report security vulnerabilities here)
title: "[bug] "
labels: ["bug"]
assignees: ""
---

> **Security notice:** If this is a security vulnerability (2FA/auth bypass, hot-wallet key exposure, SSRF, forged invoice settlement, etc.), **do not** open a public issue. Report it privately via [GitHub Security Advisories](https://github.com/scruple-money/scruple-pay/security/advisories/new).

## Description

A clear and concise description of what went wrong.

## Steps to Reproduce

1. ...
2. ...
3. ...

## Expected Behavior

What you expected to happen.

## Actual Behavior

What actually happened (include relevant HTTP status codes, error messages, or UI behavior).

## Environment

- **ScruplePay version / commit:**
- **Deployment mode:** Docker Compose (embedded node) / Docker Compose (external node) / Local binary
- **Scruple network:** `mainnet` / `testnet` / `devnet`
- **Store wallet mode:** `address_pool` / `static_address` / `hot_wallet`
- **Upstream `scruple` version:** (e.g., `v0.0.2`)
- **OS / Browser (if UI issue):**

## Logs / Screenshots

Paste sanitized logs (redact any API keys, session cookies, webhook secrets, RPC tokens, or recovery phrases).
