//! Strict pre-validation for SIP-0002 bearer tokens, quote IDs, and SSRF-safe mint guardian URLs.

use std::collections::HashSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::Client;
use scruple_cash_core::{
    compute_commitment, compute_note_id, compute_nullifier, Hash32, TokenV1, BEARER_LOCK_HASH,
    MAX_SWAP_INPUTS, SUITE_PQ_STARK_BLAKE3,
};
use url::{Host, Url};

use crate::error::{AppError, AppResult};
use crate::types::ScrupleNetwork;
use crate::webhooks::ssrf::is_blocked_ip;

/// Strictly decoded and pre-validated unconditional bearer `TokenV1` ready for allowlist,
/// nullifier state pre-check, and amount checks.
#[derive(Clone)]
pub struct ValidatedBearerToken {
    pub raw_token: String,
    pub fed_id: Hash32,
    pub fed_id_hex: String,
    pub tree_id: u32,
    pub nullifiers: Vec<Hash32>,
    pub commitments: Vec<(u32, Hash32)>,
    pub total_in_grains: u64,
    pub memo: String,
}

impl fmt::Debug for ValidatedBearerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValidatedBearerToken")
            .field("raw_token", &"[REDACTED]")
            .field("fed_id_hex", &self.fed_id_hex)
            .field("tree_id", &self.tree_id)
            .field("nullifier_count", &self.nullifiers.len())
            .field("total_in_grains", &self.total_in_grains)
            .field("memo", &self.memo)
            .finish()
    }
}

/// Strictly decode `scashA...` via `TokenV1::decode_string` and enforce ALL pre-swap security rules:
/// - `suite_id == SUITE_PQ_STARK_BLAKE3 (0x01)`
/// - `1 <= notes.len() <= MAX_SWAP_INPUTS (4)`
/// - all notes in a single `tree_id`
/// - unconditional bearer only (`note.lock_desc.is_none()`)
/// - no duplicate `(tree_id, leaf_index)` or duplicate nullifiers
/// - checked grain summation > 0 and `<= i64::MAX`
pub fn prevalidate_bearer_token(raw: &str) -> AppResult<ValidatedBearerToken> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::bad_request(
            "ECASH_INVALID_TOKEN",
            "Ecash token cannot be empty",
        ));
    }

    let token = TokenV1::decode_string(trimmed).map_err(|err| {
        AppError::bad_request("ECASH_INVALID_TOKEN", format!("Invalid ecash token: {err}"))
    })?;

    if token.suite_id != SUITE_PQ_STARK_BLAKE3 {
        return Err(AppError::bad_request(
            "ECASH_INVALID_TOKEN",
            format!("Unsupported ecash cipher suite 0x{:02x}", token.suite_id),
        ));
    }

    if token.notes.is_empty() || token.notes.len() > MAX_SWAP_INPUTS {
        return Err(AppError::bad_request(
            "ECASH_INVALID_TOKEN",
            format!(
                "Ecash token must contain between 1 and {MAX_SWAP_INPUTS} notes (got {})",
                token.notes.len()
            ),
        ));
    }

    let first_tree_id = token.notes[0].tree_id;
    let mut total_in: u64 = 0;
    let mut seen_leaves: HashSet<(u32, u32)> = HashSet::with_capacity(token.notes.len());
    let mut seen_nullifiers: HashSet<Hash32> = HashSet::with_capacity(token.notes.len());
    let mut nullifiers: Vec<Hash32> = Vec::with_capacity(token.notes.len());
    let mut commitments: Vec<(u32, Hash32)> = Vec::with_capacity(token.notes.len());

    for note in &token.notes {
        if note.tree_id != first_tree_id {
            return Err(AppError::bad_request(
                "ECASH_INVALID_TOKEN",
                "All notes in a single ecash token must belong to the same commitment tree",
            ));
        }
        if note.lock_desc.is_some() {
            return Err(AppError::bad_request(
                "ECASH_LOCKED_TOKEN_UNSUPPORTED",
                "Locked ecash tokens (P2PK/HTLC) are not supported; please submit an unconditional bearer token",
            ));
        }
        if !seen_leaves.insert((note.tree_id, note.leaf_index)) {
            return Err(AppError::bad_request(
                "ECASH_INVALID_TOKEN",
                "Ecash token contains duplicate note leaf indices",
            ));
        }

        let note_id = compute_note_id(&note.secret);
        let cm = compute_commitment(
            &token.fed_id,
            note.tree_id,
            note.amount,
            &BEARER_LOCK_HASH,
            &note_id,
        )
        .map_err(|err| {
            AppError::bad_request(
                "ECASH_INVALID_TOKEN",
                format!("Invalid ecash note commitment: {err}"),
            )
        })?;
        let nf = compute_nullifier(&token.fed_id, note.tree_id, &cm, &note.secret);
        if !seen_nullifiers.insert(nf) {
            return Err(AppError::bad_request(
                "ECASH_INVALID_TOKEN",
                "Ecash token contains duplicate note nullifiers",
            ));
        }
        nullifiers.push(nf);
        commitments.push((note.leaf_index, cm));

        total_in = total_in.checked_add(note.amount).ok_or_else(|| {
            AppError::bad_request("ECASH_INVALID_TOKEN", "Ecash token amount overflows u64")
        })?;
    }

    if total_in == 0 {
        return Err(AppError::bad_request(
            "ECASH_INVALID_TOKEN",
            "Ecash token total amount must be greater than zero",
        ));
    }
    if i64::try_from(total_in).is_err() {
        return Err(AppError::bad_request(
            "ECASH_INVALID_TOKEN",
            "Ecash token amount exceeds maximum supported integer grains",
        ));
    }

    Ok(ValidatedBearerToken {
        raw_token: trimmed.to_string(),
        fed_id: token.fed_id,
        fed_id_hex: hex::encode(token.fed_id),
        tree_id: first_tree_id,
        nullifiers,
        commitments,
        total_in_grains: total_in,
        memo: token.memo,
    })
}

