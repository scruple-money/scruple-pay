use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;

pub const EVENT_INVOICE_CREATED: &str = "invoice.created";
pub const EVENT_INVOICE_PROCESSING: &str = "invoice.processing";
pub const EVENT_INVOICE_SETTLED: &str = "invoice.settled";
pub const EVENT_INVOICE_EXPIRED: &str = "invoice.expired";
pub const EVENT_INVOICE_INVALID: &str = "invoice.invalid";
pub const EVENT_WEBHOOK_TEST: &str = "webhook.test";

pub const ALL_WEBHOOK_EVENTS: &[&str] = &[
    EVENT_INVOICE_CREATED,
    EVENT_INVOICE_PROCESSING,
    EVENT_INVOICE_SETTLED,
    EVENT_INVOICE_EXPIRED,
    EVENT_INVOICE_INVALID,
    EVENT_WEBHOOK_TEST,
];

pub fn validate_webhook_events(events: &[String]) -> Result<Vec<String>, String> {
    if events.is_empty() {
        return Err("at least one webhook event must be selected".to_string());
    }
    let mut normalized = Vec::with_capacity(events.len());
    for ev in events {
        let trimmed = ev.trim();
        if !ALL_WEBHOOK_EVENTS.contains(&trimmed) {
            return Err(format!(
                "unsupported webhook event {trimmed:?}; valid events are: {}",
                ALL_WEBHOOK_EVENTS.join(", ")
            ));
        }
        if !normalized
            .iter()
            .any(|existing: &String| existing == trimmed)
        {
            normalized.push(trimmed.to_string());
        }
    }
    Ok(normalized)
}

/// Sign a webhook payload as `sha256=<lowercase_hex(HMAC-SHA256(secret, "{timestamp}.{raw_body}"))>`.
pub fn sign_webhook_payload(secret: &str, timestamp: i64, raw_body: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(raw_body.as_bytes());
    let tag = mac.finalize().into_bytes();
    format!("sha256={}", hex::encode(tag))
}

/// Verify an `X-ScruplePay-Sig` header in constant time.
pub fn verify_webhook_signature(
    secret: &str,
    timestamp: i64,
    raw_body: &str,
    signature_header: &str,
) -> bool {
    let expected = sign_webhook_payload(secret, timestamp, raw_body);
    let a = expected.as_bytes();
    let b = signature_header.trim().as_bytes();
    if a.len() != b.len() {
        return false;
    }
    bool::from(a.ct_eq(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_signing_and_verification() {
        let sig = sign_webhook_payload(
            "whsec_test123",
            1700000000,
            r#"{"event":"invoice.settled"}"#,
        );
        assert!(sig.starts_with("sha256="));
        assert_eq!(sig.len(), 7 + 64);
        assert!(verify_webhook_signature(
            "whsec_test123",
            1700000000,
            r#"{"event":"invoice.settled"}"#,
            &sig
        ));
        assert!(!verify_webhook_signature(
            "whsec_wrong",
            1700000000,
            r#"{"event":"invoice.settled"}"#,
            &sig
        ));
        assert!(!verify_webhook_signature(
            "whsec_test123",
            1700000001,
            r#"{"event":"invoice.settled"}"#,
            &sig
        ));
    }
}
