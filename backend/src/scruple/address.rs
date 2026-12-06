//! Scruple BIP-350 Bech32m & legacy hex address validation/formatting.
//!
//! Matches upstream `scruple` (`v0.0.2`, `src/crypto.rs`) byte-for-byte:
//! - HRPs: `"xsl"` (mainnet), `"txsl"` (testnet), `"dxsl"` (devnet)
//! - Payload: 5-bit `addr_version` (`1` single-sig -> `p`, `2` multisig -> `z`) followed by
//!   `convert_bits(addr_hash_32, 8 -> 5, pad = true)` + 6-character BIP-350 Bech32m checksum
//!   (`BECH32M_CONST = 0x2bc8_30a3`)
//! - Legacy hex: `xsl1:<64-hex>` / `xsl2:<64-hex>` converted to canonical Bech32m for the
//!   expected network.

use crate::types::{ParsedAddress, ScrupleNetwork, ADDR_VERSION_V1, ADDR_VERSION_V2};

const HASH_LEN: usize = 32;
const BECH32M_CONST: u32 = 0x2bc8_30a3;
const BECH32_CHARSET: &[u8; 32] = b"qpzry9x8gf2tvdw0s3jn54khce6mua7l";

fn is_supported_addr_version(version: u8) -> bool {
    version == ADDR_VERSION_V1 || version == ADDR_VERSION_V2
}

fn bech32_polymod(values: &[u8]) -> u32 {
    const GEN: [u32; 5] = [
        0x3b6a_57b2,
        0x2650_8e6d,
        0x1ea1_19fa,
        0x3d42_33dd,
        0x2a14_62b3,
    ];
    let mut chk: u32 = 1;
    for &v in values {
        let top = chk >> 25;
        chk = ((chk & 0x01ff_ffff) << 5) ^ u32::from(v);
        for (i, &g) in GEN.iter().enumerate() {
            if ((top >> i) & 1) != 0 {
                chk ^= g;
            }
        }
    }
    chk
}

fn bech32_hrp_expand(hrp: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(hrp.len() * 2 + 1);
    for b in hrp.bytes() {
        out.push(b >> 5);
    }
    out.push(0);
    for b in hrp.bytes() {
        out.push(b & 31);
    }
    out
}

fn bech32m_create_checksum(hrp: &str, data: &[u8]) -> [u8; 6] {
    let mut values = bech32_hrp_expand(hrp);
    values.extend_from_slice(data);
    values.extend_from_slice(&[0u8; 6]);
    let polymod = bech32_polymod(&values) ^ BECH32M_CONST;
    let mut checksum = [0u8; 6];
    for (i, slot) in checksum.iter_mut().enumerate() {
        *slot = ((polymod >> (5 * (5 - i))) & 31) as u8;
    }
    checksum
}

fn bech32m_verify_checksum(hrp: &str, data: &[u8]) -> bool {
    let mut values = bech32_hrp_expand(hrp);
    values.extend_from_slice(data);
    bech32_polymod(&values) == BECH32M_CONST
}

fn convert_bits(data: &[u8], from_bits: u32, to_bits: u32, pad: bool) -> Result<Vec<u8>, String> {
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let maxv: u32 = (1u32 << to_bits) - 1;
    let mut out = Vec::with_capacity((data.len() * from_bits as usize).div_ceil(to_bits as usize));
    for &val in data {
        let v = u32::from(val);
        if (v >> from_bits) != 0 {
            return Err("invalid base32 value".into());
        }
        acc = (acc << from_bits) | v;
        bits += from_bits;
        while bits >= to_bits {
            bits -= to_bits;
            out.push(((acc >> bits) & maxv) as u8);
        }
    }
    if pad {
        if bits > 0 {
            out.push(((acc << (to_bits - bits)) & maxv) as u8);
        }
    } else if bits >= from_bits || ((acc << (to_bits - bits)) & maxv) != 0 {
        return Err("non-zero padding in Bech32m address".into());
    }
    Ok(out)
}

