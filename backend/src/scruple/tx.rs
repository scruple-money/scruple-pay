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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rand::rngs::OsRng;
use sqisign_rs::{CompressedSignature, Level1, PublicKey, SigningKey};

use crate::scruple::hd::{address_hash_from_pubkey, derive_signing_key};
use crate::types::{
    NodeUtxo, Outpoint, ADDR_VERSION_V1, ADDR_VERSION_V2, DUST_FLOOR_GRAINS, MAX_TX_IO,
    MAX_TX_SIZE_BYTES, MIN_RELAY_FEE_PER_BYTE, SQISIGN_PK_LEN, SQISIGN_SIG_LEN,
};

/// Exact wire size of a canonical v1 `TxAuth::SingleSig` entry: `1 B tag + 83 B pk + 176 B sig = 260 B`.
pub const MIN_TX_AUTH_BYTES: usize = 1 + SQISIGN_PK_LEN + SQISIGN_SIG_LEN;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct TxOutput {
    addr_version: u8,
    addr_hash: [u8; 32],
    amount: u64,
}

impl TxOutput {
    fn new(addr_version: u8, addr_hash: [u8; 32], amount: u64) -> Self {
        Self {
            addr_version,
            addr_hash,
            amount,
        }
    }

    fn new_v1(addr_hash: [u8; 32], amount: u64) -> Self {
        Self::new(ADDR_VERSION_V1, addr_hash, amount)
    }

    fn encode(&self, buf: &mut Vec<u8>) {
        buf.push(self.addr_version);
        buf.extend_from_slice(&self.addr_hash);
        write_varint(buf, self.amount);
    }
}

#[derive(Debug, Clone)]
struct ParsedUtxo {
    outpoint: Outpoint,
    txid: [u8; 32],
    output: TxOutput,
}

#[derive(Debug, Clone)]
struct PlannedSpend {
    selected: Vec<ParsedUtxo>,
    tx_bytes: usize,
    fee_grains: u64,
    amount_sent_grains: u64,
    change_grains: u64,
    has_change: bool,
}

fn is_supported_addr_version(version: u8) -> bool {
    version == ADDR_VERSION_V1 || version == ADDR_VERSION_V2
}

fn blake3_domain(domain: &[u8], data: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(domain);
    hasher.update(data);
    *hasher.finalize().as_bytes()
}

/// Canonical unsigned LEB128 varint matching `scruple/src/codec.rs`.
fn write_varint(buf: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut byte = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if v == 0 {
            break;
        }
    }
}

fn encode_outpoint(buf: &mut Vec<u8>, op: &Outpoint) {
    write_varint(buf, op.height);
    write_varint(buf, u64::from(op.tx_index));
    write_varint(buf, u64::from(op.out_index));
}

fn encode_normal_body(inputs: &[Outpoint], outputs: &[TxOutput]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64 + inputs.len() * 6 + outputs.len() * 40);
    buf.push(0u8); // normal spend transaction flag
    write_varint(&mut buf, inputs.len() as u64);
    for op in inputs {
        encode_outpoint(&mut buf, op);
    }
    write_varint(&mut buf, outputs.len() as u64);
    for out in outputs {
        out.encode(&mut buf);
    }
    buf
}

fn exact_v1_tx_bytes(
    sorted_inputs: &[Outpoint],
    outputs: &[TxOutput],
    unique_signer_count: usize,
) -> usize {
    let mut buf = encode_normal_body(sorted_inputs, outputs);
    write_varint(&mut buf, unique_signer_count as u64);
    buf.len() + unique_signer_count * MIN_TX_AUTH_BYTES
}

fn parse_hash32_hex(s: &str, field: &str) -> Result<[u8; 32], String> {
    let trimmed = s.trim();
    if trimmed.len() != 64 {
        return Err(format!(
            "invalid {field}: expected 64 hex chars, got {}",
            trimmed.len()
        ));
    }
    let raw = hex::decode(trimmed).map_err(|e| format!("invalid {field} hex: {e}"))?;
    raw.try_into()
        .map_err(|_| format!("invalid {field}: expected 32 bytes"))
}

fn parse_spendable_v1_utxos(
    utxos: &[NodeUtxo],
    allowed_addrs: Option<&HashMap<[u8; 32], u32>>,
) -> Result<Vec<ParsedUtxo>, String> {
    let mut seen_ops: HashSet<Outpoint> = HashSet::with_capacity(utxos.len());
    let mut out = Vec::with_capacity(utxos.len());
    for u in utxos {
        if !seen_ops.insert(u.outpoint) {
            continue;
        }
        if !u.mature || u.addr_version != ADDR_VERSION_V1 || u.amount == 0 {
            continue;
        }
        let addr_hash = parse_hash32_hex(&u.addr_hash, "utxo.addr_hash")?;
        if let Some(map) = allowed_addrs {
            if !map.contains_key(&addr_hash) {
                continue;
            }
        }
        let txid = parse_hash32_hex(&u.txid, "utxo.txid")?;
        out.push(ParsedUtxo {
            outpoint: u.outpoint,
            txid,
            output: TxOutput::new(u.addr_version, addr_hash, u.amount),
        });
    }
    Ok(out)
}

/// Filter out UTXOs / address groups whose value cannot even cover their own marginal fee cost
/// at `eff_rate` (matches upstream `scruple/src/wallet.rs::select_coins_for_fee_rate`).
fn filter_economical_utxos(utxos: Vec<ParsedUtxo>, eff_rate: u64) -> (Vec<ParsedUtxo>, usize) {
    let same_addr_cost = 5u64.saturating_mul(eff_rate);
    let mut by_addr: HashMap<[u8; 32], Vec<ParsedUtxo>> = HashMap::new();
    for item in utxos {
        by_addr.entry(item.output.addr_hash).or_default().push(item);
    }

    let mut economical = Vec::new();
    let mut uneconomical_count = 0usize;
    for (_addr, mut grp) in by_addr {
        grp.sort_by(|a, b| {
            b.output
                .amount
                .cmp(&a.output.amount)
                .then_with(|| a.outpoint.cmp(&b.outpoint))
        });

        let mut positive_grp = Vec::new();
        let mut grp_sum = 0u64;
        for item in grp {
            if item.output.amount > same_addr_cost {
                grp_sum = grp_sum.saturating_add(item.output.amount);
                positive_grp.push(item);
            } else {
                uneconomical_count += 1;
            }
        }

        let grp_cost = (MIN_TX_AUTH_BYTES as u64)
            .saturating_mul(eff_rate)
            .saturating_add((positive_grp.len() as u64).saturating_mul(same_addr_cost));
        if !positive_grp.is_empty() && grp_sum > grp_cost {
            economical.extend(positive_grp);
        } else {
            uneconomical_count += positive_grp.len();
        }
    }

    (economical, uneconomical_count)
}

