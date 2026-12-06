use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use reqwest::redirect::Policy;
use reqwest::Client;
use url::{Host, Url};

/// Returns `true` if `ip` is in a private, loopback, link-local, metadata, multicast,
/// CGNAT, ULA, unspecified, or otherwise non-globally-routable IP range.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_ipv4(v4),
        IpAddr::V6(v6) => is_blocked_ipv6(v6),
    }
}

fn is_blocked_ipv4(ip: Ipv4Addr) -> bool {
    let octets = ip.octets();
    ip.is_loopback() // 127.0.0.0/8
        || ip.is_private() // 10/8, 172.16/12, 192.168/16
        || ip.is_link_local() // 169.254.0.0/16 (incl. cloud metadata 169.254.169.254)
        || ip.is_broadcast() // 255.255.255.255
        || ip.is_documentation() // 192.0.2/24, 198.51.100/24, 203.0.113/24
        || ip.is_multicast() // 224.0.0.0/4
        || ip.is_unspecified() // 0.0.0.0
        || octets[0] == 0 // 0.0.0.0/8 ("this network")
        || (octets[0] == 100 && (octets[1] & 0b1100_0000) == 64) // 100.64.0.0/10 CGNAT
        || (octets[0] == 192 && octets[1] == 0 && octets[2] == 0) // 192.0.0.0/24 IETF protocol
        || (octets[0] == 198 && (octets[1] == 18 || octets[1] == 19)) // 198.18.0.0/15 benchmarking
        || octets[0] >= 240 // 240.0.0.0/4 reserved
}

fn is_blocked_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(mapped_v4) = ip.to_ipv4_mapped() {
        return is_blocked_ipv4(mapped_v4);
    }
    let segs = ip.segments();
    ip.is_loopback() // ::1
        || ip.is_unspecified() // ::
        || ip.is_multicast() // ff00::/8
        || (segs[0] & 0xfe00) == 0xfc00 // fc00::/7 Unique Local Address (ULA)
        || (segs[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
        || (segs[0] & 0xffc0) == 0xfec0 // fec0::/10 deprecated site-local
        || (segs[0] == 0x2001 && segs[1] == 0x0db8) // 2001:db8::/32 documentation
        || (segs[0] == 0x0064 && segs[1] == 0xff9b) // 64:ff9b::/96 NAT64 well-known prefix
}

/// Synchronously validate URL syntax and reject obvious private/local literals before saving a webhook.
pub fn validate_webhook_url_syntax(raw_url: &str, allow_local: bool) -> Result<Url, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() || trimmed.len() > 2048 {
        return Err("webhook URL must be between 1 and 2048 characters".to_string());
    }
    let parsed = Url::parse(trimmed).map_err(|e| format!("invalid webhook URL: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "webhook URL scheme {other:?} is not allowed (must be http or https)"
            ));
        }
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("webhook URL must not contain embedded credentials".to_string());
    }
    let Some(host) = parsed.host() else {
        return Err("webhook URL must include a host".to_string());
    };

    if !allow_local {
        match host {
            Host::Ipv4(v4) => {
                if is_blocked_ipv4(v4) {
                    return Err(format!(
                        "webhook destination IP {v4} is blocked by SSRF policy"
                    ));
                }
            }
            Host::Ipv6(v6) => {
                if is_blocked_ipv6(v6) {
                    return Err(format!(
                        "webhook destination IP {v6} is blocked by SSRF policy"
                    ));
                }
            }
            Host::Domain(domain) => {
                let lower = domain.to_ascii_lowercase();
                if lower == "localhost"
                    || lower.ends_with(".localhost")
                    || lower.ends_with(".local")
                    || lower.ends_with(".internal")
                {
                    return Err(format!(
                        "webhook hostname {domain:?} is blocked by SSRF policy"
                    ));
                }
            }
        }
    }

    Ok(parsed)
}

/// Resolve the webhook URL's DNS, enforce SSRF IP denylists on ALL resolved addresses,
/// and return a `reqwest::Client` pinned to the validated `SocketAddr` with redirects disabled.
pub async fn build_ssrf_safe_client(
    raw_url: &str,
    allow_local: bool,
) -> Result<(Client, Url), String> {
    let url = validate_webhook_url_syntax(raw_url, allow_local)?;
    let port = url
        .port_or_known_default()
        .ok_or_else(|| "webhook URL missing port".to_string())?;

    let mut builder = Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(10))
        .connect_timeout(Duration::from_secs(5))
        .user_agent("ScruplePay-Webhook/1.0");

    match url.host() {
        Some(Host::Domain(domain)) => {
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((domain, port))
                .await
                .map_err(|e| format!("DNS resolution failed for {domain}: {e}"))?
                .collect();

            if addrs.is_empty() {
                return Err(format!("DNS resolution returned no addresses for {domain}"));
            }

            if !allow_local {
                for addr in &addrs {
                    if is_blocked_ip(addr.ip()) {
                        return Err(format!(
                            "webhook host {domain} resolved to blocked IP {} (SSRF protection)",
                            addr.ip()
                        ));
                    }
                }
            }

            // Pin the exact validated SocketAddr so DNS rebinding cannot occur between lookup & connect.
            builder = builder.resolve(domain, addrs[0]);
        }
        Some(Host::Ipv4(v4)) => {
            if !allow_local && is_blocked_ipv4(v4) {
                return Err(format!("webhook IP {v4} is blocked (SSRF protection)"));
            }
        }
        Some(Host::Ipv6(v6)) => {
            if !allow_local && is_blocked_ipv6(v6) {
                return Err(format!("webhook IP {v6} is blocked (SSRF protection)"));
            }
        }
        None => return Err("webhook URL missing host".to_string()),
    }

    let client = builder
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))?;

    Ok((client, url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssrf_blocks_private_and_metadata_ips() {
        assert!(is_blocked_ip("127.0.0.1".parse().unwrap()));
        assert!(is_blocked_ip("10.0.0.1".parse().unwrap()));
        assert!(is_blocked_ip("172.16.5.1".parse().unwrap()));
        assert!(is_blocked_ip("192.168.1.1".parse().unwrap()));
        assert!(is_blocked_ip("169.254.169.254".parse().unwrap()));
        assert!(is_blocked_ip("100.64.0.1".parse().unwrap()));
        assert!(is_blocked_ip("0.0.0.0".parse().unwrap()));
        assert!(is_blocked_ip("::1".parse().unwrap()));
        assert!(is_blocked_ip("fe80::1".parse().unwrap()));
        assert!(is_blocked_ip("fc00::1".parse().unwrap()));
        assert!(is_blocked_ip("::ffff:127.0.0.1".parse().unwrap()));
        assert!(is_blocked_ip("::ffff:169.254.169.254".parse().unwrap()));

        assert!(!is_blocked_ip("93.184.216.34".parse().unwrap()));
        assert!(!is_blocked_ip("1.1.1.1".parse().unwrap()));
        assert!(!is_blocked_ip(
            "2606:2800:220:1:248:1893:25c8:1946".parse().unwrap()
        ));
    }

    #[test]
    fn syntax_check_respects_allow_local_flag() {
        assert!(validate_webhook_url_syntax("http://127.0.0.1:9999/hook", false).is_err());
        assert!(validate_webhook_url_syntax("http://localhost:9999/hook", false).is_err());
        assert!(validate_webhook_url_syntax("http://169.254.169.254/latest", false).is_err());
        assert!(validate_webhook_url_syntax("http://127.0.0.1:9999/hook", true).is_ok());
        assert!(validate_webhook_url_syntax("https://merchant.example.com/hook", false).is_ok());
    }
}