fn network_from_hrp(hrp: &str) -> Option<ScrupleNetwork> {
    match hrp {
        "xsl" => Some(ScrupleNetwork::Mainnet),
        "txsl" => Some(ScrupleNetwork::Testnet),
        "dxsl" => Some(ScrupleNetwork::Devnet),
        _ => None,
    }
}

/// Format `(network, version, addr_hash)` as canonical BIP-350 Bech32m
/// (`xsl1p...` / `xsl1z...` mainnet, `txsl1...` testnet, `dxsl1...` devnet).
pub fn format_bech32m_address(
    network: ScrupleNetwork,
    version: u8,
    addr_hash: &[u8; 32],
) -> String {
    let hrp = network.hrp();
    let mut data = Vec::with_capacity(1 + 52);
    data.push(version & 31);
    let words = convert_bits(addr_hash, 8, 5, true).expect("32-byte hash converts to 5-bit words");
    data.extend_from_slice(&words);
    let checksum = bech32m_create_checksum(hrp, &data);

    let mut out = String::with_capacity(hrp.len() + 1 + data.len() + 6);
    out.push_str(hrp);
    out.push('1');
    for d in data.into_iter().chain(checksum) {
        out.push(BECH32_CHARSET[d as usize] as char);
    }
    out
}

/// Format a versioned Scruple address in legacy human-readable hex (`xsl1:<64-hex>` or `xsl2:<64-hex>`).
pub fn format_legacy_address(version: u8, addr_hash: &[u8; 32]) -> String {
    format!("xsl{version}:{}", hex::encode(addr_hash))
}

fn parse_bech32m_address(s: &str) -> Result<(ScrupleNetwork, u8, [u8; HASH_LEN]), String> {
    if s.is_empty() {
        return Err("address cannot be empty".into());
    }
    let has_lower = s.bytes().any(|b| b.is_ascii_lowercase());
    let has_upper = s.bytes().any(|b| b.is_ascii_uppercase());
    if has_lower && has_upper {
        return Err("Bech32m address must not mix uppercase and lowercase characters".into());
    }
    if s.bytes().any(|b| !(33..=126).contains(&b)) {
        return Err("Bech32m address contains invalid ASCII characters".into());
    }
    let lower = s.to_ascii_lowercase();
    let sep = lower.rfind('1').ok_or_else(|| {
        "invalid address format (expected Bech32m xsl1.../txsl1.../dxsl1... or xsl1:<64-hex>)"
            .to_string()
    })?;
    let hrp = &lower[..sep];
    let data_part = &lower[sep + 1..];
    let network = network_from_hrp(hrp).ok_or_else(|| {
        format!("unknown Scruple address prefix {hrp:?} (expected 'xsl', 'txsl', or 'dxsl')")
    })?;
    if data_part.len() < 7 {
        return Err("Bech32m address payload too short".into());
    }

    let mut values = Vec::with_capacity(data_part.len());
    for b in data_part.bytes() {
        let pos = BECH32_CHARSET
            .iter()
            .position(|&c| c == b)
            .ok_or_else(|| format!("invalid Bech32m character {:?}", b as char))?;
        values.push(pos as u8);
    }
    if !bech32m_verify_checksum(hrp, &values) {
        return Err("invalid Bech32m address checksum (possible typo)".into());
    }

    let payload = &values[..values.len() - 6];
    let version = payload[0];
    if !is_supported_addr_version(version) {
        return Err(format!("unsupported address version {version}"));
    }
    let decoded = convert_bits(&payload[1..], 5, 8, false)?;
    let hash: [u8; HASH_LEN] = decoded
        .try_into()
        .map_err(|_| "Bech32m address hash must be exactly 32 bytes".to_string())?;
    Ok((network, version, hash))
}

