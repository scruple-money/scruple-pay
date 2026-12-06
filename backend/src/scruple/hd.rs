//! Deterministic BIP-39 + SQIsign Round-3 Level 1 HD wallet key derivation.
//!
//! Matches upstream `scruple` (`v0.0.2`, `src/crypto.rs` & `src/wallet.rs`) byte-for-byte:
//! - 24-word English BIP-39 mnemonic -> 64-byte master seed with empty passphrase `""`.
//! - `child_seed = BLAKE3("scruple-hd-v1" || master_seed_64 || index_u32_le)`.
//! - `ChaCha20Rng::from_seed(child_seed)` -> `sqisign_rs::generate(&mut rng)` -> `(pk[83], sk)`.
//! - `addr_hash = BLAKE3("scruple-addr-v1" || pk[83])`.
//! - Even indices (`0, 2, 4, ...`) = receive addresses; odd indices (`1, 3, 5, ...`) = change addresses.
//!
//! Owned by Phase B worker `scruple-tx`.

use std::fmt;

use bip39::{Language, Mnemonic};
use rand::rngs::OsRng;
use rand::RngCore;
use rand_chacha::rand_core::SeedableRng;
use rand_chacha::ChaCha20Rng;
use sqisign_rs::{Level1, PublicKey, SigningKey};
use zeroize::{Zeroize, Zeroizing};

use crate::scruple::address::format_bech32m_address;
use crate::types::{ScrupleNetwork, ADDR_VERSION_V1, SQISIGN_PK_LEN};

/// Freshly generated or imported BIP-39 HD wallet material.
/// Both fields are automatically zeroized on drop.
pub struct GeneratedWallet {
    pub mnemonic: Zeroizing<String>,
    pub master_seed: Zeroizing<[u8; 64]>,
}

impl fmt::Debug for GeneratedWallet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratedWallet")
            .field("mnemonic", &"[REDACTED]")
            .field("master_seed", &"[REDACTED]")
            .finish()
    }
}

/// Public-only derived HD address metadata safe to persist in `hot_wallet_addresses`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedAddress {
    pub hd_index: u32,
    pub is_change: bool,
    pub address: String,
    pub addr_hash_hex: String,
    pub pubkey_hex: String,
}

/// Ephemeral SQIsign Level 1 keypair derived on-demand ONLY when signing a spend.
/// Secret key bytes are zeroized on drop.
pub struct EphemeralSigningKey {
    pub pubkey: [u8; SQISIGN_PK_LEN],
    pub secret_key: Zeroizing<Vec<u8>>,
}

impl fmt::Debug for EphemeralSigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EphemeralSigningKey")
            .field("pubkey_hex", &hex::encode(self.pubkey))
            .field("secret_key", &"[REDACTED]")
            .finish()
    }
}

/// Derive a 32-byte v1 Scruple address commitment hash from an 83-byte SQIsign Level 1 public key:
/// `BLAKE3("scruple-addr-v1" || pubkey[83])`.
pub fn address_hash_from_pubkey(pubkey: &[u8; SQISIGN_PK_LEN]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"scruple-addr-v1");
    hasher.update(pubkey);
    *hasher.finalize().as_bytes()
}

/// Generate a new 24-word English BIP-39 mnemonic from 256 bits of OS randomness
/// and derive its 64-byte master seed (passphrase `""`).
pub fn generate_mnemonic_wallet() -> Result<GeneratedWallet, String> {
    let mut entropy = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *entropy);
    let mnemonic = Mnemonic::from_entropy(&*entropy)
        .map_err(|e| format!("failed to generate BIP-39 mnemonic: {e}"))?;
    let phrase = Zeroizing::new(mnemonic.to_string());
    let master_seed = Zeroizing::new(mnemonic.to_seed(""));
    Ok(GeneratedWallet {
        mnemonic: phrase,
        master_seed,
    })
}

/// Validate and normalize an existing BIP-39 mnemonic phrase (12/15/18/21/24 words,
/// canonical 24-word Scruple backup) and derive its 64-byte master seed (passphrase `""`).
pub fn import_mnemonic_wallet(phrase: &str) -> Result<GeneratedWallet, String> {
    let normalized = Zeroizing::new(
        phrase
            .split_whitespace()
            .map(|w| w.to_ascii_lowercase())
            .collect::<Vec<_>>()
            .join(" "),
    );
    if normalized.is_empty() {
        return Err("BIP-39 mnemonic phrase cannot be empty".into());
    }
    let mnemonic = Mnemonic::parse_in(Language::English, normalized.as_str())
        .map_err(|e| format!("invalid BIP-39 mnemonic: {e}"))?;
    let canonical = Zeroizing::new(mnemonic.to_string());
    let master_seed = Zeroizing::new(mnemonic.to_seed(""));
    Ok(GeneratedWallet {
        mnemonic: canonical,
        master_seed,
    })
}

