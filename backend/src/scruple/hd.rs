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

use zeroize::Zeroizing;

use crate::types::{ScrupleNetwork, SQISIGN_PK_LEN};

/// Freshly generated or imported BIP-39 HD wallet material.
/// Both fields are automatically zeroized on drop.
pub struct GeneratedWallet {
    pub mnemonic: Zeroizing<String>,
    pub master_seed: Zeroizing<[u8; 64]>,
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

/// Generate a new 24-word English BIP-39 mnemonic from 256 bits of OS randomness
/// and derive its 64-byte master seed (passphrase `""`).
pub fn generate_mnemonic_wallet() -> Result<GeneratedWallet, String> {
    Err("scruple::hd::generate_mnemonic_wallet not yet implemented (Phase B: scruple-tx)".into())
}

/// Validate and normalize an existing BIP-39 mnemonic phrase (12/15/18/21/24 words,
/// canonical 24-word Scruple backup) and derive its 64-byte master seed (passphrase `""`).
pub fn import_mnemonic_wallet(_phrase: &str) -> Result<GeneratedWallet, String> {
    Err("scruple::hd::import_mnemonic_wallet not yet implemented (Phase B: scruple-tx)".into())
}

/// Compute the 32-byte deterministic child seed `BLAKE3("scruple-hd-v1" || master_seed || index_le)`.
pub fn derive_child_seed(_master_seed: &[u8; 64], _hd_index: u32) -> [u8; 32] {
    unimplemented!("scruple::hd::derive_child_seed not yet implemented (Phase B: scruple-tx)")
}

/// Deterministically derive public address metadata for `hd_index` without persisting the secret key.
/// Even `hd_index` => receive (`is_change = false`), odd `hd_index` => change (`is_change = true`).
pub fn derive_address(
    _master_seed: &[u8; 64],
    _hd_index: u32,
    _network: ScrupleNetwork,
) -> DerivedAddress {
    unimplemented!("scruple::hd::derive_address not yet implemented (Phase B: scruple-tx)")
}

/// Deterministically derive an ephemeral SQIsign Level 1 keypair for `hd_index` for signing.
pub fn derive_signing_key(_master_seed: &[u8; 64], _hd_index: u32) -> EphemeralSigningKey {
    unimplemented!("scruple::hd::derive_signing_key not yet implemented (Phase B: scruple-tx)")
}