fn parse_legacy_hex_address(s: &str) -> Result<(u8, [u8; HASH_LEN]), String> {
    let (prefix, hex_part) = s
        .split_once(':')
        .ok_or_else(|| "address must look like xsl1:<64-hex> or xsl2:<64-hex>".to_string())?;
    let ver_str = prefix
        .strip_prefix("xsl")
        .ok_or_else(|| "address prefix must start with 'xsl'".to_string())?;
    if ver_str.is_empty()
        || !ver_str.bytes().all(|b| b.is_ascii_digit())
        || (ver_str.len() > 1 && ver_str.starts_with('0'))
    {
        return Err("invalid address version number".to_string());
    }
    let version: u8 = ver_str
        .parse()
        .map_err(|_| "invalid address version number".to_string())?;
    if !is_supported_addr_version(version) {
        return Err(format!("unsupported address version {version}"));
    }
    if hex_part.len() != HASH_LEN * 2 {
        return Err("address hash must be 64 hex chars (32 bytes)".to_string());
    }
    let raw = hex::decode(hex_part).map_err(|e| format!("invalid hex in address: {e}"))?;
    let hash: [u8; HASH_LEN] = raw
        .try_into()
        .map_err(|_| "address hash must be exactly 32 bytes".to_string())?;
    Ok((version, hash))
}