/// Plan exact byte size, fee, and change for an already-chosen set of UTXOs.
/// When `amount` is `None`, plans a single-output Send Max sweep with zero change.
fn plan_for_selected(
    selected: &[ParsedUtxo],
    recipient_version: u8,
    recipient_addr_hash: [u8; 32],
    amount: Option<u64>,
    eff_rate: u64,
    explicit_fee_grains: Option<u64>,
) -> Result<PlannedSpend, String> {
    if selected.is_empty() {
        return Err("no UTXOs selected for transaction".into());
    }
    if selected.len() > MAX_TX_IO {
        return Err(format!(
            "transaction requires {} inputs, exceeding MAX_TX_IO ({MAX_TX_IO})",
            selected.len()
        ));
    }

    let mut sorted = selected.to_vec();
    sorted.sort_by_key(|u| u.outpoint);
    let inputs: Vec<Outpoint> = sorted.iter().map(|u| u.outpoint).collect();

    let mut total_in = 0u64;
    let mut unique_signers: BTreeSet<[u8; 32]> = BTreeSet::new();
    for u in &sorted {
        total_in = total_in
            .checked_add(u.output.amount)
            .ok_or_else(|| "input sum overflow".to_string())?;
        unique_signers.insert(u.output.addr_hash);
    }

    let signer_count = unique_signers.len();
    let override_fee = explicit_fee_grains.unwrap_or(0);

    match amount {
        None => {
            // Send Max / sweep: single output, zero change, fixed-point exact byte size.
            let mut send_est = total_in;
            let mut best: Option<(usize, u64, u64)> = None;
            for _ in 0..4 {
                let bytes = exact_v1_tx_bytes(
                    &inputs,
                    &[TxOutput::new(
                        recipient_version,
                        recipient_addr_hash,
                        send_est,
                    )],
                    signer_count,
                );
                if bytes > MAX_TX_SIZE_BYTES {
                    return Err(format!(
                        "transaction size {bytes} bytes exceeds MAX_TX_SIZE_BYTES ({MAX_TX_SIZE_BYTES})"
                    ));
                }
                let min_fee = (bytes as u64)
                    .checked_mul(eff_rate)
                    .ok_or_else(|| "fee calculation overflow".to_string())?;
                let fee = min_fee.max(override_fee);
                if total_in <= fee {
                    return Err(format!(
                        "insufficient selected funds for send-max fee: have {total_in}, fee {fee}"
                    ));
                }
                let candidate_send = total_in - fee;
                let actual_bytes = exact_v1_tx_bytes(
                    &inputs,
                    &[TxOutput::new(
                        recipient_version,
                        recipient_addr_hash,
                        candidate_send,
                    )],
                    signer_count,
                );
                if actual_bytes <= bytes {
                    best = Some((actual_bytes, fee, candidate_send));
                    if actual_bytes == bytes {
                        break;
                    }
                    send_est = candidate_send;
                } else {
                    break;
                }
            }
            let (tx_bytes, fee_grains, amount_sent_grains) = best.ok_or_else(|| {
                "failed to converge on exact send-max transaction size".to_string()
            })?;
            if amount_sent_grains < DUST_FLOOR_GRAINS {
                return Err(format!(
                    "send-max amount {amount_sent_grains} after fee {fee_grains} is below dust floor {DUST_FLOOR_GRAINS}"
                ));
            }
            Ok(PlannedSpend {
                selected: sorted,
                tx_bytes,
                fee_grains,
                amount_sent_grains,
                change_grains: 0,
                has_change: false,
            })
        }
        Some(amt) => {
            if amt < DUST_FLOOR_GRAINS {
                return Err(format!(
                    "send amount {amt} is below dust floor {DUST_FLOOR_GRAINS}"
                ));
            }

            let out_recip = TxOutput::new(recipient_version, recipient_addr_hash, amt);
            let mut best_two: Option<(usize, u64, u64)> = None;
            let mut two_out_blocked_by_size = false;

            // Attempt 2-output layout (recipient + change >= DUST_FLOOR_GRAINS).
            if total_in > amt {
                let mut change_est = total_in - amt;
                for _ in 0..4 {
                    let bytes_2 = exact_v1_tx_bytes(
                        &inputs,
                        &[out_recip, TxOutput::new_v1([0u8; 32], change_est)],
                        signer_count,
                    );
                    if bytes_2 > MAX_TX_SIZE_BYTES {
                        two_out_blocked_by_size = true;
                        break;
                    }
                    let min_fee_2 = (bytes_2 as u64)
                        .checked_mul(eff_rate)
                        .ok_or_else(|| "fee calculation overflow".to_string())?;
                    let fee_2 = min_fee_2.max(override_fee);
                    let target_2 = amt
                        .checked_add(fee_2)
                        .ok_or_else(|| "amount + fee overflow".to_string())?;
                    if total_in < target_2 {
                        break;
                    }
                    let rem = total_in - target_2;
                    if rem < DUST_FLOOR_GRAINS {
                        break;
                    }
                    let actual_bytes_2 = exact_v1_tx_bytes(
                        &inputs,
                        &[out_recip, TxOutput::new_v1([0u8; 32], rem)],
                        signer_count,
                    );
                    if actual_bytes_2 <= bytes_2 {
                        best_two = Some((actual_bytes_2, fee_2, rem));
                        if actual_bytes_2 == bytes_2 {
                            break;
                        }
                        change_est = rem;
                    } else {
                        break;
                    }
                }
            }

            if let Some((tx_bytes, fee_grains, change_grains)) = best_two {
                return Ok(PlannedSpend {
                    selected: sorted,
                    tx_bytes,
                    fee_grains,
                    amount_sent_grains: amt,
                    change_grains,
                    has_change: true,
                });
            }

            // 1-output layout: sub-dust remainder (< DUST_FLOOR_GRAINS) is absorbed into fee.
            let bytes_1 = exact_v1_tx_bytes(&inputs, &[out_recip], signer_count);
            if bytes_1 > MAX_TX_SIZE_BYTES {
                return Err(format!(
                    "transaction size {bytes_1} bytes exceeds MAX_TX_SIZE_BYTES ({MAX_TX_SIZE_BYTES})"
                ));
            }
            let min_fee_1 = (bytes_1 as u64)
                .checked_mul(eff_rate)
                .ok_or_else(|| "fee calculation overflow".to_string())?;
            let req_fee_1 = min_fee_1.max(override_fee);
            let target_1 = amt
                .checked_add(req_fee_1)
                .ok_or_else(|| "amount + fee overflow".to_string())?;
            if total_in < target_1 {
                return Err(format!(
                    "insufficient spendable funds: have {total_in}, need {target_1} (amount {amt} + fee {req_fee_1})"
                ));
            }
            let total_fee = total_in - amt;
            let absorbed = total_fee - req_fee_1;
            if two_out_blocked_by_size && absorbed >= DUST_FLOOR_GRAINS {
                return Err(format!(
                    "adding a change output exceeds MAX_TX_SIZE_BYTES ({MAX_TX_SIZE_BYTES}); refusing to burn {absorbed} grains as excess fee"
                ));
            }

            Ok(PlannedSpend {
                selected: sorted,
                tx_bytes: bytes_1,
                fee_grains: total_fee,
                amount_sent_grains: amt,
                change_grains: 0,
                has_change: false,
            })
        }
    }
}

