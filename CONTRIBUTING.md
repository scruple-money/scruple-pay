# Contributing to ScruplePay

Thank you for your interest in contributing to **ScruplePay** — the open-source, self-hosted payment processor and checkout server for **Scruple (`XSL` / `℈`)**.

Because ScruplePay processes live cryptocurrency payments, merchant credentials, signed webhooks, and optional hot-wallet signing, contributions follow clear testing, formatting, and security standards.

---

## Prerequisites

- **Rust toolchain:** Stable Rust `1.80+` with `rustfmt` and `clippy` (`rustup component add rustfmt clippy`).
- **Node.js & npm:** Node.js `22+` and `npm`.
- **Docker & Docker Compose** (optional): For validating container builds and Compose stacks.
- **Upstream `scruple` binary** (for live devnet testing): Built from [`scruple-money/scruple`](https://github.com/scruple-money/scruple) (`v0.0.2`, `cargo build --release --bin scruple`), either in `PATH`, at `../scruple/target/release/scruple`, or pointed to via `SCRUPLE_BIN`.

---

## Repository Layout

| Path | Responsibility |
| --- | --- |
| [`backend/src/scruple/`](backend/src/scruple/) | Bech32m address validation, JSON-RPC gateway, BIP-39 SQIsign HD derivation, canonical tx builder & signer |
| [`backend/src/auth/`](backend/src/auth/) | Argon2id password hashing, session/CSRF handling, API key scopes, RFC 6238 TOTP 2FA |
| [`backend/src/core/`](backend/src/core/) | Invoice state machine, payment watcher, hot-wallet manager, SSRF-safe webhook dispatcher |
| [`backend/src/api/`](backend/src/api/) | Admin API, merchant REST API (`/api/v1`), OpenAPI 3.1 spec (`/api/docs`), SSE checkout streams |
| [`backend/src/mcp/`](backend/src/mcp/) | Streamable HTTP JSON-RPC 2.0 MCP server (`/mcp`) |
| [`backend/src/db/`](backend/src/db/) & [`backend/migrations/`](backend/migrations/) | SQLite (WAL) persistence and embedded SQLx migrations |
| [`frontend/`](frontend/) | Svelte 5 + Vite + TypeScript admin dashboard and hosted checkout UI |
| [`docker/`](docker/), [`Dockerfile`](Dockerfile), [`docker-compose.yml`](docker-compose.yml) | Multi-stage ScruplePay container and embedded/external Scruple node stacks |
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | System architecture, database schema, state machines, and API contracts |

---

## Local Development Workflow

### 1. Boot Local Devnet + ScruplePay

```bash
./scripts/dev-local.sh
```

This starts an isolated `scruple node --network devnet --txindex --no-listen --no-dns-seeds`, builds `frontend/dist` if missing, prints devnet wallet/mine/send commands, and serves ScruplePay at `http://127.0.0.1:8080`. Press `Ctrl+C` for clean teardown.

### 2. Frontend Hot-Reload (Optional)

With the backend running on `http://127.0.0.1:8080`, run Vite in a second terminal (proxies `/api`, `/mcp`, and `/healthz` to `:8080`):

```bash
cd frontend
npm ci
npm run dev
```

---

## Local Verification Gate (Required Before Opening a PR)

Run the exact checks enforced by GitHub Actions CI before pushing your branch:

```bash
# 1. Rust formatting
cargo fmt --all -- --check

# 2. Rust lints (all warnings denied)
cargo clippy --all-targets -- -D warnings

# 3. Rust unit & integration tests (with locked Cargo.lock)
cargo test --locked

# 4. Frontend typecheck & production build
cd frontend && npm run check && npm run build && cd ..

# 5. Docker Compose configuration validation (if Docker is installed)
docker compose config --quiet
docker compose -f docker-compose.external-node.yml config --quiet
```

To also run the ignored live-devnet integration tests against a local `scruple` binary:

```bash
SCRUPLE_BIN=/path/to/scruple cargo test --locked -- --ignored
```

---

## Pull Request Guidelines

1. **Discuss large changes first:** Open a GitHub issue before starting major architectural or API changes. **Never** open public issues for security vulnerabilities — follow [`SECURITY.md`](SECURITY.md).
2. **Keep PRs focused and atomic:** One logical change per PR; avoid mixing unrelated formatting changes with feature or security fixes.
3. **Add tests:**
   - Bug fixes must include a regression test that fails before the fix and passes after.
   - Changes touching auth, 2FA, hot-wallet signing, invoice transitions, RBAC, or webhook SSRF guards must include edge-case/negative test coverage.
4. **Preserve security invariants:**
   - Never log or persist mnemonics, plaintext hot-wallet seeds, TOTP secrets, session tokens, API keys, or RPC cookies.
   - Keep `Cargo.lock` and `frontend/package-lock.json` updated and committed whenever dependencies change.
   - Never commit `.env`, `.master_key`, SQLite `.db` files, or machine-specific paths.
5. **Update documentation:** Keep [`README.md`](README.md), [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), and [`CHANGELOG.md`](CHANGELOG.md) (`[Unreleased]`) aligned with user-facing or API changes.
6. **Commit messages:** Use clear, imperative subjects (e.g., `fix(webhooks): reject IPv4-mapped IPv6 loopback targets`, `feat(checkout): add invoice receipt copy button`).

---

## Code of Conduct

All contributors and community members are expected to uphold our [Code of Conduct](CODE_OF_CONDUCT.md).
