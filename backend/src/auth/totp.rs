//! RFC 6238 TOTP (HMAC-SHA1, 6 digits, 30s period, ±1 step window) and
//! single-use recovery code generation/hashing.

use chrono::Utc;
use data_encoding::BASE32_NOPAD;
use hmac::{Hmac, KeyInit, Mac};
use rand::RngCore;
use sha1::Sha1;
use zeroize::Zeroizing;

use crate::auth::crypto::{constant_time_eq, sha256_hex};

type HmacSha1 = Hmac<Sha1>;

pub const TOTP_ISSUER: &str = "ScruplePay";
pub const TOTP_DIGITS: u32 = 6;
pub const TOTP_PERIOD_SECS: u64 = 30;
pub const TOTP_DRIFT_STEPS: i64 = 1;
pub const TOTP_SECRET_BYTES: usize = 20;
pub const RECOVERY_CODE_COUNT: usize = 10;

/// 32-character unambiguous Crockford-like alphabet (excludes 0, 1, I, O).
const RECOVERY_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// Generate a fresh 20-byte CSPRNG TOTP secret encoded as unpadded Base32.
pub fn generate_totp_secret() -> Zeroizing<String> {
    let mut bytes = Zeroizing::new([0u8; TOTP_SECRET_BYTES]);
    rand::rngs::OsRng.fill_bytes(&mut *bytes);
    Zeroizing::new(BASE32_NOPAD.encode(&*bytes))
}

/// Decode a Base32 TOTP secret (tolerating whitespace, hyphens, lowercase, or trailing `=`).
pub fn decode_totp_secret(secret_base32: &str) -> Result<Zeroizing<Vec<u8>>, String> {
    let cleaned: String = secret_base32
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-' && *c != '=')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if cleaned.is_empty() {
        return Err("TOTP secret is empty".to_string());
    }
    let decoded = BASE32_NOPAD
        .decode(cleaned.as_bytes())
        .map_err(|e| format!("invalid Base32 TOTP secret: {e}"))?;
    if decoded.len() < 10 {
        return Err("TOTP secret is too short".to_string());
    }
    Ok(Zeroizing::new(decoded))
}

/// Percent-encode an email label for safe embedding inside an `otpauth://` URI path segment.
fn encode_otpauth_account(email: &str) -> String {
    let mut out = String::with_capacity(email.len());
    for b in email.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'@' | b'+' => {
                out.push(*b as char);
            }
            _ => {
                out.push_str(&format!("%{:02X}", b));
            }
        }
    }
    out
}

/// Build an RFC/Google Authenticator compatible `otpauth://totp/...` URI.
pub fn build_otpauth_uri(account_email: &str, secret_base32: &str) -> String {
    let encoded_account = encode_otpauth_account(account_email.trim());
    format!(
        "otpauth://totp/{TOTP_ISSUER}:{encoded_account}?secret={secret_base32}&issuer={TOTP_ISSUER}&algorithm=SHA1&digits={TOTP_DIGITS}&period={TOTP_PERIOD_SECS}"
    )
}

/// Normalize a user-supplied 6-digit TOTP code (strips spaces/hyphens).
/// Returns `None` if it is not strictly 6 ASCII digits.
pub fn normalize_totp_code(input: &str) -> Option<String> {
    let digits: String = input
        .chars()
        .filter(|c| !c.is_ascii_whitespace() && *c != '-')
        .collect();
    if digits.len() == TOTP_DIGITS as usize && digits.bytes().all(|b| b.is_ascii_digit()) {
        Some(digits)
    } else {
        None
    }
}

/// Compute the 6-digit RFC 6238 / RFC 4226 HOTP code for `secret_bytes` at time step `step`.
pub fn compute_totp_code(secret_bytes: &[u8], step: i64) -> Result<String, String> {
    if step < 0 {
        return Err("TOTP time step cannot be negative".to_string());
    }
    let counter = (step as u64).to_be_bytes();
    let mut mac = HmacSha1::new_from_slice(secret_bytes)
        .map_err(|e| format!("invalid HMAC-SHA1 key: {e}"))?;
    mac.update(&counter);
    let digest = mac.finalize().into_bytes();

    let offset = (digest[19] & 0x0f) as usize;
    let bin_code = ((u32::from(digest[offset] & 0x7f)) << 24)
        | ((u32::from(digest[offset + 1])) << 16)
        | ((u32::from(digest[offset + 2])) << 8)
        | u32::from(digest[offset + 3]);

    let modulo = 10u32.pow(TOTP_DIGITS);
    Ok(format!(
        "{:0width$}",
        bin_code % modulo,
        width = TOTP_DIGITS as usize
    ))
}

/// Compute the current 30-second TOTP time step from UTC Unix time.
pub fn current_time_step() -> i64 {
    Utc::now().timestamp().div_euclid(TOTP_PERIOD_SECS as i64)
}