/// Select the maximum fitting set of economical UTXOs for a Send Max sweep within
/// `MAX_TX_IO` and `MAX_TX_SIZE_BYTES`.
fn select_max_fitting_plan(
    economical: &[ParsedUtxo],
    recipient_version: u8,
    recipient_addr_hash: [u8; 32],
    eff_rate: u64,
    explicit_fee_grains: Option<u64>,
) -> Result<PlannedSpend, String> {
    if economical.is_empty() {
        return Err("no economical spendable mature UTXOs available".into());
    }

    let same_addr_cost = 5u64.saturating_mul(eff_rate);
    let new_addr_cost = ((MIN_TX_AUTH_BYTES + 5) as u64).saturating_mul(eff_rate);

    let mut remaining = economical.to_vec();
    let mut picked: Vec<ParsedUtxo> = Vec::with_capacity(remaining.len().min(MAX_TX_IO));
    let mut selected_addrs: HashSet<[u8; 32]> = HashSet::new();

    while !remaining.is_empty() && picked.len() < MAX_TX_IO {
        let best_idx = remaining
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                let cost_a = if selected_addrs.contains(&a.output.addr_hash) {
                    same_addr_cost
                } else {
                    new_addr_cost
                };
                let cost_b = if selected_addrs.contains(&b.output.addr_hash) {
                    same_addr_cost
                } else {
                    new_addr_cost
                };
                let eff_a = i128::from(a.output.amount) - i128::from(cost_a);
                let eff_b = i128::from(b.output.amount) - i128::from(cost_b);
                eff_a
                    .cmp(&eff_b)
                    .then_with(|| a.output.amount.cmp(&b.output.amount))
                    .then_with(|| b.outpoint.cmp(&a.outpoint))
            })
            .map(|(i, _)| i)
            .unwrap();

        let cand = remaining.swap_remove(best_idx);
        picked.push(cand);

        // Verify candidate still fits within MAX_TX_SIZE_BYTES; if not, undo and stop.
        let mut ops: Vec<Outpoint> = picked.iter().map(|u| u.outpoint).collect();
        ops.sort();
        let mut signers: BTreeSet<[u8; 32]> = BTreeSet::new();
        let mut sum = 0u64;
        for u in &picked {
            signers.insert(u.output.addr_hash);
            sum = sum.saturating_add(u.output.amount);
        }
        let est_bytes = exact_v1_tx_bytes(
            &ops,
            &[TxOutput::new(
                recipient_version,
                recipient_addr_hash,
                sum.max(DUST_FLOOR_GRAINS),
            )],
            signers.len(),
        );
        if est_bytes > MAX_TX_SIZE_BYTES {
            picked.pop();
            continue;
        }
        selected_addrs.insert(picked.last().unwrap().output.addr_hash);
    }

    plan_for_selected(
        &picked,
        recipient_version,
        recipient_addr_hash,
        None,
        eff_rate,
        explicit_fee_grains,
    )
}