/// Strictly validate an ecash mint/melt `quote_id` before interpolating into mint URL paths.
/// Prevents path traversal (`../`), query injection (`?`), or fragment injection (`#`).
pub fn validate_quote_id(quote_id: &str) -> AppResult<&str> {
    let trimmed = quote_id.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(AppError::bad_request(
            "INVALID_QUOTE_ID",
            "quote_id must be 1..=128 ASCII alphanumeric, underscore, or hyphen characters",
        ));
    }
    Ok(trimmed)
}

/// Returns `true` for IPs that must ALWAYS be blocked even when `allow_local` is enabled
/// (cloud metadata / link-local, unspecified, broadcast, multicast, IPv4-mapped metadata).
pub fn is_always_blocked_mint_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_always_blocked_ipv4(v4),
        IpAddr::V6(v6) => is_always_blocked_ipv6(v6),
    }
}

fn is_always_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_link_local() // 169.254.0.0/16 (AWS/GCP/Azure IMDS)
        || ip.is_unspecified() // 0.0.0.0
        || octets[0] == 0 // 0.0.0.0/8
        || ip.is_broadcast()
        || ip.is_multicast()
}

fn is_always_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_always_blocked_ipv4(mapped);
    }
    let segs = ip.segments();
    ip.is_unspecified()
        || ip.is_multicast()
        || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (segs[0] & 0xffc0) == 0xfec0 // fec0::/10 deprecated site-local
}

fn is_metadata_hostname(lower_no_dot: &str) -> bool {
    lower_no_dot == "metadata.google.internal"
        || lower_no_dot == "metadata.internal"
        || lower_no_dot == "metadata"
        || lower_no_dot.ends_with(".metadata.internal")
        || lower_no_dot == "instance-data"
}

