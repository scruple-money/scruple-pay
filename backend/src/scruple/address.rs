//! Scruple BIP-350 Bech32m & legacy hex address validation/formatting.
//! Owned by `backend-scruple` in Phase 2.

use crate::types::{ParsedAddress, ScrupleNetwork, ADDR_VERSION_V1, ADDR_VERSION_V2};

/// Parse and validate a Scruple address (Bech32m `xsl1...`/`txsl1...`/`dxsl1...` or legacy
/// `xsl1:<64-hex>` / `xsl2:<64-hex>`) against `expected_network`.
pub fn parse_and_validate_address(
    input: &str,
    expected_network: ScrupleNetwork,
) -> Result<ParsedAddress, String> {
    let trimmed = input.trim();
    if let Some((prefix, hex_hash)) = trimmed.split_once(':') {
        let version = match prefix {
            "xsl1" => ADDR_VERSION_V1,
            "xsl2" => ADDR_VERSION_V2,
            _ => return Err(format!("unsupported legacy address prefix {prefix:?}")),
        };
        let bytes = hex::decode(hex_hash).map_err(|_| "invalid hex in legacy address".to_string())?;
        if bytes.len() != 32 {
            return Err("legacy address hash must be 32 bytes (64 hex chars)".to_string());
        }
        let hash_arr: [u8; 32] = bytes.try_into().expect("checked length 32");
        return Ok(ParsedAddress {
            network: None,
            version,
            addr_hash_hex: hex_hash.to_ascii_lowercase(),
            canonical_bech32m: format_bech32m_address(expected_network, version, &hash_arr),
            was_legacy: true,
        });
    }

    Err(format!(
        "Bech32m address parser not yet implemented (input: {trimmed}, expected network: {expected_network})"
    ))
}

/// Format `(network, version, addr_hash)` as canonical BIP-350 Bech32m.
pub fn format_bech32m_address(
    network: ScrupleNetwork,
    version: u8,
    addr_hash: &[u8; 32],
) -> String {
    // Phase 1 stub — replaced with full BIP-350 Bech32m encoder by `backend-scruple`.
    format!("{}1:{}:{}", network.hrp(), version, hex::encode(addr_hash))
}
