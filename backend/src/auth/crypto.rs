use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, bail, Context, Result};
use argon2::password_hash::SaltString;
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version};
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine;
use rand::RngCore;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use url::Url;

const ENC_VERSION_PREFIX: &str = "v1:";

/// Encrypt a plaintext secret with AES-256-GCM using a fresh 96-bit CSPRNG nonce.
/// Output format: `v1:<base64(nonce_12 || ciphertext)>`.
pub fn encrypt_secret(master_key: &[u8; 32], plaintext: &str) -> Result<String> {
    let cipher =
        Aes256Gcm::new_from_slice(master_key).map_err(|_| anyhow!("invalid AES-256-GCM key"))?;
    let mut nonce_bytes = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);
    let ciphertext = cipher
        .encrypt(nonce, plaintext.as_bytes())
        .map_err(|_| anyhow!("AES-256-GCM encryption failed"))?;

    let mut combined = Vec::with_capacity(12 + ciphertext.len());
    combined.extend_from_slice(&nonce_bytes);
    combined.extend_from_slice(&ciphertext);

    Ok(format!(
        "{ENC_VERSION_PREFIX}{}",
        BASE64_STANDARD.encode(combined)
    ))
}

/// Decrypt a `v1:<base64(nonce || ciphertext)>` secret encrypted with `encrypt_secret`.
pub fn decrypt_secret(master_key: &[u8; 32], encoded: &str) -> Result<String> {
    let b64 = encoded
        .strip_prefix(ENC_VERSION_PREFIX)
        .ok_or_else(|| anyhow!("unsupported encrypted secret format"))?;
    let combined = BASE64_STANDARD
        .decode(b64)
        .context("invalid base64 in encrypted secret")?;
    if combined.len() < 12 + 16 {
        bail!("encrypted secret payload too short");
    }
    let (nonce_bytes, ciphertext) = combined.split_at(12);
    let cipher =
        Aes256Gcm::new_from_slice(master_key).map_err(|_| anyhow!("invalid AES-256-GCM key"))?;
    let nonce = Nonce::from_slice(nonce_bytes);
    let plaintext = cipher
        .decrypt(nonce, ciphertext)
        .map_err(|_| anyhow!("AES-256-GCM decryption failed (wrong master key or tampered data)"))?;
    String::from_utf8(plaintext).context("decrypted secret is not valid UTF-8")
}

/// Hash a password with Argon2id (`m=19456 KiB, t=2, p=1`, random 16-byte salt).
pub fn hash_password(password: &str) -> Result<String> {
    let params = Params::new(19_456, 2, 1, None)
        .map_err(|e| anyhow!("invalid Argon2id params: {e}"))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let salt = SaltString::generate(&mut rand::rngs::OsRng);
    let hash = argon2
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow!("Argon2id hashing failed: {e}"))?;
    Ok(hash.to_string())
}

/// Verify a plaintext password against a stored Argon2id PHC hash string.
pub fn verify_password(password: &str, phc_hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(phc_hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// Generate `num_bytes` of cryptographically secure randomness encoded as lowercase hex.
pub fn generate_hex_token(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

/// Compute lowercase hex SHA-256 digest of a UTF-8 string.
pub fn sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    hex::encode(hasher.finalize())
}

/// Constant-time string comparison.
pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let a_bytes = a.as_bytes();
    let b_bytes = b.as_bytes();
    if a_bytes.len() != b_bytes.len() {
        return false;
    }
    bool::from(a_bytes.ct_eq(b_bytes))
}

/// Generate a new scoped Merchant/MCP API key: returns `(plaintext_token, key_prefix, key_hash)`.
pub fn generate_api_key() -> (String, String, String) {
    let token = format!("sp_{}", generate_hex_token(32));
    let prefix = token.chars().take(12).collect::<String>();
    let hash = sha256_hex(&token);
    (token, prefix, hash)
}

/// Generate a new webhook signing secret (`whsec_` + 48 hex chars).
pub fn generate_webhook_secret() -> String {
    format!("whsec_{}", generate_hex_token(24))
}

/// Generate a new invoice ID (`inv_` + 24 random hex chars).
pub fn generate_invoice_id() -> String {
    format!("inv_{}", generate_hex_token(12))
}

/// Generate a new webhook delivery ID (`whd_` + 24 random hex chars).
pub fn generate_delivery_id() -> String {
    format!("whd_{}", generate_hex_token(12))
}

/// Validate a user-supplied URL (e.g., `redirect_url`, `logo_url`) to allow only `http://` or `https://`.
pub fn validate_http_url(input: &str) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_string());
    }
    if trimmed.len() > 2048 {
        return Err("URL exceeds maximum length of 2048 characters".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("invalid URL: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "URL scheme {other:?} is not allowed (only http and https are permitted)"
            ));
        }
    }
    if parsed.host_str().is_none() {
        return Err("URL must include a hostname".to_string());
    }
    Ok(parsed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_gcm_roundtrip_and_tamper_detection() {
        let key = [0x42u8; 32];
        let enc = encrypt_secret(&key, "whsec_super_secret").unwrap();
        assert!(enc.starts_with("v1:"));
        assert_ne!(enc, "whsec_super_secret");
        let dec = decrypt_secret(&key, &enc).unwrap();
        assert_eq!(dec, "whsec_super_secret");

        let wrong_key = [0x99u8; 32];
        assert!(decrypt_secret(&wrong_key, &enc).is_err());
    }

    #[test]
    fn argon2id_roundtrip() {
        let hash = hash_password("correct-horse-battery-staple").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("correct-horse-battery-staple", &hash));
        assert!(!verify_password("wrong-password", &hash));
    }

    #[test]
    fn url_validation_blocks_xss_schemes() {
        assert!(validate_http_url("https://shop.example.com/thanks").is_ok());
        assert!(validate_http_url("http://localhost:3000/cb").is_ok());
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("data:text/html,hi").is_err());
        assert!(validate_http_url("ftp://example.com").is_err());
    }
}