/// Parse and validate a Scruple address (Bech32m `xsl1...`/`txsl1...`/`dxsl1...` or legacy
/// `xsl1:<64-hex>` / `xsl2:<64-hex>`) against `expected_network`.
pub fn parse_and_validate_address(
    input: &str,
    expected_network: ScrupleNetwork,
) -> Result<ParsedAddress, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("address cannot be empty".into());
    }

    if trimmed.contains(':') {
        let (version, hash) = parse_legacy_hex_address(trimmed)?;
        return Ok(ParsedAddress {
            network: None,
            version,
            addr_hash_hex: hex::encode(hash),
            canonical_bech32m: format_bech32m_address(expected_network, version, &hash),
            was_legacy: true,
        });
    }

    let (network, version, hash) = parse_bech32m_address(trimmed)?;
    if network != expected_network {
        return Err(format!(
            "address network mismatch: address is for {} ({}1...), but active network is {} ({}1...)",
            network.as_str(),
            network.hrp(),
            expected_network.as_str(),
            expected_network.hrp()
        ));
    }

    Ok(ParsedAddress {
        network: Some(network),
        version,
        addr_hash_hex: hex::encode(hash),
        canonical_bech32m: format_bech32m_address(network, version, &hash),
        was_legacy: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bech32_v0_encode(hrp: &str, version: u8, addr_hash: &[u8; 32]) -> String {
        let mut data = Vec::with_capacity(53);
        data.push(version & 31);
        data.extend_from_slice(&convert_bits(addr_hash, 8, 5, true).unwrap());
        let mut values = bech32_hrp_expand(hrp);
        values.extend_from_slice(&data);
        values.extend_from_slice(&[0u8; 6]);
        // BIP-173 Bech32 constant is 1 (not Bech32m 0x2bc830a3).
        let polymod = bech32_polymod(&values) ^ 1;
        let mut checksum = [0u8; 6];
        for (i, slot) in checksum.iter_mut().enumerate() {
            *slot = ((polymod >> (5 * (5 - i))) & 31) as u8;
        }
        let mut out = format!("{hrp}1");
        for d in data.into_iter().chain(checksum) {
            out.push(BECH32_CHARSET[d as usize] as char);
        }
        out
    }

    #[test]
    fn bech32m_roundtrip_all_networks_and_versions() {
        let hash = [0x3au8; 32];
        let hash_hex = hex::encode(hash);

        for net in [
            ScrupleNetwork::Mainnet,
            ScrupleNetwork::Testnet,
            ScrupleNetwork::Devnet,
        ] {
            for ver in [ADDR_VERSION_V1, ADDR_VERSION_V2] {
                let encoded = format_bech32m_address(net, ver, &hash);
                let expected_ver_char = if ver == ADDR_VERSION_V1 { 'p' } else { 'z' };
                let expected_prefix = format!("{}1{}", net.hrp(), expected_ver_char);
                assert!(
                    encoded.starts_with(&expected_prefix),
                    "expected {encoded} to start with {expected_prefix}"
                );
                // 32 bytes -> 52 5-bit words + 1 version word + 6 checksum chars = 59 data chars
                assert_eq!(encoded.len(), net.hrp().len() + 1 + 59);

                let parsed = parse_and_validate_address(&encoded, net).expect("valid bech32m");
                assert_eq!(parsed.network, Some(net));
                assert_eq!(parsed.version, ver);
                assert_eq!(parsed.addr_hash_hex, hash_hex);
                assert_eq!(parsed.canonical_bech32m, encoded);
                assert!(!parsed.was_legacy);

                // Whitespace around address is trimmed cleanly.
                let padded = format!("  {encoded}\n");
                let parsed_padded = parse_and_validate_address(&padded, net).expect("trimmed");
                assert_eq!(parsed_padded, parsed);

                // All-uppercase Bech32m is valid per BIP-350 and canonicalizes to lowercase.
                let upper = encoded.to_ascii_uppercase();
                let parsed_upper = parse_and_validate_address(&upper, net).expect("uppercase");
                assert_eq!(parsed_upper, parsed);
            }
        }
    }

    #[test]
    fn rejects_invalid_checksum_case_network_version_and_length() {
        let hash = [0x3au8; 32];
        let mainnet_v1 = format_bech32m_address(ScrupleNetwork::Mainnet, ADDR_VERSION_V1, &hash);
        let testnet_v1 = format_bech32m_address(ScrupleNetwork::Testnet, ADDR_VERSION_V1, &hash);
        let devnet_v2 = format_bech32m_address(ScrupleNetwork::Devnet, ADDR_VERSION_V2, &hash);

        // Cross-network mismatches
        assert!(parse_and_validate_address(&testnet_v1, ScrupleNetwork::Mainnet).is_err());
        assert!(parse_and_validate_address(&testnet_v1, ScrupleNetwork::Devnet).is_err());
        assert!(parse_and_validate_address(&mainnet_v1, ScrupleNetwork::Testnet).is_err());
        assert!(parse_and_validate_address(&devnet_v2, ScrupleNetwork::Mainnet).is_err());

        // Mixed case rejected
        let mut mixed = mainnet_v1.clone().into_bytes();
        mixed[0] = mixed[0].to_ascii_uppercase();
        assert!(parse_and_validate_address(
            &String::from_utf8(mixed).unwrap(),
            ScrupleNetwork::Mainnet
        )
        .is_err());

        // Single-char typo in payload or checksum rejected
        for pos in [4, 15, mainnet_v1.len() - 3, mainnet_v1.len() - 1] {
            let mut typo = mainnet_v1.clone().into_bytes();
            typo[pos] = if typo[pos] == b'q' { b'p' } else { b'q' };
            assert!(
                parse_and_validate_address(
                    &String::from_utf8(typo).unwrap(),
                    ScrupleNetwork::Mainnet
                )
                .is_err(),
                "typo at index {pos} should fail checksum"
            );
        }

        // BIP-173 Bech32 (const=1) must be rejected
        let bech32_v0 = bech32_v0_encode("xsl", ADDR_VERSION_V1, &hash);
        assert!(parse_and_validate_address(&bech32_v0, ScrupleNetwork::Mainnet).is_err());

        // Unsupported version (v0 and v3) encoded with valid Bech32m checksum must be rejected
        let v0_addr = format_bech32m_address(ScrupleNetwork::Mainnet, 0, &hash);
        let v3_addr = format_bech32m_address(ScrupleNetwork::Mainnet, 3, &hash);
        assert!(parse_and_validate_address(&v0_addr, ScrupleNetwork::Mainnet).is_err());
        assert!(parse_and_validate_address(&v3_addr, ScrupleNetwork::Mainnet).is_err());

        // Wrong payload length (e.g. 31 bytes with valid Bech32m checksum) must be rejected
        let mut short_data = vec![ADDR_VERSION_V1];
        short_data.extend_from_slice(&convert_bits(&[0x11u8; 31], 8, 5, true).unwrap());
        let short_chk = bech32m_create_checksum("xsl", &short_data);
        let mut short_addr = String::from("xsl1");
        for d in short_data.into_iter().chain(short_chk) {
            short_addr.push(BECH32_CHARSET[d as usize] as char);
        }
        assert!(parse_and_validate_address(&short_addr, ScrupleNetwork::Mainnet).is_err());

        // Unknown HRP, empty, non-ASCII, invalid charset characters
        assert!(parse_and_validate_address("", ScrupleNetwork::Mainnet).is_err());
        assert!(parse_and_validate_address("   ", ScrupleNetwork::Mainnet).is_err());
        assert!(parse_and_validate_address(
            "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4",
            ScrupleNetwork::Mainnet
        )
        .is_err());
        assert!(parse_and_validate_address("xsl1short", ScrupleNetwork::Mainnet).is_err());
        assert!(parse_and_validate_address("xsl1\u{00e9}", ScrupleNetwork::Mainnet).is_err());
    }

    #[test]
    fn legacy_hex_parsing_and_canonical_conversion() {
        let hash = [0x12u8; 32];
        let hex64 = hex::encode(hash);

        for (ver, legacy_str) in [
            (ADDR_VERSION_V1, format!("xsl1:{hex64}")),
            (
                ADDR_VERSION_V2,
                format!("xsl2:{}", hex64.to_ascii_uppercase()),
            ),
        ] {
            for net in [
                ScrupleNetwork::Mainnet,
                ScrupleNetwork::Testnet,
                ScrupleNetwork::Devnet,
            ] {
                let parsed = parse_and_validate_address(&legacy_str, net).expect("valid legacy");
                assert_eq!(parsed.network, None);
                assert_eq!(parsed.version, ver);
                assert_eq!(parsed.addr_hash_hex, hex64);
                assert_eq!(
                    parsed.canonical_bech32m,
                    format_bech32m_address(net, ver, &hash)
                );
                assert!(parsed.was_legacy);
            }
        }

        // Non-canonical and malformed legacy variants (mirrors scruple/src/crypto.rs tests)
        assert!(
            parse_and_validate_address(&format!("xsl+1:{hex64}"), ScrupleNetwork::Mainnet).is_err()
        );
        assert!(
            parse_and_validate_address(&format!("xsl01:{hex64}"), ScrupleNetwork::Mainnet).is_err()
        );
        assert!(
            parse_and_validate_address(&format!("xsl02:{hex64}"), ScrupleNetwork::Mainnet).is_err()
        );
        assert!(
            parse_and_validate_address(&format!("xsl 1:{hex64}"), ScrupleNetwork::Mainnet).is_err()
        );
        assert!(
            parse_and_validate_address(&format!("xsl0:{hex64}"), ScrupleNetwork::Mainnet).is_err()
        );
        assert!(
            parse_and_validate_address(&format!("xsl3:{hex64}"), ScrupleNetwork::Mainnet).is_err()
        );
        assert!(parse_and_validate_address(
            &format!("xsl1:{}", &hex64[..62]),
            ScrupleNetwork::Mainnet
        )
        .is_err());
        assert!(parse_and_validate_address(
            &format!("xsl2:{}", &hex64[..62]),
            ScrupleNetwork::Mainnet
        )
        .is_err());
        assert!(
            parse_and_validate_address(&format!("xsl1:{hex64}00"), ScrupleNetwork::Mainnet)
                .is_err()
        );
        assert!(parse_and_validate_address("btc1:abcd", ScrupleNetwork::Mainnet).is_err());
        assert!(
            parse_and_validate_address(&format!("XSL1:{hex64}"), ScrupleNetwork::Mainnet).is_err()
        );
    }

    #[test]
    fn exact_upstream_scruple_v0_0_2_test_vectors() {
        // Real v1 & v2 addresses generated directly by the upstream `scruple` binary (v0.0.2).
        let v1_hash_hex = "c6dd4b69b918b6ec6373aadbdfe185a47b75662038dcf17207950a4dbf32a1ae";
        let v1_hash: [u8; 32] = hex::decode(v1_hash_hex).unwrap().try_into().unwrap();

        let v1_mainnet = "xsl1pcmw5k6derzmwccmn4tdalcv953ah2e3q8rw0zus8j59ym0ej5xhqkkjtyd";
        let v1_testnet = "txsl1pcmw5k6derzmwccmn4tdalcv953ah2e3q8rw0zus8j59ym0ej5xhqaek4mc";
        let v1_devnet = "dxsl1pcmw5k6derzmwccmn4tdalcv953ah2e3q8rw0zus8j59ym0ej5xhqc5r8rk";

        assert_eq!(
            format_bech32m_address(ScrupleNetwork::Mainnet, ADDR_VERSION_V1, &v1_hash),
            v1_mainnet
        );
        assert_eq!(
            format_bech32m_address(ScrupleNetwork::Testnet, ADDR_VERSION_V1, &v1_hash),
            v1_testnet
        );
        assert_eq!(
            format_bech32m_address(ScrupleNetwork::Devnet, ADDR_VERSION_V1, &v1_hash),
            v1_devnet
        );

        let parsed_v1 = parse_and_validate_address(v1_mainnet, ScrupleNetwork::Mainnet).unwrap();
        assert_eq!(parsed_v1.version, ADDR_VERSION_V1);
        assert_eq!(parsed_v1.addr_hash_hex, v1_hash_hex);
        assert_eq!(parsed_v1.canonical_bech32m, v1_mainnet);
        assert!(!parsed_v1.was_legacy);

        // Legacy hex conversion matches upstream Bech32m byte-for-byte
        let legacy_v1 = format!("xsl1:{v1_hash_hex}");
        let parsed_legacy =
            parse_and_validate_address(&legacy_v1, ScrupleNetwork::Testnet).unwrap();
        assert_eq!(parsed_legacy.canonical_bech32m, v1_testnet);
        assert!(parsed_legacy.was_legacy);

        // Real v2 2-of-2 multisig addresses from `scruple multisig address` across all 3 networks
        let v2_mainnet = "xsl1zkxuqwy7msxqpqgah6ws4u2f92dlzwxtgvfp6u0tyuz9t4kt9xkgstxczzv";
        let v2_testnet = "txsl1zkxuqwy7msxqpqgah6ws4u2f92dlzwxtgvfp6u0tyuz9t4kt9xkgsqfuuae";
        let v2_devnet = "dxsl1zkxuqwy7msxqpqgah6ws4u2f92dlzwxtgvfp6u0tyuz9t4kt9xkgs9yfw9h";

        let p2_main = parse_and_validate_address(v2_mainnet, ScrupleNetwork::Mainnet).unwrap();
        let p2_test = parse_and_validate_address(v2_testnet, ScrupleNetwork::Testnet).unwrap();
        let p2_dev = parse_and_validate_address(v2_devnet, ScrupleNetwork::Devnet).unwrap();

        assert_eq!(p2_main.version, ADDR_VERSION_V2);
        assert_eq!(p2_main.addr_hash_hex, p2_test.addr_hash_hex);
        assert_eq!(p2_main.addr_hash_hex, p2_dev.addr_hash_hex);

        let v2_hash: [u8; 32] = hex::decode(&p2_main.addr_hash_hex)
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(
            format_bech32m_address(ScrupleNetwork::Mainnet, ADDR_VERSION_V2, &v2_hash),
            v2_mainnet
        );
        assert_eq!(
            format_bech32m_address(ScrupleNetwork::Testnet, ADDR_VERSION_V2, &v2_hash),
            v2_testnet
        );
        assert_eq!(
            format_bech32m_address(ScrupleNetwork::Devnet, ADDR_VERSION_V2, &v2_hash),
            v2_devnet
        );
    }
}
