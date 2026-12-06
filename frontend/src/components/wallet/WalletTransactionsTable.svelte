<script lang="ts">
  import { formatUnixTimestamp, truncateMiddle } from '../../lib/format';
  import type { WalletTransaction } from '../../lib/types';
  import CopyButton from '../CopyButton.svelte';
  import StatusBadge from '../StatusBadge.svelte';

  interface Props {
    transactions: WalletTransaction[];
    loading: boolean;
    onrefresh: () => void;
  }

  let { transactions, loading, onrefresh }: Props = $props();

  let dirFilter = $state<'all' | 'incoming' | 'outgoing'>('all');

  function isOutgoing(tx: WalletTransaction): boolean {
    const d = tx.direction.toLowerCase();
    return d === 'out' || d === 'outgoing' || d === 'send' || d === 'sent' || tx.amount_grains < 0;
  }

  const filtered = $derived.by(() => {
    if (dirFilter === 'all') return transactions;
    return transactions.filter((tx) =>
      dirFilter === 'outgoing' ? isOutgoing(tx) : !isOutgoing(tx)
    );
  });

  function formatSignedAmount(tx: WalletTransaction): string {
    const raw = tx.amount_xsl || '0';
    if (raw.startsWith('-') || raw.startsWith('+')) return raw;
    return isOutgoing(tx) ? `-${raw}` : `+${raw}`;
  }

  function statusTone(tx: WalletTransaction): string {
    const s = tx.status.toLowerCase();
    if (s === 'confirmed' || s === 'settled') return 'settled';
    if (s === 'broadcast' || s === 'pending' || s === 'unconfirmed') return 'pending';
    if (s === 'failed' || s === 'dropped') return 'failed';
    return tx.confirmations > 0 ? 'settled' : 'pending';
  }
</script>

<div class="card">
  <div class="card-header">
    <div>
      <h2 style="font-size: 15px;">Transaction History ({filtered.length})</h2>
      <p class="text-xs muted">Incoming deposits and outgoing hot-wallet transfers.</p>
    </div>
    <div class="row">
      <select
        class="select"
        style="width: auto; height: 30px; font-size: 12.5px;"
        bind:value={dirFilter}
        aria-label="Filter transactions by direction"
      >
        <option value="all">All directions</option>
        <option value="incoming">Incoming</option>
        <option value="outgoing">Outgoing</option>
      </select>
      <button type="button" class="btn btn-sm" disabled={loading} onclick={onrefresh}>
        {loading ? 'Refreshing…' : 'Refresh'}
      </button>
    </div>
  </div>

  {#if loading && transactions.length === 0}
    <div class="card-body row" style="justify-content: center; padding: 36px;">
      <span class="spinner"></span>
      <span class="muted text-sm">Loading transaction history…</span>
    </div>
  {:else if filtered.length === 0}
    <div class="empty-state">
      <h3>No transactions yet</h3>
      <p class="text-sm">Incoming payments and outgoing sends will appear here automatically.</p>
    </div>
  {:else}
    <div class="table-wrap">
      <table class="data-table">
        <thead>
          <tr>
            <th>Direction</th>
            <th>Amount</th>
            <th>Fee</th>
            <th>Confirmations</th>
            <th>TXID</th>
            <th>Details</th>
            <th>Time</th>
          </tr>
        </thead>
        <tbody>
          {#each filtered as tx (`${tx.txid}-${tx.direction}`)}
            {@const outgoing = isOutgoing(tx)}
            <tr>
              <td>
                <div class="row" style="gap: 6px;">
                  {#if tx.coinbase}
                    <span class="badge badge-info">Coinbase</span>
                  {:else if outgoing}
                    <span class="badge badge-neutral">↑ Outgoing</span>
                  {:else}
                    <span class="badge badge-success">↓ Incoming</span>
                  {/if}
                </div>
              </td>
              <td class="mono tabular" style="font-weight: 600;">
                <span style={outgoing ? 'color: var(--text);' : 'color: var(--success);'}>
                  {formatSignedAmount(tx)} XSL
                </span>
              </td>
              <td class="mono text-xs muted tabular">
                {tx.fee_grains > 0 ? `${tx.fee_xsl} XSL` : '—'}
              </td>
              <td>
                <div class="row" style="gap: 6px;">
                  <StatusBadge
                    status={statusTone(tx)}
                    label={tx.confirmations > 0 ? `${tx.confirmations} conf` : tx.status || 'Pending'}
                  />
                  {#if tx.block_height !== null}
                    <span class="text-xs muted mono tabular">#{tx.block_height}</span>
                  {/if}
                </div>
              </td>
              <td>
                <div class="row" style="gap: 6px;">
                  <span class="mono text-xs" title={tx.txid}>{truncateMiddle(tx.txid, 10, 8)}</span>
                  <CopyButton text={tx.txid} label="Copy" size="xs" />
                </div>
              </td>
              <td class="text-xs muted">
                {#if tx.recipient_address}
                  <div class="mono" title={tx.recipient_address}>
                    To: {truncateMiddle(tx.recipient_address, 10, 8)}
                  </div>
                {/if}
                {#if tx.note}
                  <div>{tx.note}</div>
                {/if}
                {#if !tx.recipient_address && !tx.note}
                  —
                {/if}
              </td>
              <td class="text-xs muted tabular" style="white-space: nowrap;">
                {formatUnixTimestamp(tx.timestamp)}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</div>
