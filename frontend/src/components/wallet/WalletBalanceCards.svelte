<script lang="ts">
  import { SCRUPLE_SYMBOL } from '../../lib/format';
  import type { WalletBalance } from '../../lib/types';

  interface Props {
    balance: WalletBalance | null;
    loading: boolean;
    backedUp: boolean;
    confirmingBackup: boolean;
    canManage: boolean;
    onrefresh: () => void;
    onconfirmbackup: () => void;
  }

  let {
    balance,
    loading,
    backedUp,
    confirmingBackup,
    canManage,
    onrefresh,
    onconfirmbackup,
  }: Props = $props();
</script>

<div class="stack" style="gap: 12px;">
  {#if !backedUp}
    <div class="alert alert-warning">
      <div class="spacer">
        <strong>Recovery phrase backup not confirmed</strong>
        <p class="text-xs" style="margin-top: 2px;">
          Ensure your 24-word BIP-39 phrase is written down offline before holding significant funds in this hot wallet.
        </p>
      </div>
      {#if canManage}
        <button
          type="button"
          class="btn btn-sm"
          disabled={confirmingBackup}
          onclick={onconfirmbackup}
        >
          {confirmingBackup ? 'Confirming…' : 'Mark Backed Up'}
        </button>
      {/if}
    </div>
  {/if}

  <div class="row" style="justify-content: space-between;">
    <div>
      <h2 style="font-size: 15px;">Hot Wallet Balance</h2>
      <p class="text-xs muted">Live UTXO and mempool state from your validating Scruple node.</p>
    </div>
    <button type="button" class="btn btn-sm" disabled={loading} onclick={onrefresh}>
      {loading ? 'Refreshing…' : 'Refresh Balance'}
    </button>
  </div>

  <div class="balance-grid">
    <div class="card balance-card balance-card-primary">
      <div class="balance-label">Confirmed Spendable</div>
      <div class="balance-value tabular">
        <span class="balance-symbol">{SCRUPLE_SYMBOL}</span>
        {balance ? balance.confirmed_spendable_xsl : '—'}
        <span class="balance-unit">XSL</span>
      </div>
      <div class="text-xs muted tabular balance-meta">
        {#if balance}
          {balance.spendable_utxo_count} spendable {balance.spendable_utxo_count === 1 ? 'UTXO' : 'UTXOs'}
        {:else}
          Loading…
        {/if}
      </div>
    </div>

    <div class="card balance-card">
      <div class="balance-label">Unconfirmed / Pending</div>
      <div class="balance-value tabular">
        {#if balance}
          {#if balance.unconfirmed_incoming_grains > 0}
            <span style="color: var(--success);">+{balance.unconfirmed_incoming_xsl}</span>
          {:else}
            {balance.unconfirmed_incoming_xsl}
          {/if}
          <span class="balance-unit">XSL</span>
        {:else}
          —
        {/if}
      </div>
      <div class="text-xs muted tabular balance-meta">
        {#if balance && balance.pending_outgoing_grains > 0}
          <span style="color: var(--warning);">−{balance.pending_outgoing_xsl} XSL outgoing in mempool</span>
        {:else if balance}
          No pending outgoing spends
        {:else}
          Loading…
        {/if}
      </div>
    </div>

    <div class="card balance-card">
      <div class="balance-label">Immature Coinbase</div>
      <div class="balance-value tabular">
        <span class="balance-symbol muted">{SCRUPLE_SYMBOL}</span>
        {balance ? balance.immature_xsl : '—'}
        <span class="balance-unit">XSL</span>
      </div>
      <div class="text-xs muted tabular balance-meta">
        {#if balance}
          Total wallet: {balance.total_xsl} XSL ({balance.utxo_count} UTXOs)
        {:else}
          Loading…
        {/if}
      </div>
    </div>

    <div class="card balance-card">
      <div class="balance-label">Suggested Network Fee</div>
      <div class="balance-value tabular">
        {balance ? balance.recommended_fee_per_byte : '—'}
        <span class="balance-unit">gr/B</span>
      </div>
      <div class="text-xs muted balance-meta">
        Minimum relay fee: 1 gr/B
      </div>
    </div>
  </div>
</div>

<style>
  .balance-grid {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 14px;
  }

  @media (max-width: 1024px) {
    .balance-grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }

  @media (max-width: 560px) {
    .balance-grid {
      grid-template-columns: 1fr;
    }
  }

  .balance-card {
    padding: 16px 18px;
  }

  .balance-card-primary {
    border-color: var(--accent-border);
    background: linear-gradient(180deg, var(--accent-soft) 0%, var(--surface) 48%);
  }

  .balance-label {
    font-size: 11.5px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--muted);
    margin-bottom: 6px;
  }

  .balance-value {
    font-size: 22px;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--text);
    line-height: 1.2;
    word-break: break-word;
  }

  .balance-symbol {
    color: var(--accent);
    margin-right: 2px;
  }

  .balance-unit {
    font-size: 12.5px;
    font-weight: 600;
    color: var(--muted);
    margin-left: 3px;
  }

  .balance-meta {
    margin-top: 6px;
  }
</style>