/// Greedy coin selection maximizing marginal effective value (largest-first while preferring
/// already-selected addresses to capture 260-byte SQIsign signature deduplication).
fn select_coins_for_amount(
    economical: &[ParsedUtxo],
    recipient_version: u8,
    recipient_addr_hash: [u8; 32],
    amount_grains: u64,
    eff_rate: u64,
    explicit_fee_grains: Option<u64>,
) -> Result<PlannedSpend, String> {
    if amount_grains < DUST_FLOOR_GRAINS {
        return Err(format!(
            "send amount {amount_grains} is below dust floor {DUST_FLOOR_GRAINS}"
        ));
    }
    if economical.is_empty() {
        return Err("no economical spendable mature UTXOs available".into());
    }

    let same_addr_cost = 5u64.saturating_mul(eff_rate);
    let new_addr_cost = ((MIN_TX_AUTH_BYTES + 5) as u64).saturating_mul(eff_rate);

    let mut remaining = economical.to_vec();
    let mut selected_addrs: HashSet<[u8; 32]> = HashSet::new();
    let mut picked: Vec<ParsedUtxo> = Vec::new();
    let mut total_in = 0u64;
    let mut last_err: Option<String> = None;

    while !remaining.is_empty() {
        let best_idx = remaining
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| {
                let cost_a = if selected_addrs.contains(&a.output.addr_hash) {
                    same_addr_cost
                } else {
                    new_addr_cost
                };
                let cost_b = if selected_addrs.contains(&b.output.addr_hash) {
                    same_addr_cost
                } else {
                    new_addr_cost
                };
                let eff_a = i128::from(a.output.amount) - i128::from(cost_a);
                let eff_b = i128::from(b.output.amount) - i128::from(cost_b);
                eff_a
                    .cmp(&eff_b)
                    .then_with(|| a.output.amount.cmp(&b.output.amount))
                    .then_with(|| b.outpoint.cmp(&a.outpoint))
            })
            .map(|(i, _)| i)
            .unwrap();

        let item = remaining.swap_remove(best_idx);
        selected_addrs.insert(item.output.addr_hash);
        total_in = total_in
            .checked_add(item.output.amount)
            .ok_or_else(|| "input sum overflow".to_string())?;
        picked.push(item);

        if picked.len() > MAX_TX_IO {
            return Err(format!(
                "transaction requires {} inputs, exceeding MAX_TX_IO ({MAX_TX_IO})",
                picked.len()
            ));
        }

        if total_in >= amount_grains {
            match plan_for_selected(
                &picked,
                recipient_version,
                recipient_addr_hash,
                Some(amount_grains),
                eff_rate,
                explicit_fee_grains,
            ) {
                Ok(plan) => return Ok(plan),
                Err(err) => {
                    if err.contains("insufficient") {
                        last_err = Some(err);
                    } else {
                        return Err(err);
                    }
                }
            }
        }
    }

    Err(last_err.unwrap_or_else(|| {
        format!(
            "insufficient mature spendable funds: have {total_in}, need at least {amount_grains} plus fee"
        )
    }))
}

fn sign_planned_spend(
    master_seed: &[u8; 64],
    plan: &PlannedSpend,
    hd_index_map: &HashMap<[u8; 32], u32>,
    recipient_version: u8,
    recipient_addr_hash: [u8; 32],
    change_addr_hash: [u8; 32],
) -> Result<BuiltTransaction, String> {
    // 1. Inputs MUST be strictly ascending by Outpoint (consensus rule).
    let inputs: Vec<Outpoint> = plan.selected.iter().map(|u| u.outpoint).collect();
    for w in inputs.windows(2) {
        if w[0] >= w[1] {
            return Err("internal error: inputs are not strictly ascending".into());
        }
    }

    // 2. Outputs MUST be non-decreasing by (addr_version, addr_hash, amount) (consensus rule).
    let mut outputs = vec![TxOutput::new(
        recipient_version,
        recipient_addr_hash,
        plan.amount_sent_grains,
    )];
    if plan.has_change {
        outputs.push(TxOutput::new_v1(change_addr_hash, plan.change_grains));
    }
    outputs.sort();

    // 3. Encode unsigned body and compute non-malleable txid + reorg-safe sighash.
    let body_bytes = encode_normal_body(&inputs, &outputs);
    let txid = blake3_domain(b"scruple-txid-v1", &body_bytes);

    let mut sighash_preimage = Vec::with_capacity(32 + plan.selected.len() * 48);
    sighash_preimage.extend_from_slice(&txid);
    for u in &plan.selected {
        sighash_preimage.extend_from_slice(&u.txid);
        u.output.encode(&mut sighash_preimage);
    }
    let sighash = blake3_domain(b"scruple-sighash-v1", &sighash_preimage);

    // 4. Deduplicate signers strictly ascending by (addr_version = 1, addr_hash).
    let mut unique_signers: BTreeMap<[u8; 32], u32> = BTreeMap::new();
    for u in &plan.selected {
        let &hd_index = hd_index_map.get(&u.output.addr_hash).ok_or_else(|| {
            format!(
                "missing HD derivation index for UTXO address {}",
                hex::encode(u.output.addr_hash)
            )
        })?;
        unique_signers.insert(u.output.addr_hash, hd_index);
    }

    // 5. Ephemerally derive each SQIsign Level 1 key, sign sighash, and zeroize immediately.
    let mut raw_tx = body_bytes;
    write_varint(&mut raw_tx, unique_signers.len() as u64);

    for (expected_addr_hash, hd_index) in unique_signers {
        let ephemeral = derive_signing_key(master_seed, hd_index);
        let derived_hash = address_hash_from_pubkey(&ephemeral.pubkey);
        if derived_hash != expected_addr_hash {
            drop(ephemeral);
            return Err(format!(
                "HD index {hd_index} derived address {} does not match UTXO address {}",
                hex::encode(derived_hash),
                hex::encode(expected_addr_hash)
            ));
        }

        let sk = SigningKey::<Level1>::from_bytes(&ephemeral.secret_key)
            .map_err(|_| "invalid SQIsign Level1 secret key encoding".to_string())?;
        let mut rng = OsRng;
        let sig = sk
            .sign(&sighash, &mut rng)
            .map_err(|_| "SQIsign Level1 signing failed".to_string())?;
        let compressed = sig.compress();
        let sig_bytes: [u8; SQISIGN_SIG_LEN] = compressed
            .to_bytes()
            .as_slice()
            .try_into()
            .map_err(|_| "SQIsign Level1 compressed signature must be 176 bytes".to_string())?;

        let pubkey = ephemeral.pubkey;
        // Explicitly drop and zeroize signing key material before moving on.
        drop(sk);
        drop(ephemeral);

        // SingleSig wire encoding: tag(1) || pubkey(83) || compressed_sig(176) = 260 bytes.
        raw_tx.push(ADDR_VERSION_V1);
        raw_tx.extend_from_slice(&pubkey);
        raw_tx.extend_from_slice(&sig_bytes);
    }

    if raw_tx.len() > MAX_TX_SIZE_BYTES {
        return Err(format!(
            "signed transaction size {} exceeds MAX_TX_SIZE_BYTES ({MAX_TX_SIZE_BYTES})",
            raw_tx.len()
        ));
    }
    if raw_tx.len() != plan.tx_bytes {
        return Err(format!(
            "internal error: serialized tx size {} != planned size {}",
            raw_tx.len(),
            plan.tx_bytes
        ));
    }

    Ok(BuiltTransaction {
        txid: hex::encode(txid),
        tx_hex: hex::encode(&raw_tx),
        tx_bytes: raw_tx.len(),
        fee_grains: plan.fee_grains,
        change_grains: plan.change_grains,
        spent_outpoints: inputs,
        used_change_output: plan.has_change,
    })
}