/// Validate a guardian mint URL against SSRF rules.
/// - Always permits `https://` to globally routable hosts.
/// - Permits `http://` and local/private hosts ONLY when `allow_local` is enabled (which defaults
///   to `true` on `devnet` via `SCRUPLE_MINT_ALLOW_LOCAL`, and `false` on `testnet`/`mainnet`).
/// - Unconditionally blocks cloud metadata & link-local IPs/hostnames (IPv4 `169.254/16`,
///   IPv6 `fe80::/10`, `::ffff:169.254.0.0/112`, `metadata.google.internal`), trailing-dot bypasses,
///   embedded credentials, and non-http(s) schemes.
pub fn validate_mint_url(
    raw_url: &str,
    _network: ScrupleNetwork,
    allow_local: bool,
) -> Result<String, String> {
    let trimmed = raw_url.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err("Mint URL must be between 1 and 2048 characters".to_string());
    }

    let parsed = Url::parse(trimmed).map_err(|e| format!("Invalid mint URL: {e}"))?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return Err(format!(
            "Mint URL scheme {scheme:?} is not allowed (must be https://, or http:// when SCRUPLE_MINT_ALLOW_LOCAL=true)"
        ));
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("Mint URL must not contain embedded credentials".to_string());
    }

    let Some(host) = parsed.host() else {
        return Err("Mint URL must include a host".to_string());
    };

    let is_local_dev_host = match &host {
        Host::Ipv4(v4) => v4.is_loopback(),
        Host::Ipv6(v6) => {
            v6.is_loopback()
                || v6
                    .to_ipv4_mapped()
                    .map(|v4| v4.is_loopback())
                    .unwrap_or(false)
        }
        Host::Domain(d) => {
            let lower = d.trim_end_matches('.').to_ascii_lowercase();
            lower == "localhost" || lower.ends_with(".localhost") || lower == "host.docker.internal"
        }
    };

    if scheme == "http" && !(allow_local && is_local_dev_host) {
        return Err(
            "Mint URL must use https:// (http:// is only allowed for local hosts when SCRUPLE_MINT_ALLOW_LOCAL=true)"
                .to_string(),
        );
    }

    // SSRF IP/domain checks.
    match &host {
        Host::Ipv4(v4) => {
            let ip = IpAddr::V4(*v4);
            if is_always_blocked_mint_ip(ip) || (!allow_local && is_blocked_ip(ip)) {
                return Err(format!("Mint host IP {v4} is blocked by SSRF policy"));
            }
        }
        Host::Ipv6(v6) => {
            let ip = IpAddr::V6(*v6);
            if is_always_blocked_mint_ip(ip) || (!allow_local && is_blocked_ip(ip)) {
                return Err(format!("Mint host IP {v6} is blocked by SSRF policy"));
            }
        }
        Host::Domain(domain) => {
            let lower = domain.trim_end_matches('.').to_ascii_lowercase();
            if lower.is_empty() {
                return Err("Mint URL hostname cannot be empty".to_string());
            }
            if is_metadata_hostname(&lower) {
                return Err(format!(
                    "Mint hostname {domain:?} is blocked by SSRF policy"
                ));
            }
            let is_private_domain = lower == "localhost"
                || lower.ends_with(".localhost")
                || lower.ends_with(".local")
                || lower.ends_with(".internal")
                || lower == "host.docker.internal";
            if is_private_domain && !allow_local {
                return Err(format!(
                    "Mint hostname {domain:?} is blocked by SSRF policy"
                ));
            }
        }
    }

    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

/// Validate a mint URL syntactically AND resolve DNS to verify every resolved A/AAAA IP against
/// the SSRF denylist, returning `(canonical_url, Option<(domain, pinned_socket_addr)>)`.
pub async fn validate_mint_url_and_resolve(
    raw_url: &str,
    network: ScrupleNetwork,
    allow_local: bool,
) -> Result<(String, Option<(String, SocketAddr)>), String> {
    let clean = validate_mint_url(raw_url, network, allow_local)?;
    let parsed = Url::parse(&clean).map_err(|e| format!("Invalid mint URL: {e}"))?;
    let port = parsed
        .port_or_known_default()
        .ok_or_else(|| "Mint URL missing port".to_string())?;

    match parsed.host() {
        Some(Host::Domain(domain)) => {
            let lookup_domain = domain.trim_end_matches('.');
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((lookup_domain, port))
                .await
                .map_err(|e| format!("DNS resolution failed for mint host {domain}: {e}"))?
                .collect();
            if addrs.is_empty() {
                return Err(format!(
                    "DNS resolution returned no addresses for mint host {domain}"
                ));
            }
            for addr in &addrs {
                let ip = addr.ip();
                if is_always_blocked_mint_ip(ip) || (!allow_local && is_blocked_ip(ip)) {
                    return Err(format!(
                        "Mint host {domain} resolved to blocked IP {ip} (SSRF protection)"
                    ));
                }
            }
            Ok((clean, Some((domain.to_string(), addrs[0]))))
        }
        Some(Host::Ipv4(v4)) => {
            let ip = IpAddr::V4(v4);
            if is_always_blocked_mint_ip(ip) || (!allow_local && is_blocked_ip(ip)) {
                return Err(format!("Mint host IP {v4} is blocked by SSRF policy"));
            }
            Ok((clean, None))
        }
        Some(Host::Ipv6(v6)) => {
            let ip = IpAddr::V6(v6);
            if is_always_blocked_mint_ip(ip) || (!allow_local && is_blocked_ip(ip)) {
                return Err(format!("Mint host IP {v6} is blocked by SSRF policy"));
            }
            Ok((clean, None))
        }
        None => Err("Mint URL missing host".to_string()),
    }
}

