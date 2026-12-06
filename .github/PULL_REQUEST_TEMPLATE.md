## Summary

<!-- Describe what this PR changes and why. Link any related issue(s). -->

Closes #

## Type of Change

- [ ] Bug fix (non-breaking)
- [ ] New feature / UX enhancement (non-breaking)
- [ ] Security hardening / adversarial test coverage
- [ ] Documentation / CI / tooling
- [ ] Breaking API or database schema change

## Security & Quality Checklist

- [ ] Watch-only guarantees, hot-wallet seed encryption, TOTP 2FA send enforcement, RBAC, and webhook SSRF protections are preserved.
- [ ] No private keys, mnemonics, TOTP secrets, session tokens, API keys, `.master_key`, `.env`, or local machine paths are logged or committed.
- [ ] Added or updated tests covering the change and relevant edge cases.
- [ ] Verified locally:
  - `cargo fmt --all -- --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test --locked`
  - `cd frontend && npm run check && npm run build`
  - `docker compose config --quiet`
- [ ] Updated `README.md`, `docs/ARCHITECTURE.md`, and/or `CHANGELOG.md` if user-facing behavior changed.
