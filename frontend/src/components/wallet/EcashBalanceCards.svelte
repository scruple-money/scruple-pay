<script lang="ts">
  import { formatGrainsAsXsl, SCRUPLE_SYMBOL } from '../../lib/format';
  import type { EcashWalletOverview } from '../../lib/types';

  interface Props {
    overview: EcashWalletOverview | null;
    loading: boolean;
    canManage: boolean;
    consolidatingFed: string | null;
    migratingFed: string | null;
    onrefresh: () => void;
    onconsolidate: (federationId: string, mintName: string) => void;
    onmigrate: (federationId: string, mintName: string) => void;
  }

  let {
    overview,
    loading,
    canManage,
    consolidatingFed,
    migratingFed,
    onrefresh,
    onconsolidate,
    onmigrate,
  }: Props = $props();

  const enabledMintsCount = $derived(
    overview ? overview.mints.filter((m) => m.enabled).length : 0
  );

  const primaryMint = $derived(
    overview?.mints.find((m) => m.is_primary) ?? overview?.mints[0] ?? null
  );

  const mintsNeedingConsolidation = $derived(
    overview ? overview.mints.filter((m) => m.unspent_note_count > 4) : []
  );

  const mintsWithRetiredNotes = $derived(
    overview ? overview.mints.filter((m) => m.retired_tree_grains > 0) : []
  );

  const maxSingleSendAcrossMints = $derived.by(() => {
    if (!overview || overview.mints.length === 0) return 0;
    return overview.mints.reduce((max, m) => Math.max(max, m.max_single_send_grains), 0);
  });
</script>

<div class="stack" style="gap: 12px;">
  <!-- Retired Tree Warning -->
  {#if overview?.retired_tree_warning || mintsWithRetiredNotes.length > 0}
    <div class="alert alert-danger">
      <div class="spacer">
        <strong>Retired Merkle tree notes require migration</strong>
        <p class="text-xs" style="margin-top: 3px;">
          One or more connected mints rotated their Merkle tree. Migrate notes on retired trees before their sunset deadline to preserve spendability.
        </p>
      </div>
      {#if canManage}
        <div class="row-wrap" style="gap: 6px;">
          {#each mintsWithRetiredNotes as m (m.federation_id)}
            <button
              type="button"
              class="btn btn-danger btn-sm"
              disabled={migratingFed !== null}
              onclick={() => onmigrate(m.federation_id, m.name)}
            >
              {migratingFed === m.federation_id
                ? 'Migrating…'
                : `Migrate ${m.name} (${formatGrainsAsXsl(m.retired_tree_grains)} XSL)`}
            </button>
          {/each}
        </div>
      {/if}
    </div>
  {/if}

  <!-- Consolidation Advisory Banner -->
  {#if overview && (overview.notes_needing_consolidation > 0 || mintsNeedingConsolidation.length > 0)}
    <div class="alert alert-warning">
      <div class="spacer">
        <strong>
          Note consolidation recommended ({overview.notes_needing_consolidation || overview.total_unspent_notes} fragmented notes)
        </strong>
        <p class="text-xs" style="margin-top: 3px;">
          SIP-0002 swaps spend up to 4 notes per transaction. Consolidating small checkout notes increases your maximum single send or melt amount.
        </p>
      </div>
      {#if canManage}
        <div class="row-wrap" style="gap: 6px;">
          {#if mintsNeedingConsolidation.length > 0}
            {#each mintsNeedingConsolidation as m (m.federation_id)}
              <button
                type="button"
                class="btn btn-sm"
                disabled={consolidatingFed !== null}
                onclick={() => onconsolidate(m.federation_id, m.name)}
              >
                {consolidatingFed === m.federation_id
                  ? 'Consolidating…'
                  : `Consolidate ${m.name}`}
              </button>
            {/each}
          {:else if primaryMint}
            <button
              type="button"
              class="btn btn-sm"
              disabled={consolidatingFed !== null}
              onclick={() => onconsolidate(primaryMint.federation_id, primaryMint.name)}
            >
              {consolidatingFed === primaryMint.federation_id ? 'Consolidating…' : 'Consolidate Notes'}
            </button>
          {/if}
        </div>
      {/if}
    </div>
  {/if}

  <div class="row" style="justify-content: space-between;">
    <div>
      <h2 style="font-size: 15px;">Ecash Wallet Balance</h2>
      <p class="text-xs muted">Instant post-quantum SIP-0002 bearer notes across connected Scruple mints.</p>
    </div>
    <button type="button" class="btn btn-sm" disabled={loading} onclick={onrefresh}>
      {loading ? 'Refreshing…' : 'Refresh Balance'}
    </button>
  </div>

  <div class="balance-grid">
    <div class="card balance-card balance-card-primary">
      <div class="balance-label">Total Ecash Balance</div>
      <div class="balance-value tabular">
        <span class="balance-symbol">{SCRUPLE_SYMBOL}</span>
        {overview ? overview.total_balance_xsl : '—'}
        <span class="balance-unit">XSL</span>
      </div>
      <div class="text-xs muted mono tabular balance-meta">
        {#if overview}
          {overview.total_balance_grains.toLocaleString()} grains
        {:else}
          Loading…
        {/if}
      </div>
    </div>

    <div class="card balance-card">
      <div class="balance-label">Active Mints</div>
      <div class="balance-value tabular">
        {#if overview}
          {enabledMintsCount}
          <span class="balance-unit">/ {overview.mints.length}</span>
        {:else}
          —
        {/if}
      </div>
      <div class="text-xs muted balance-meta">
        {#if primaryMint}
          Primary: <strong>{primaryMint.name}</strong>
        {:else if overview}
          No mint connected yet
        {:else}
          Loading…
        {/if}
      </div>
    </div>

    <div class="card balance-card">
      <div class="balance-label">Unspent Notes</div>
      <div class="balance-value tabular">
        {overview ? overview.total_unspent_notes : '—'}
        <span class="balance-unit">{overview?.total_unspent_notes === 1 ? 'note' : 'notes'}</span>
      </div>
      <div class="text-xs muted tabular balance-meta">
        {#if overview && maxSingleSendAcrossMints > 0}
          Max single send: {formatGrainsAsXsl(maxSingleSendAcrossMints)} XSL
        {:else if overview}
          Up to 4 notes per STARK swap
        {:else}
          Loading…
        {/if}
      </div>
    </div>

    <div class="card balance-card">
      <div class="balance-label">Checkout Status</div>
      <div class="balance-value" style="font-size: 18px; padding-top: 2px;">
        {#if overview}
          {#if overview.ecash_enabled && enabledMintsCount > 0}
            <span style="color: var(--success);">Ready (Instant)</span>
          {:else if !overview.ecash_enabled}
            <span class="muted">Disabled</span>
          {:else}
            <span style="color: var(--warning);">Add Mint</span>
          {/if}
        {:else}
          —
        {/if}
      </div>
      <div class="text-xs muted balance-meta">
        {#if overview}
          Default rail: <strong>{overview.default_payment_method === 'ecash' ? 'Ecash' : 'On-Chain'}</strong>
          · {overview.totp_enabled ? '2FA ready' : '2FA required to send'}
        {:else}
          Loading…
        {/if}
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
