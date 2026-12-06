//! Canonical Scruple transaction codec, fee estimation, coin selection, and SQIsign L1 signing.
//!
//! Matches upstream `scruple` (`v0.0.2`, `src/codec.rs`, `src/types.rs`, `src/chain.rs`, `src/wallet.rs`)
//! byte-for-byte:
//! - Unsigned LEB128 canonical varints.
//! - Normal spend flag `0u8`, strictly ascending `inputs` (`Outpoint`), non-decreasing `outputs`,
//!   deduplicated strictly ascending `auth` entries (`SingleSig` = `[1u8 || pk_83 || sig_176]` = 260 B).
//! - Non-malleable `txid = BLAKE3("scruple-txid-v1" || body)`.
//! - Reorg-safe `sighash = BLAKE3("scruple-sighash-v1" || txid || spent_utxos...)`.
//! - Policy: `DUST_FLOOR_GRAINS = 5_000`, `MIN_RELAY_FEE_PER_BYTE = 1`, `MAX_TX_SIZE_BYTES = 100_000`.
//!
//! Owned by Phase B worker `scruple-tx`.

use std::collections::HashMap;

use crate::types::{NodeUtxo, Outpoint};

/// Parameters required to build and sign a canonical v1 hot-wallet spend transaction.
#[derive(Debug, Clone)]
pub struct TxBuildRequest {
    /// Confirmed, mature, unspent, non-locked UTXOs belonging to the store's hot wallet.
    pub spendable_utxos: Vec<NodeUtxo>,
    /// Lookup map from lowercase 64-hex `addr_hash` -> `hd_index` for signing.
    pub utxo_hd_indices: HashMap<String, u32>,
    /// Recipient consensus address version (`1` = v1 single-sig, `2` = v2 multisig).
    pub recipient_version: u8,
    /// Recipient 32-byte address commitment hash.
    pub recipient_addr_hash: [u8; 32],
    /// Amount to pay recipient in grains (must be `>= DUST_FLOOR_GRAINS`).
    pub amount_grains: u64,
    /// Target fee rate in grains per serialized byte (floored at `MIN_RELAY_FEE_PER_BYTE`).
    pub fee_rate_grains_per_byte: u64,
    /// Optional explicit fee override in grains (floored at `exact_tx_bytes * fee_rate`).
    pub explicit_fee_grains: Option<u64>,
    /// Candidate fresh odd HD change address 32-byte hash (used only if change `>= DUST_FLOOR_GRAINS`).
    pub change_addr_hash: [u8; 32],
}

/// Exact dry-run fee estimate for a candidate spend (no SQIsign signing performed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeeEstimate {
    pub tx_bytes: usize,
    pub fee_grains: u64,
    pub fee_rate_grains_per_byte: u64,
    pub input_count: usize,
    pub has_change: bool,
    pub change_grains: u64,
    pub max_sendable_grains: u64,
}

/// Signed canonical transaction ready for `ScrupleGateway::submit_tx`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltTransaction {
    /// Non-malleable 64-char lowercase hex transaction ID.
    pub txid: String,
    /// Canonical serialized transaction encoded as lowercase hex.
    pub tx_hex: String,
    /// Exact serialized transaction length in bytes.
    pub tx_bytes: usize,
    /// Exact fee paid in grains (includes any sub-dust change absorbed as fee).
    pub fee_grains: u64,
    /// Change returned to `change_addr_hash` in grains (`0` if `used_change_output == false`).
    pub change_grains: u64,
    /// Canonically sorted spent outpoints consumed by this transaction.
    pub spent_outpoints: Vec<Outpoint>,
    /// `true` iff a change output (`>= DUST_FLOOR_GRAINS`) was included using `change_addr_hash`.
    pub used_change_output: bool,
}

/// Compute exact coin selection and fee estimate without running SQIsign signing.
pub fn estimate_spend_fee(
    _spendable_utxos: &[NodeUtxo],
    _recipient_version: u8,
    _amount_grains: u64,
    _fee_rate_grains_per_byte: u64,
) -> Result<FeeEstimate, String> {
    Err("scruple::tx::estimate_spend_fee not yet implemented (Phase B: scruple-tx)".into())
}

/// Build, canonically sort, and sign a spend transaction using ephemeral HD SQIsign keys
/// derived from `master_seed`. All secret keys are zeroized before returning.
pub fn build_and_sign_spend(
    _master_seed: &[u8; 64],
    _req: &TxBuildRequest,
) -> Result<BuiltTransaction, String> {
    Err("scruple::tx::build_and_sign_spend not yet implemented (Phase B: scruple-tx)".into())
}
