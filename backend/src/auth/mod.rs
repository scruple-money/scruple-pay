//! Authentication, Argon2id hashing, HttpOnly sessions, CSRF, scoped API keys,
//! AES-256-GCM secret encryption, and rate limiting.

pub mod crypto;
pub mod rate_limit;
pub mod scopes;
pub mod session;
pub mod totp;
