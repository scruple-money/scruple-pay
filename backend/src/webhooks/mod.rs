//! HMAC-SHA256 webhook signing, SSRF-protected delivery client, and exponential backoff worker.

pub mod dispatcher;
pub mod signing;
pub mod ssrf;