fn parse_hd_index_map(raw: &HashMap<String, u32>) -> Result<HashMap<[u8; 32], u32>, String> {
    let mut out = HashMap::with_capacity(raw.len());
    for (k, &v) in raw {
        let hash = parse_hash32_hex(k, "utxo_hd_indices key")?;
        out.insert(hash, v);
    }
    Ok(out)
}

/// Verify a 176-byte compressed SQIsign Round-3 Level 1 signature against an 83-byte public key.
pub fn verify_sqisign_signature(
    pubkey: &[u8; SQISIGN_PK_LEN],
    msg: &[u8],
    sig: &[u8; SQISIGN_SIG_LEN],
) -> Result<(), String> {
    let pk = PublicKey::<Level1>::from_bytes(pubkey)
        .map_err(|_| "invalid SQIsign Level1 public key encoding".to_string())?;
    let csig = CompressedSignature::<Level1>::from_bytes(sig)
        .map_err(|_| "invalid SQIsign Level1 signature encoding".to_string())?;
    pk.verify_compressed(msg, &csig)
        .map_err(|_| "SQIsign Level1 signature verification failed".to_string())
}

/// Compute exact coin selection and fee estimate without running SQIsign signing.
///
/// - Computes `max_sendable_grains` from all economical mature v1 UTXOs at `fee_rate_grains_per_byte`.
/// - When `amount_grains == 0`, returns the exact Send Max sweep estimate (or zeros if no economical
///   balance is available).
/// - When `0 < amount_grains < DUST_FLOOR_GRAINS`, returns an error.
pub fn estimate_spend_fee(
    spendable_utxos: &[NodeUtxo],
    recipient_version: u8,
    amount_grains: u64,
    fee_rate_grains_per_byte: u64,
) -> Result<FeeEstimate, String> {
    if !is_supported_addr_version(recipient_version) {
        return Err(format!(
            "unsupported recipient address version {recipient_version}"
        ));
    }

    let eff_rate = fee_rate_grains_per_byte.max(MIN_RELAY_FEE_PER_BYTE);
    let parsed = parse_spendable_v1_utxos(spendable_utxos, None)?;
    let (economical, uneconomical_count) = filter_economical_utxos(parsed, eff_rate);

    let max_plan =
        select_max_fitting_plan(&economical, recipient_version, [0u8; 32], eff_rate, None);
    let max_sendable_grains = max_plan.as_ref().map(|p| p.amount_sent_grains).unwrap_or(0);

    if amount_grains == 0 {
        return match max_plan {
            Ok(plan) => Ok(FeeEstimate {
                tx_bytes: plan.tx_bytes,
                fee_grains: plan.fee_grains,
                fee_rate_grains_per_byte: eff_rate,
                input_count: plan.selected.len(),
                has_change: false,
                change_grains: 0,
                max_sendable_grains: plan.amount_sent_grains,
            }),
            Err(_) => Ok(FeeEstimate {
                tx_bytes: 0,
                fee_grains: 0,
                fee_rate_grains_per_byte: eff_rate,
                input_count: 0,
                has_change: false,
                change_grains: 0,
                max_sendable_grains: 0,
            }),
        };
    }

    if amount_grains < DUST_FLOOR_GRAINS {
        return Err(format!(
            "send amount {amount_grains} is below dust floor {DUST_FLOOR_GRAINS}"
        ));
    }

    if economical.is_empty() {
        if uneconomical_count > 0 {
            return Err(format!(
                "no economical UTXOs at {eff_rate} grains/byte ({uneconomical_count} dust UTXO(s) cost more in fee than their value)"
            ));
        }
        return Err("insufficient mature spendable funds: no mature UTXOs available".into());
    }

    let plan = select_coins_for_amount(
        &economical,
        recipient_version,
        [0u8; 32],
        amount_grains,
        eff_rate,
        None,
    )?;

    Ok(FeeEstimate {
        tx_bytes: plan.tx_bytes,
        fee_grains: plan.fee_grains,
        fee_rate_grains_per_byte: eff_rate,
        input_count: plan.selected.len(),
        has_change: plan.has_change,
        change_grains: plan.change_grains,
        max_sendable_grains,
    })
}

/// Build, canonically sort, and sign a spend transaction using ephemeral HD SQIsign keys
/// derived from `master_seed`. All secret keys are zeroized before returning.
pub fn build_and_sign_spend(
    master_seed: &[u8; 64],
    req: &TxBuildRequest,
) -> Result<BuiltTransaction, String> {
    if !is_supported_addr_version(req.recipient_version) {
        return Err(format!(
            "unsupported recipient address version {}",
            req.recipient_version
        ));
    }
    if req.amount_grains < DUST_FLOOR_GRAINS {
        return Err(format!(
            "send amount {} is below dust floor {DUST_FLOOR_GRAINS}",
            req.amount_grains
        ));
    }

    let eff_rate = req.fee_rate_grains_per_byte.max(MIN_RELAY_FEE_PER_BYTE);
    let hd_index_map = parse_hd_index_map(&req.utxo_hd_indices)?;
    let parsed = parse_spendable_v1_utxos(&req.spendable_utxos, Some(&hd_index_map))?;
    if parsed.is_empty() {
        return Err(
            "insufficient mature spendable funds: no spendable mature UTXOs available".into(),
        );
    }

    let (economical, uneconomical_count) = filter_economical_utxos(parsed, eff_rate);
    if economical.is_empty() {
        return Err(format!(
            "no economical UTXOs at {eff_rate} grains/byte ({uneconomical_count} dust UTXO(s) cost more in fee than their value)"
        ));
    }

    let plan = select_coins_for_amount(
        &economical,
        req.recipient_version,
        req.recipient_addr_hash,
        req.amount_grains,
        eff_rate,
        req.explicit_fee_grains,
    )?;

    sign_planned_spend(
        master_seed,
        &plan,
        &hd_index_map,
        req.recipient_version,
        req.recipient_addr_hash,
        req.change_addr_hash,
    )
}

