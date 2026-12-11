use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::request::Parts;
use axum::http::HeaderMap;
use std::convert::Infallible;

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone)]
struct Bucket {
    tokens: f64,
    last_refill: Instant,
}

/// In-memory per-IP token-bucket rate limiter.
#[derive(Clone)]
pub struct RateLimiter {
    capacity: f64,
    refill_per_sec: f64,
    buckets: Arc<Mutex<HashMap<IpAddr, Bucket>>>,
}

impl RateLimiter {
    pub fn per_minute(max_requests: u32) -> Self {
        let cap = f64::from(max_requests.max(1));
        Self {
            capacity: cap,
            refill_per_sec: cap / 60.0,
            buckets: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn check(&self, ip: IpAddr) -> AppResult<()> {
        let now = Instant::now();
        let mut map = self.buckets.lock().unwrap_or_else(|e| e.into_inner());

        // Prevent unbounded memory growth under IP-spray attacks.
        if map.len() > 10_000 {
            let stale_cutoff = Duration::from_secs(300);
            map.retain(|_, b| now.duration_since(b.last_refill) < stale_cutoff);
        }

        let bucket = map.entry(ip).or_insert_with(|| Bucket {
            tokens: self.capacity,
            last_refill: now,
        });

        let elapsed = now.duration_since(bucket.last_refill).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * self.refill_per_sec).min(self.capacity);
        bucket.last_refill = now;

        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            Ok(())
        } else {
            Err(AppError::TooManyRequests)
        }
    }
}

#[derive(Clone)]
pub struct RateLimiters {
    /// Auth login / setup: 10 req / min
    pub auth: RateLimiter,
    /// Authenticated TOTP / 2FA verification endpoints: 15 req / min
    pub totp: RateLimiter,
    /// Public checkout API & SSE connects: 120 req / min
    pub checkout: RateLimiter,
    /// Public checkout ecash token redemption (STARK prove): 10 req / min
    pub checkout_ecash: RateLimiter,
    /// Admin heavy ecash wallet operations (consolidate / migrate / receive): 15 req / min
    pub ecash_admin: RateLimiter,
    /// Merchant API & MCP: 300 req / min
    pub api: RateLimiter,
}

impl Default for RateLimiters {
    fn default() -> Self {
        Self {
            auth: RateLimiter::per_minute(10),
            totp: RateLimiter::per_minute(15),
            checkout: RateLimiter::per_minute(120),
            checkout_ecash: RateLimiter::per_minute(10),
            ecash_admin: RateLimiter::per_minute(15),
            api: RateLimiter::per_minute(300),
        }
    }
}

/// Extractor that resolves client IP from `ConnectInfo<SocketAddr>`, falling back to
/// `X-Forwarded-For` and finally `127.0.0.1` (for in-process tower `oneshot` tests).
#[derive(Debug, Clone, Copy)]
pub struct ClientIp(pub IpAddr);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let connect_info = parts.extensions.get::<ConnectInfo<SocketAddr>>().copied();
        Ok(Self(extract_client_ip(connect_info, &parts.headers)))
    }
}

/// Extract client IP address from `ConnectInfo<SocketAddr>`, falling back to `X-Forwarded-For` / `127.0.0.1`.
pub fn extract_client_ip(
    connect_info: Option<ConnectInfo<SocketAddr>>,
    headers: &HeaderMap,
) -> IpAddr {
    if let Some(ConnectInfo(addr)) = connect_info {
        return addr.ip();
    }
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(first) = xff.split(',').next() {
            if let Ok(ip) = first.trim().parse::<IpAddr>() {
                return ip;
            }
        }
    }
    IpAddr::V4(Ipv4Addr::LOCALHOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limiter_blocks_after_capacity() {
        let limiter = RateLimiter::per_minute(3);
        let ip = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        assert!(limiter.check(ip).is_ok());
        assert!(limiter.check(ip).is_ok());
        assert!(limiter.check(ip).is_ok());
        assert!(matches!(limiter.check(ip), Err(AppError::TooManyRequests)));

        let other_ip = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));
        assert!(limiter.check(other_ip).is_ok());
    }
}
