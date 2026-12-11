<script lang="ts">
  import { formatDateTime, formatRelativeTime, truncateMiddle } from '../../lib/format';
  import { router } from '../../lib/router.svelte';
  import type { EcashTransactionResponse } from '../../lib/types';
  import CopyButton from '../CopyButton.svelte';
  import StatusBadge from '../StatusBadge.svelte';

  interface Props {
    transactions: EcashTransactionResponse[];
    loading: boolean;
    onrefresh: () => void;
  }

  let { transactions, loading, onrefresh }: Props = $props();

  let kindFilter = $state<string>('all');

  const filtered = $derived.by(() => {
    if (kindFilter === 'all') return transactions;
    return transactions.filter((tx) => tx.kind.toLowerCase() === kindFilter);
  });

  function kindBadge(kind: string): { label: string; cls: string; incoming: boolean | null } {
    switch (kind.toLowerCase()) {
      case 'checkout_receive':
      case 'checkout':
        return { label: 'Checkout', cls: 'badge-accent', incoming: true };
      case 'checkout_unapplied':
        return { label: 'Unapplied Checkout', cls: 'badge-warning', incoming: true };
      case 'admin_receive':
      case 'receive':
        return { label: 'Receive', cls: 'badge-success', incoming: true };
      case 'send_token':
      case 'send':
        return { label: 'Send', cls: 'badge-neutral', incoming: false };
      case 'melt':
        return { label: 'Melt', cls: 'badge-warning', incoming: false };
      case 'mint':
        return { label: 'Mint', cls: 'badge-info', incoming: true };
      case 'consolidate':
        return { label: 'Consolidate', cls: 'badge-neutral', incoming: null };
      case 'migrate':
        return { label: 'Migrate', cls: 'badge-info', incoming: null };
      default:
        return { label: kind, cls: 'badge-neutral', incoming: null };
    }
  }
</script>

<div class="card">
  <div class="card-header">
    <div>
      <h2 style="font-size: 15px;">Ecash Transaction History ({filtered.length})</h2>
      <p class="text-xs muted">Checkout settlements, bearer receives, token sends, L1 melts, mints, and maintenance swaps.</p>
    </div>
    <div class="row">
      <select
        class="select"
        style="width: auto; height: 30px; font-size: 12.5px;"
        bind:value={kindFilter}
        aria-label="Filter ecash transactions by kind"
      >
        <option value="all">All kinds</option>
        <option value="checkout_receive">Checkout</option>
        <option value="checkout_unapplied">Unapplied Checkout</option>
        <option value="admin_receive">Receive</option>
        <option value="send_token">Send</option>
        <option value="melt">Melt</option>
        <option value="mint">Mint</option>
        <option value="consolidate">Consolidate</option>
        <option value="migrate">Migrate</option>
      </select>
      <button type="button" class="btn btn-sm" disabled={loading} onclick={onrefresh}>
        {loading ? 'Refreshing…' : 'Refresh'}
      </button>
    </div>
  </div>

  {#if loading && transactions.length === 0}
    <div class="card-body row" style="justify-content: center; padding: 36px;">
      <span class="spinner"></span>
      <span class="muted text-sm">Loading ecash transactions…</span>
    </div>
  {:else if filtered.length === 0}
    <div class="empty-state">
      <h3>No ecash transactions yet</h3>
      <p class="text-sm">Instant checkout payments, bearer token receives, sends, and melts will appear here.</p>
    </div>
  {:else}
    <div class="table-wrap">
      <table class="data-table">
        <thead>
          <tr>
            <th>Kind</th>
            <th>Amount</th>
            <th>Fee</th>
            <th>Status</th>
            <th>Reference / Details</th>
            <th>Federation</th>
            <th>Time</th>
          </tr>
        </thead>
        <tbody>
          {#each filtered as tx (tx.id)}
            {@const meta = kindBadge(tx.kind)}
            <tr>
              <td>
                <span class={`badge ${meta.cls}`}>{meta.label}</span>
              </td>
              <td class="mono tabular" style="font-weight: 600;">
                {#if meta.incoming === true}
                  <span style="color: var(--success);">+{tx.net_xsl} XSL</span>
                {:else if meta.incoming === false}
                  <span>−{tx.gross_xsl} XSL</span>
                {:else}
                  <span>{tx.net_xsl} XSL</span>
                {/if}
              </td>
              <td class="mono text-xs muted tabular">
                {tx.fee_grains > 0 ? `${tx.fee_grains} gr` : '0 gr'}
              </td>
              <td>
                <StatusBadge status={tx.status} />
              </td>
              <td class="text-xs">
                <div class="stack" style="gap: 3px;">
                  {#if tx.invoice_id}
                    <div>
                      <span class="muted">Invoice:</span>
                      <a
                        href={`/admin/invoices/${tx.invoice_id}`}
                        class="mono"
                        onclick={(e) => {
                          e.preventDefault();
                          if (tx.invoice_id) {
                            router.navigate(`/admin/invoices/${tx.invoice_id}`);
                          }
                        }}
                      >
                        {tx.invoice_id}
                      </a>
                    </div>
                  {/if}
                  {#if tx.l1_txid}
                    <div class="row" style="gap: 6px;">
                      <span class="mono muted" title={tx.l1_txid}>
                        TXID: {truncateMiddle(tx.l1_txid, 10, 8)}
                      </span>
                      <CopyButton text={tx.l1_txid} label="Copy" size="xs" />
                    </div>
                  {/if}
                  {#if tx.destination}
                    <div class="mono muted" title={tx.destination}>
                      To: {truncateMiddle(tx.destination, 12, 8)}
                    </div>
                  {/if}
                  {#if tx.memo}
                    <div class="muted">{tx.memo}</div>
                  {/if}
                  {#if !tx.invoice_id && !tx.l1_txid && !tx.destination && !tx.memo}
                    <span class="mono muted" title={tx.request_id ?? tx.quote_id ?? tx.id}>
                      {truncateMiddle(tx.request_id ?? tx.quote_id ?? tx.id, 10, 8)}
                    </span>
                  {/if}
                </div>
              </td>
              <td class="mono text-xs muted" title={tx.federation_id}>
                {truncateMiddle(tx.federation_id, 8, 6)}
              </td>
              <td class="text-xs muted tabular" style="white-space: nowrap;" title={formatDateTime(tx.created_at)}>
                {formatRelativeTime(tx.created_at)}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</div>