/// Build, canonically sort, and sign a Send Max sweep transaction consuming all economical
/// mature v1 UTXOs (up to `MAX_TX_IO` / `MAX_TX_SIZE_BYTES`) into a single recipient output
/// with zero change. Returns `(BuiltTransaction, amount_sent_grains)`.
pub fn build_and_sign_send_max(
    master_seed: &[u8; 64],
    req: &TxBuildRequest,
) -> Result<(BuiltTransaction, u64), String> {
    if !is_supported_addr_version(req.recipient_version) {
        return Err(format!(
            "unsupported recipient address version {}",
            req.recipient_version
        ));
    }

    let eff_rate = req.fee_rate_grains_per_byte.max(MIN_RELAY_FEE_PER_BYTE);
    let hd_index_map = parse_hd_index_map(&req.utxo_hd_indices)?;
    let parsed = parse_spendable_v1_utxos(&req.spendable_utxos, Some(&hd_index_map))?;
    if parsed.is_empty() {
        return Err(
            "insufficient mature spendable funds: no spendable mature UTXOs available".into(),
        );
    }

    let (economical, uneconomical_count) = filter_economical_utxos(parsed, eff_rate);
    if economical.is_empty() {
        return Err(format!(
            "no economical UTXOs at {eff_rate} grains/byte ({uneconomical_count} dust UTXO(s) cost more in fee than their value)"
        ));
    }

    let plan = select_max_fitting_plan(
        &economical,
        req.recipient_version,
        req.recipient_addr_hash,
        eff_rate,
        req.explicit_fee_grains,
    )?;

    let built = sign_planned_spend(
        master_seed,
        &plan,
        &hd_index_map,
        req.recipient_version,
        req.recipient_addr_hash,
        req.change_addr_hash,
    )?;
    Ok((built, plan.amount_sent_grains))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scruple::hd::{derive_address, import_mnemonic_wallet};
    use crate::types::{ScrupleNetwork, GRAINS_PER_XSL};

    const TEST_MNEMONIC_24: &str = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon art";

    /// Minimal strict canonical decoder for unit tests to verify every wire byte of produced txs.
    struct TestDecoder<'a> {
        data: &'a [u8],
        pos: usize,
    }

    impl<'a> TestDecoder<'a> {
        fn new(data: &'a [u8]) -> Self {
            Self { data, pos: 0 }
        }
        fn read_u8(&mut self) -> u8 {
            let b = self.data[self.pos];
            self.pos += 1;
            b
        }
        fn read_exact<const N: usize>(&mut self) -> [u8; N] {
            let arr: [u8; N] = self.data[self.pos..self.pos + N].try_into().unwrap();
            self.pos += N;
            arr
        }
        fn read_varint(&mut self) -> u64 {
            let mut result = 0u64;
            let mut shift = 0u32;
            loop {
                let byte = self.read_u8();
                assert!(!(shift > 0 && byte == 0), "non-canonical varint");
                result |= u64::from(byte & 0x7f) << shift;
                if (byte & 0x80) == 0 {
                    return result;
                }
                shift += 7;
            }
        }
        fn assert_eof(&self) {
            assert_eq!(self.pos, self.data.len(), "trailing bytes in tx");
        }
    }

    struct DecodedTx {
        inputs: Vec<Outpoint>,
        outputs: Vec<TxOutput>,
        auth: Vec<([u8; SQISIGN_PK_LEN], [u8; SQISIGN_SIG_LEN])>,
        body_end: usize,
    }

    fn decode_normal_tx(bytes: &[u8]) -> DecodedTx {
        let mut dec = TestDecoder::new(bytes);
        assert_eq!(dec.read_u8(), 0, "expected normal tx flag 0");
        let in_len = dec.read_varint() as usize;
        let mut inputs = Vec::with_capacity(in_len);
        for _ in 0..in_len {
            let height = dec.read_varint();
            let tx_index = dec.read_varint() as u32;
            let out_index = dec.read_varint() as u32;
            inputs.push(Outpoint {
                height,
                tx_index,
                out_index,
            });
        }
        let out_len = dec.read_varint() as usize;
        let mut outputs = Vec::with_capacity(out_len);
        for _ in 0..out_len {
            let addr_version = dec.read_u8();
            let addr_hash = dec.read_exact::<32>();
            let amount = dec.read_varint();
            outputs.push(TxOutput {
                addr_version,
                addr_hash,
                amount,
            });
        }
        let body_end = dec.pos;
        let auth_len = dec.read_varint() as usize;
        let mut auth = Vec::with_capacity(auth_len);
        for _ in 0..auth_len {
            assert_eq!(dec.read_u8(), ADDR_VERSION_V1, "expected SingleSig tag 1");
            let pk = dec.read_exact::<SQISIGN_PK_LEN>();
            let sig = dec.read_exact::<SQISIGN_SIG_LEN>();
            auth.push((pk, sig));
        }
        dec.assert_eof();
        DecodedTx {
            inputs,
            outputs,
            auth,
            body_end,
        }
    }

    fn make_utxo(
        height: u64,
        tx_index: u32,
        out_index: u32,
        txid_byte: u8,
        addr_hash: &str,
        amount: u64,
        mature: bool,
    ) -> NodeUtxo {
        NodeUtxo {
            outpoint: Outpoint {
                height,
                tx_index,
                out_index,
            },
            txid: hex::encode([txid_byte; 32]),
            addr_version: ADDR_VERSION_V1,
            addr_hash: addr_hash.to_string(),
            amount,
            is_coinbase: tx_index == 0,
            mature,
        }
    }

    #[test]
    fn builds_canonically_sorted_deduplicated_auth_and_verifies_sqisign() {
        let wallet = import_mnemonic_wallet(TEST_MNEMONIC_24).unwrap();
        let recv0 = derive_address(&wallet.master_seed, 0, ScrupleNetwork::Devnet);
        let recv2 = derive_address(&wallet.master_seed, 2, ScrupleNetwork::Devnet);
        let chg1 = derive_address(&wallet.master_seed, 1, ScrupleNetwork::Devnet);
        let chg1_hash: [u8; 32] = hex::decode(&chg1.addr_hash_hex)
            .unwrap()
            .try_into()
            .unwrap();
        let recipient_hash = [0x99u8; 32];

        // Supply UTXOs intentionally out of order, with:
        // - 2 UTXOs sharing recv0 (tests SQIsign auth deduplication: 3 inputs -> 2 auth entries!)
        // - 1 UTXO on recv2
        // - 1 immature UTXO (must be ignored!)
        // - 1 duplicate Outpoint (must be deduplicated!)
        let u1 = make_utxo(10, 0, 0, 0x11, &recv0.addr_hash_hex, 50_000_000, true);
        let u2 = make_utxo(5, 1, 2, 0x22, &recv0.addr_hash_hex, 40_000_000, true);
        let u3 = make_utxo(7, 0, 0, 0x33, &recv2.addr_hash_hex, 30_000_000, true);
        let immature = make_utxo(100, 0, 0, 0x44, &recv0.addr_hash_hex, 500_000_000, false);

        let spendable = vec![u1.clone(), u1.clone(), u2.clone(), u3.clone(), immature];
        let mut indices = HashMap::new();
        indices.insert(recv0.addr_hash_hex.clone(), 0);
        indices.insert(recv2.addr_hash_hex.clone(), 2);

        // Spend 100_000_000 grains (requires all 3 mature UTXOs = 120_000_000 total).
        let est = estimate_spend_fee(&spendable, ADDR_VERSION_V1, 100_000_000, 2).unwrap();
        assert_eq!(est.input_count, 3);
        assert!(est.has_change);
        assert_eq!(est.fee_rate_grains_per_byte, 2);
        assert_eq!(est.fee_grains, (est.tx_bytes as u64) * 2);
        assert_eq!(
            100_000_000 + est.fee_grains + est.change_grains,
            120_000_000
        );
        assert!(est.max_sendable_grains > 119_000_000 && est.max_sendable_grains < 120_000_000);

        let req = TxBuildRequest {
            spendable_utxos: spendable,
            utxo_hd_indices: indices,
            recipient_version: ADDR_VERSION_V1,
            recipient_addr_hash: recipient_hash,
            amount_grains: 100_000_000,
            fee_rate_grains_per_byte: 2,
            explicit_fee_grains: None,
            change_addr_hash: chg1_hash,
        };
        let built = build_and_sign_spend(&wallet.master_seed, &req).unwrap();
        assert_eq!(built.tx_bytes, est.tx_bytes);
        assert_eq!(built.fee_grains, est.fee_grains);
        assert_eq!(built.change_grains, est.change_grains);
        assert!(built.used_change_output);
        assert_eq!(
            built.spent_outpoints,
            vec![u2.outpoint, u3.outpoint, u1.outpoint]
        );

        // Decode raw bytes and verify EVERY consensus invariant.
        let raw = hex::decode(&built.tx_hex).unwrap();
        assert_eq!(raw.len(), built.tx_bytes);
        let decoded = decode_normal_tx(&raw);

        // Inputs strictly ascending
        assert_eq!(decoded.inputs, vec![u2.outpoint, u3.outpoint, u1.outpoint]);
        for w in decoded.inputs.windows(2) {
            assert!(w[0] < w[1]);
        }

        // Outputs non-decreasing and exact values
        assert_eq!(decoded.outputs.len(), 2);
        assert!(decoded.outputs[0] <= decoded.outputs[1]);
        let recip_out = decoded
            .outputs
            .iter()
            .find(|o| o.addr_hash == recipient_hash)
            .unwrap();
        let chg_out = decoded
            .outputs
            .iter()
            .find(|o| o.addr_hash == chg1_hash)
            .unwrap();
        assert_eq!(recip_out.amount, 100_000_000);
        assert_eq!(chg_out.amount, built.change_grains);

        // Non-malleable txid matches BLAKE3("scruple-txid-v1" || body)
        let recomputed_txid = blake3_domain(b"scruple-txid-v1", &raw[..decoded.body_end]);
        assert_eq!(hex::encode(recomputed_txid), built.txid);

        // Auth deduplicated (2 entries for 3 inputs!) and strictly ascending by addr_hash
        assert_eq!(decoded.auth.len(), 2);
        let auth_hashes: Vec<[u8; 32]> = decoded
            .auth
            .iter()
            .map(|(pk, _)| address_hash_from_pubkey(pk))
            .collect();
        assert!(auth_hashes[0] < auth_hashes[1]);

        // Recompute reorg-safe sighash in sorted input order (u2, u3, u1) and verify SQIsign signatures!
        let ordered_utxos = [&u2, &u3, &u1];
        let mut sh_buf = Vec::new();
        sh_buf.extend_from_slice(&recomputed_txid);
        for u in ordered_utxos {
            sh_buf.extend_from_slice(&hex::decode(&u.txid).unwrap());
            let ah: [u8; 32] = hex::decode(&u.addr_hash).unwrap().try_into().unwrap();
            TxOutput::new(u.addr_version, ah, u.amount).encode(&mut sh_buf);
        }
        let sighash = blake3_domain(b"scruple-sighash-v1", &sh_buf);
        for (pk, sig) in &decoded.auth {
            verify_sqisign_signature(pk, &sighash, sig).expect("valid SQIsign tx signature");
        }
    }

    #[test]
    fn absorbs_sub_dust_change_and_enforces_dust_floor_and_send_max() {
        let wallet = import_mnemonic_wallet(TEST_MNEMONIC_24).unwrap();
        let recv0 = derive_address(&wallet.master_seed, 0, ScrupleNetwork::Mainnet);
        let chg1 = derive_address(&wallet.master_seed, 1, ScrupleNetwork::Mainnet);
        let chg1_hash: [u8; 32] = hex::decode(&chg1.addr_hash_hex)
            .unwrap()
            .try_into()
            .unwrap();
        let recipient_hash = [0x55u8; 32];

        let u = make_utxo(2, 0, 0, 0xaa, &recv0.addr_hash_hex, 100_000, true);
        let mut indices = HashMap::new();
        indices.insert(recv0.addr_hash_hex.clone(), 0);

        // Below dust floor rejected
        let dust_err = estimate_spend_fee(std::slice::from_ref(&u), ADDR_VERSION_V1, 4_999, 1);
        assert!(dust_err.is_err());

        // Sub-dust change (< 5_000) must be absorbed into fee (1 output, used_change_output = false)
        let est_subdust =
            estimate_spend_fee(std::slice::from_ref(&u), ADDR_VERSION_V1, 97_000, 1).unwrap();
        assert!(!est_subdust.has_change);
        assert_eq!(est_subdust.change_grains, 0);
        assert_eq!(est_subdust.fee_grains, 3_000);
        assert!(est_subdust.fee_grains >= est_subdust.tx_bytes as u64);

        let req_subdust = TxBuildRequest {
            spendable_utxos: vec![u.clone()],
            utxo_hd_indices: indices.clone(),
            recipient_version: ADDR_VERSION_V2, // also verify v2 multisig recipient works!
            recipient_addr_hash: recipient_hash,
            amount_grains: 97_000,
            fee_rate_grains_per_byte: 1,
            explicit_fee_grains: None,
            change_addr_hash: chg1_hash,
        };
        let tx_subdust = build_and_sign_spend(&wallet.master_seed, &req_subdust).unwrap();
        assert!(!tx_subdust.used_change_output);
        assert_eq!(tx_subdust.change_grains, 0);
        assert_eq!(tx_subdust.fee_grains, 3_000);
        let dec = decode_normal_tx(&hex::decode(&tx_subdust.tx_hex).unwrap());
        assert_eq!(dec.outputs.len(), 1);
        assert_eq!(dec.outputs[0].addr_version, ADDR_VERSION_V2);
        assert_eq!(dec.outputs[0].amount, 97_000);

        // Send Max (amount_grains == 0 in estimate_spend_fee AND build_and_sign_send_max)
        let est_max = estimate_spend_fee(std::slice::from_ref(&u), ADDR_VERSION_V1, 0, 1).unwrap();
        assert!(!est_max.has_change);
        assert_eq!(est_max.change_grains, 0);
        assert_eq!(est_max.max_sendable_grains + est_max.fee_grains, 100_000);
        assert_eq!(est_max.fee_grains, est_max.tx_bytes as u64);

        let req_max = TxBuildRequest {
            spendable_utxos: vec![u.clone()],
            utxo_hd_indices: indices,
            recipient_version: ADDR_VERSION_V1,
            recipient_addr_hash: recipient_hash,
            amount_grains: 0,
            fee_rate_grains_per_byte: 1,
            explicit_fee_grains: None,
            change_addr_hash: chg1_hash,
        };
        let (tx_max, sent_max) = build_and_sign_send_max(&wallet.master_seed, &req_max).unwrap();
        assert_eq!(sent_max, est_max.max_sendable_grains);
        assert!(!tx_max.used_change_output);
        assert_eq!(tx_max.fee_grains, est_max.fee_grains);
        assert_eq!(tx_max.tx_bytes, est_max.tx_bytes);

        // Passing max_sendable_grains into build_and_sign_spend produces the exact same 1-output sweep!
        let mut req_exact_max = req_max;
        req_exact_max.amount_grains = est_max.max_sendable_grains;
        let tx_exact_max = build_and_sign_spend(&wallet.master_seed, &req_exact_max).unwrap();
        assert!(!tx_exact_max.used_change_output);
        assert_eq!(tx_exact_max.fee_grains, est_max.fee_grains);
        assert_eq!(tx_exact_max.tx_bytes, est_max.tx_bytes);
        assert_eq!(tx_exact_max.txid, tx_max.txid);
    }

    #[test]
    fn rejects_immature_only_insufficient_and_wrong_hd_index() {
        let wallet = import_mnemonic_wallet(TEST_MNEMONIC_24).unwrap();
        let recv0 = derive_address(&wallet.master_seed, 0, ScrupleNetwork::Devnet);
        let immature = make_utxo(10, 0, 0, 0x01, &recv0.addr_hash_hex, GRAINS_PER_XSL, false);

        // Only immature UTXO -> insufficient
        assert!(
            estimate_spend_fee(std::slice::from_ref(&immature), ADDR_VERSION_V1, 10_000, 1)
                .is_err()
        );

        // Wrong HD index mapped to addr_hash must fail safely before signing
        let mature = make_utxo(1, 0, 0, 0x02, &recv0.addr_hash_hex, GRAINS_PER_XSL, true);
        let mut bad_indices = HashMap::new();
        bad_indices.insert(recv0.addr_hash_hex.clone(), 2); // actually index 0!
        let req = TxBuildRequest {
            spendable_utxos: vec![mature],
            utxo_hd_indices: bad_indices,
            recipient_version: ADDR_VERSION_V1,
            recipient_addr_hash: [0x11u8; 32],
            amount_grains: 50_000,
            fee_rate_grains_per_byte: 1,
            explicit_fee_grains: None,
            change_addr_hash: [0x22u8; 32],
        };
        let err = build_and_sign_spend(&wallet.master_seed, &req).unwrap_err();
        assert!(err.contains("does not match UTXO address"));
    }
}