/// Compute the 32-byte deterministic child seed `BLAKE3("scruple-hd-v1" || master_seed || index_le)`.
pub fn derive_child_seed(master_seed: &[u8; 64], hd_index: u32) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"scruple-hd-v1");
    hasher.update(master_seed);
    hasher.update(&hd_index.to_le_bytes());
    *hasher.finalize().as_bytes()
}

/// Deterministically derive public address metadata for `hd_index` without persisting the secret key.
/// Even `hd_index` => receive (`is_change = false`), odd `hd_index` => change (`is_change = true`).
pub fn derive_address(
    master_seed: &[u8; 64],
    hd_index: u32,
    network: ScrupleNetwork,
) -> DerivedAddress {
    let key = derive_signing_key(master_seed, hd_index);
    let addr_hash = address_hash_from_pubkey(&key.pubkey);
    let pubkey_hex = hex::encode(key.pubkey);
    // Explicitly drop and zeroize the ephemeral secret key immediately.
    drop(key);

    let address = format_bech32m_address(network, ADDR_VERSION_V1, &addr_hash);
    DerivedAddress {
        hd_index,
        is_change: hd_index % 2 == 1,
        address,
        addr_hash_hex: hex::encode(addr_hash),
        pubkey_hex,
    }
}

/// Deterministically derive an ephemeral SQIsign Level 1 keypair for `hd_index` for signing.
pub fn derive_signing_key(master_seed: &[u8; 64], hd_index: u32) -> EphemeralSigningKey {
    let mut child_seed = Zeroizing::new(derive_child_seed(master_seed, hd_index));
    let mut rng = ChaCha20Rng::from_seed(*child_seed);
    child_seed.zeroize();

    let (pk, sk): (PublicKey<Level1>, SigningKey<Level1>) = sqisign_rs::generate(&mut rng);
    let pubkey: [u8; SQISIGN_PK_LEN] = pk
        .to_bytes()
        .as_slice()
        .try_into()
        .expect("SQIsign Level1 public key must be 83 bytes");

    let mut sk_zero = sk.to_bytes();
    let secret_key = Zeroizing::new(std::mem::take(&mut *sk_zero));
    EphemeralSigningKey { pubkey, secret_key }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scruple::address::parse_and_validate_address;

    /// Standard BIP-39 24-word zero-entropy test vector verified directly against
    /// the upstream `scruple` binary (`v0.0.2`).
    const TEST_MNEMONIC_24: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

    #[test]
    fn generate_and_import_bip39_24_word_roundtrip() {
        let generated = generate_mnemonic_wallet().expect("generate 24-word wallet");
        let words: Vec<&str> = generated.mnemonic.split_whitespace().collect();
        assert_eq!(words.len(), 24);

        // Debug must redact sensitive material.
        let dbg = format!("{generated:?}");
        assert!(!dbg.contains(words[0]) || dbg.contains("[REDACTED]"));
        assert!(dbg.contains("[REDACTED]"));

        // Importing the same phrase (even with uppercase + extra whitespace) yields identical 64-byte seed.
        let messy = format!(
            "  {}  \n",
            generated.mnemonic.to_ascii_uppercase().replace(' ', "   ")
        );
        let imported = import_mnemonic_wallet(&messy).expect("import normalized mnemonic");
        assert_eq!(*imported.mnemonic, *generated.mnemonic);
        assert_eq!(*imported.master_seed, *generated.master_seed);

        // Reject invalid mnemonics (empty, bad checksum, unknown word, wrong word count).
        assert!(import_mnemonic_wallet("").is_err());
        assert!(import_mnemonic_wallet("   ").is_err());
        assert!(import_mnemonic_wallet("abandon abandon abandon").is_err());
        assert!(import_mnemonic_wallet(
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon"
        )
        .is_err());
        assert!(import_mnemonic_wallet("notaword abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about").is_err());
    }

    #[test]
    fn exact_upstream_scruple_v0_0_2_hd_derivation_vectors() {
        let wallet = import_mnemonic_wallet(TEST_MNEMONIC_24).expect("valid BIP-39 test vector");

        // Exact 64-byte BIP-39 master seed (passphrase = "") verified from upstream `scruple wallet recover`.
        assert_eq!(
            hex::encode(*wallet.master_seed),
            "408b285c123836004f4b8842c89324c1f01382450c0d439af345ba7fc49acf705489c6fc77dbd4e3dc1dd8cc6bc9f043db8ada1e243c4a0eafb290d399480840"
        );

        // Upstream `scruple v0.0.2` verified HD receive vectors (even indices 0, 2, 4).
        let vectors = [
            (
                0u32,
                "70ba041c1ec0bf99c9aa56e27753a7034af74f9715bfee356960c25648e753f0",
                "89e7ec14be3f38a9277f743336f64e9e6ce7a436b090dca0c802b5aad2bf218fb086def785d784ca16187a34daeb85f66533e0ed4ccbb4c531db4ce04c228f81d50d5a1d4217f4df466624aa039c22bbae2605",
            ),
            (
                2u32,
                "0b0fc558ea78322c4bdefb626202ef1a06bc7e0144da9646d5bd3a6d08f800ab",
                "3c2c910b8513c020258f3078010ed418adda1b9e8d0dc94fc04d44dbed35250b702d031948af2ebc1d64043079cc1e96116ff6b8d78d044bd27d8a21da20fc551923ef0d7a0bbd8c0b4a8bcf7da666e0b7200a",
            ),
            (
                4u32,
                "06a2b851a6af0e963aaa54b0344d41888c031b0b84e9666b885fc42271917420",
                "826720c85c7e6ff1d77f373290397e55d4490cb6e892599a3f990b2f3823cfa0c38cd2928362b8190eec01b79525715297e5675b0221f01c79023fd2649ed74be303c8467cbca8c0959bb84878c22b9f452c05",
            ),
        ];

        for (idx, expected_hash, expected_pk) in vectors {
            let derived = derive_address(&wallet.master_seed, idx, ScrupleNetwork::Mainnet);
            assert_eq!(derived.hd_index, idx);
            assert!(!derived.is_change);
            assert_eq!(derived.addr_hash_hex, expected_hash);
            assert_eq!(derived.pubkey_hex, expected_pk);

            let parsed = parse_and_validate_address(&derived.address, ScrupleNetwork::Mainnet)
                .expect("valid mainnet Bech32m");
            assert_eq!(parsed.version, ADDR_VERSION_V1);
            assert_eq!(parsed.addr_hash_hex, expected_hash);
            assert_eq!(parsed.canonical_bech32m, derived.address);
        }

        // Odd index 1 is a change address (`is_change == true`) and distinct from index 0.
        let change1 = derive_address(&wallet.master_seed, 1, ScrupleNetwork::Devnet);
        assert_eq!(change1.hd_index, 1);
        assert!(change1.is_change);
        assert!(change1.address.starts_with("dxsl1p"));
        assert_ne!(change1.addr_hash_hex, vectors[0].1);

        // Deterministic child seed uniqueness.
        assert_eq!(
            derive_child_seed(&wallet.master_seed, 0),
            derive_child_seed(&wallet.master_seed, 0)
        );
        assert_ne!(
            derive_child_seed(&wallet.master_seed, 0),
            derive_child_seed(&wallet.master_seed, 1)
        );
    }

    #[test]
    fn ephemeral_signing_key_is_deterministic_and_signs_validly() {
        let wallet = import_mnemonic_wallet(TEST_MNEMONIC_24).unwrap();
        let k1 = derive_signing_key(&wallet.master_seed, 0);
        let k2 = derive_signing_key(&wallet.master_seed, 0);
        assert_eq!(k1.pubkey, k2.pubkey);
        assert_eq!(*k1.secret_key, *k2.secret_key);

        let dbg = format!("{k1:?}");
        assert!(dbg.contains("[REDACTED]"));

        // Verify signature produced by derived key with sqisign_rs::PublicKey.
        let sk = SigningKey::<Level1>::from_bytes(&k1.secret_key).expect("valid sk");
        let pk = PublicKey::<Level1>::from_bytes(&k1.pubkey).expect("valid pk");
        let msg = b"scruple-pay hd signing test";
        let sig = sk.sign(msg, &mut OsRng).expect("sign").compress();
        pk.verify_compressed(msg, &sig).expect("verify");
    }
}