/// Verify a 6-digit TOTP code against `secret_base32` at `unix_ts` within ±1 time step.
/// Scans all candidate steps in constant time and returns `Some(matched_step)` on match.
pub fn verify_totp_at(secret_base32: &str, code: &str, unix_ts: i64) -> Option<i64> {
    let normalized = normalize_totp_code(code)?;
    let secret_bytes = decode_totp_secret(secret_base32).ok()?;
    let center_step = unix_ts.div_euclid(TOTP_PERIOD_SECS as i64);

    let mut matched: Option<i64> = None;
    for delta in -TOTP_DRIFT_STEPS..=TOTP_DRIFT_STEPS {
        let candidate_step = center_step + delta;
        if candidate_step < 0 {
            continue;
        }
        if let Ok(expected) = compute_totp_code(&secret_bytes, candidate_step) {
            if constant_time_eq(&expected, &normalized) && matched.is_none() {
                matched = Some(candidate_step);
            }
        }
    }
    matched
}

/// Verify a 6-digit TOTP code against `secret_base32` using current UTC time (±1 step window).
pub fn verify_totp_now(secret_base32: &str, code: &str) -> Option<i64> {
    verify_totp_at(secret_base32, code, Utc::now().timestamp())
}

/// Generate 10 high-entropy single-use recovery codes formatted `XXXXX-XXXXX`.
pub fn generate_recovery_codes() -> Vec<String> {
    let mut codes = Vec::with_capacity(RECOVERY_CODE_COUNT);
    let mut buf = [0u8; 10];
    for _ in 0..RECOVERY_CODE_COUNT {
        rand::rngs::OsRng.fill_bytes(&mut buf);
        let mut s = String::with_capacity(11);
        for (idx, b) in buf.iter().enumerate() {
            if idx == 5 {
                s.push('-');
            }
            s.push(RECOVERY_ALPHABET[(b & 0x1f) as usize] as char);
        }
        codes.push(s);
    }
    codes
}

/// Normalize a recovery code by keeping only ASCII alphanumeric characters and uppercasing.
pub fn normalize_recovery_code(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Hash a user's recovery code per Architecture Section 11.3:
/// `SHA-256("scruplepay-recovery-v1:" || user_id || ":" || normalized_alnum_upper)`.
pub fn hash_recovery_code(user_id: &str, code: &str) -> String {
    let normalized = normalize_recovery_code(code);
    sha256_hex(&format!("scruplepay-recovery-v1:{user_id}:{normalized}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_sha1_vectors() {
        // RFC 6238 Appendix B SHA-1 test secret: ASCII "12345678901234567890"
        let secret_bytes = b"12345678901234567890";
        let secret_b32 = BASE32_NOPAD.encode(secret_bytes);

        // RFC 6238 8-digit vectors truncated to 6 digits:
        // t = 59 -> 94287082 -> 287082
        // t = 1111111109 -> 07081804 -> 081804
        // t = 1111111111 -> 14050471 -> 050471
        // t = 1234567890 -> 89005924 -> 005924
        // t = 2000000000 -> 69279037 -> 279037
        let vectors = [
            (59i64, "287082"),
            (1_111_111_109, "081804"),
            (1_111_111_111, "050471"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
        ];

        for (ts, expected) in vectors {
            let step = ts / 30;
            assert_eq!(compute_totp_code(secret_bytes, step).unwrap(), expected);
            assert_eq!(verify_totp_at(&secret_b32, expected, ts), Some(step));
        }

        // ±1 step drift tolerance works, ±2 fails
        assert_eq!(verify_totp_at(&secret_b32, "287082", 59 + 30), Some(1));
        assert_eq!(verify_totp_at(&secret_b32, "287082", 59 - 30), Some(1));
        assert_eq!(verify_totp_at(&secret_b32, "287082", 59 + 60), None);
        assert_eq!(verify_totp_at(&secret_b32, "000000", 59), None);
    }

    #[test]
    fn otpauth_uri_and_recovery_code_format() {
        let secret = generate_totp_secret();
        assert_eq!(decode_totp_secret(&secret).unwrap().len(), 20);

        let uri = build_otpauth_uri("admin@example.com", &secret);
        assert!(uri.starts_with("otpauth://totp/ScruplePay:admin@example.com?secret="));
        assert!(uri.contains("&issuer=ScruplePay&algorithm=SHA1&digits=6&period=30"));

        let codes = generate_recovery_codes();
        assert_eq!(codes.len(), 10);
        for c in &codes {
            assert_eq!(c.len(), 11);
            assert_eq!(c.as_bytes()[5], b'-');
            // Case-insensitive and dash-insensitive hashing
            let h1 = hash_recovery_code("u1", c);
            let h2 = hash_recovery_code("u1", &c.replace('-', " ").to_lowercase());
            assert_eq!(h1, h2);
            assert_ne!(h1, hash_recovery_code("u2", c));
        }
    }
}