/// Build an SSRF-safe `reqwest::Client` with redirects disabled and optional DNS-pinned `SocketAddr`.
pub async fn build_ssrf_safe_mint_client(
    raw_url: &str,
    network: ScrupleNetwork,
    allow_local: bool,
) -> Result<(Client, String), String> {
    let (clean, pinned) = validate_mint_url_and_resolve(raw_url, network, allow_local).await?;
    let mut builder = Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(5));
    if let Some((domain, addr)) = pinned {
        builder = builder.resolve(&domain, addr);
    }
    let client = builder
        .build()
        .map_err(|e| format!("failed to build mint HTTP client: {e}"))?;
    Ok((client, clean))
}

pub fn parse_federation_id_hex(fed_id_hex: &str) -> AppResult<Hash32> {
    let trimmed = fed_id_hex.trim().to_ascii_lowercase();
    let bytes = hex::decode(&trimmed).map_err(|_| {
        AppError::bad_request(
            "INVALID_FEDERATION_ID",
            "federation_id must be a 64-character lowercase hex string",
        )
    })?;
    if bytes.len() != 32 {
        return Err(AppError::bad_request(
            "INVALID_FEDERATION_ID",
            "federation_id must decode to exactly 32 bytes",
        ));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use scruple_cash_core::{CompactNote, TOKEN_VERSION_V1};

    #[test]
    fn mint_url_validation_enforces_https_and_ssrf() {
        // HTTPS public always allowed.
        assert!(validate_mint_url(
            "https://mint.testnet.scruple.money/",
            ScrupleNetwork::Mainnet,
            false
        )
        .is_ok());
        assert_eq!(
            validate_mint_url(
                "https://mint.testnet.scruple.money/",
                ScrupleNetwork::Mainnet,
                false
            )
            .unwrap(),
            "https://mint.testnet.scruple.money"
        );

        // Local HTTP & host.docker.internal require explicit allow_local = true (never implicit on Testnet/Mainnet).
        assert!(validate_mint_url("http://127.0.0.1:3338", ScrupleNetwork::Devnet, true).is_ok());
        assert!(validate_mint_url("http://localhost:3338", ScrupleNetwork::Devnet, true).is_ok());
        assert!(validate_mint_url("http://[::1]:3338", ScrupleNetwork::Devnet, true).is_ok());
        assert!(validate_mint_url(
            "http://host.docker.internal:8090",
            ScrupleNetwork::Devnet,
            true
        )
        .is_ok());
        assert!(validate_mint_url(
            "http://host.docker.internal:8090",
            ScrupleNetwork::Testnet,
            false
        )
        .is_err());
        assert!(
            validate_mint_url("http://127.0.0.1:3338", ScrupleNetwork::Testnet, false).is_err()
        );
        assert!(validate_mint_url(
            "http://host.docker.internal:8090",
            ScrupleNetwork::Mainnet,
            false
        )
        .is_err());
        assert!(validate_mint_url(
            "http://host.docker.internal:8090",
            ScrupleNetwork::Mainnet,
            true
        )
        .is_ok());
        assert!(
            validate_mint_url("http://127.0.0.1:3338", ScrupleNetwork::Mainnet, false).is_err()
        );
        assert!(validate_mint_url("http://127.0.0.1:3338", ScrupleNetwork::Mainnet, true).is_ok());

        // Trailing-dot FQDN bypasses MUST be blocked!
        assert!(validate_mint_url("https://localhost./", ScrupleNetwork::Mainnet, false).is_err());
        assert!(validate_mint_url(
            "https://metadata.google.internal./",
            ScrupleNetwork::Devnet,
            true
        )
        .is_err());
        assert!(
            validate_mint_url("https://metadata.internal./", ScrupleNetwork::Devnet, true).is_err()
        );
        assert!(validate_mint_url("https://foo.local./", ScrupleNetwork::Testnet, false).is_err());
        assert!(validate_mint_url(
            "https://host.docker.internal./",
            ScrupleNetwork::Testnet,
            false
        )
        .is_err());

        // Cloud metadata & IPv6 link-local/mapped IMDS MUST be blocked EVEN when allow_local = true!
        assert!(validate_mint_url(
            "https://169.254.169.254/latest",
            ScrupleNetwork::Devnet,
            true
        )
        .is_err());
        assert!(validate_mint_url(
            "https://[::ffff:169.254.169.254]/latest",
            ScrupleNetwork::Devnet,
            true
        )
        .is_err());
        assert!(validate_mint_url("https://[fe80::1]/", ScrupleNetwork::Devnet, true).is_err());

        // HTTP public always blocked even when allow_local = true.
        assert!(
            validate_mint_url("http://mint.example.com", ScrupleNetwork::Devnet, true).is_err()
        );

        // Private LAN blocked when allow_local = false.
        assert!(
            validate_mint_url("https://10.0.0.5:3338", ScrupleNetwork::Testnet, false).is_err()
        );
        assert!(
            validate_mint_url("https://192.168.1.10:3338", ScrupleNetwork::Testnet, false).is_err()
        );

        // Embedded credentials and bogus schemes blocked.
        assert!(validate_mint_url(
            "https://user:pass@mint.example.com",
            ScrupleNetwork::Devnet,
            true
        )
        .is_err());
        assert!(validate_mint_url("file:///etc/passwd", ScrupleNetwork::Devnet, true).is_err());
    }

    #[test]
    fn quote_id_validation_blocks_path_traversal() {
        assert!(validate_quote_id("quote_abc-123").is_ok());
        assert!(validate_quote_id("  abc123  ").is_ok());
        assert!(validate_quote_id("").is_err());
        assert!(validate_quote_id("../v1/info").is_err());
        assert!(validate_quote_id("abc/def").is_err());
        assert!(validate_quote_id("abc?foo=bar").is_err());
        assert!(validate_quote_id("abc#frag").is_err());
        assert!(validate_quote_id(&"a".repeat(129)).is_err());
    }

    #[test]
    fn token_prevalidation_rejects_locked_mixed_tree_duplicates_overflow_and_too_many_notes() {
        let valid_note = CompactNote {
            tree_id: 0,
            leaf_index: 1,
            amount: 10_000,
            secret: [0x11; 32],
            lock_desc: None,
        };
        let valid_tok = TokenV1 {
            version: TOKEN_VERSION_V1,
            suite_id: SUITE_PQ_STARK_BLAKE3,
            fed_id: [0x22; 32],
            gateway_url: "http://127.0.0.1:3338".to_string(),
            memo: "inv_1".to_string(),
            notes: vec![valid_note.clone()],
        }
        .encode_string()
        .unwrap();

        let parsed = prevalidate_bearer_token(&valid_tok).unwrap();
        assert_eq!(parsed.total_in_grains, 10_000);
        assert_eq!(parsed.fed_id_hex, hex::encode([0x22; 32]));
        assert_eq!(parsed.nullifiers.len(), 1);
        // Debug MUST redact raw_token!
        let dbg = format!("{parsed:?}");
        assert!(dbg.contains("[REDACTED]"));
        assert!(!dbg.contains(&valid_tok));

        // Duplicate note (same leaf_index/secret) MUST be rejected!
        let dup_tok = TokenV1 {
            version: TOKEN_VERSION_V1,
            suite_id: SUITE_PQ_STARK_BLAKE3,
            fed_id: [0x22; 32],
            gateway_url: "http://127.0.0.1:3338".to_string(),
            memo: String::new(),
            notes: vec![valid_note.clone(), valid_note.clone()],
        }
        .encode_string()
        .unwrap();
        let dup_err = prevalidate_bearer_token(&dup_tok).unwrap_err();
        assert!(matches!(
            dup_err,
            AppError::BadRequest {
                code: "ECASH_INVALID_TOKEN",
                ..
            }
        ));

        // Duplicate nullifier with different leaf_index MUST also be rejected!
        let mut dup_nf_note = valid_note.clone();
        dup_nf_note.leaf_index = 2;
        let dup_nf_tok = TokenV1 {
            version: TOKEN_VERSION_V1,
            suite_id: SUITE_PQ_STARK_BLAKE3,
            fed_id: [0x22; 32],
            gateway_url: String::new(),
            memo: String::new(),
            notes: vec![valid_note.clone(), dup_nf_note],
        }
        .encode_string()
        .unwrap();
        assert!(prevalidate_bearer_token(&dup_nf_tok).is_err());

        // Total > i64::MAX MUST be rejected!
        let big_note_1 = CompactNote {
            tree_id: 0,
            leaf_index: 10,
            amount: (1u64 << 62) - 1,
            secret: [0x31; 32],
            lock_desc: None,
        };
        let big_note_2 = CompactNote {
            tree_id: 0,
            leaf_index: 11,
            amount: (1u64 << 62) - 1,
            secret: [0x32; 32],
            lock_desc: None,
        };
        let big_note_3 = CompactNote {
            tree_id: 0,
            leaf_index: 12,
            amount: 100,
            secret: [0x33; 32],
            lock_desc: None,
        };
        let over_i64_tok = TokenV1 {
            version: TOKEN_VERSION_V1,
            suite_id: SUITE_PQ_STARK_BLAKE3,
            fed_id: [0x22; 32],
            gateway_url: String::new(),
            memo: String::new(),
            notes: vec![big_note_1, big_note_2, big_note_3],
        }
        .encode_string()
        .unwrap();
        assert!(prevalidate_bearer_token(&over_i64_tok).is_err());

        // Locked token rejected with ECASH_LOCKED_TOKEN_UNSUPPORTED.
        let mut locked_note = valid_note.clone();
        locked_note.lock_desc = Some(vec![0x01, 0x02, 0x03]);
        let locked_tok = TokenV1 {
            version: TOKEN_VERSION_V1,
            suite_id: SUITE_PQ_STARK_BLAKE3,
            fed_id: [0x22; 32],
            gateway_url: "http://127.0.0.1:3338".to_string(),
            memo: String::new(),
            notes: vec![locked_note],
        }
        .encode_string()
        .unwrap();
        let err = prevalidate_bearer_token(&locked_tok).unwrap_err();
        assert!(matches!(
            err,
            AppError::BadRequest {
                code: "ECASH_LOCKED_TOKEN_UNSUPPORTED",
                ..
            }
        ));

        // Mixed tree_id rejected.
        let mut other_tree = valid_note.clone();
        other_tree.tree_id = 1;
        other_tree.leaf_index = 2;
        other_tree.secret = [0x12; 32];
        let mixed_tok = TokenV1 {
            version: TOKEN_VERSION_V1,
            suite_id: SUITE_PQ_STARK_BLAKE3,
            fed_id: [0x22; 32],
            gateway_url: String::new(),
            memo: String::new(),
            notes: vec![valid_note.clone(), other_tree],
        }
        .encode_string()
        .unwrap();
        assert!(prevalidate_bearer_token(&mixed_tok).is_err());

        // > 4 notes rejected.
        let mut five_notes = Vec::new();
        for i in 0..5u8 {
            five_notes.push(CompactNote {
                tree_id: 0,
                leaf_index: u32::from(i),
                amount: 10_000,
                secret: [0x40 + i; 32],
                lock_desc: None,
            });
        }
        let too_many_tok = TokenV1 {
            version: TOKEN_VERSION_V1,
            suite_id: SUITE_PQ_STARK_BLAKE3,
            fed_id: [0x22; 32],
            gateway_url: String::new(),
            memo: String::new(),
            notes: five_notes,
        }
        .encode_string()
        .unwrap();
        assert!(prevalidate_bearer_token(&too_many_tok).is_err());
    }
}
