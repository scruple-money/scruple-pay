<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatRelativeTime, SCRUPLE_SYMBOL } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import type { NodeStatus, StoreStats } from '../lib/types';
  import StatusBadge from '../components/StatusBadge.svelte';

  let stats = $state<StoreStats | null>(null);
  let nodeStatus = $state<NodeStatus | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

  const store = $derived(auth.activeStore);
  const storeId = $derived(auth.activeStore?.id ?? null);

  async function loadData(storeId: string) {
    loading = true;
    error = null;
    try {
      const [s, n] = await Promise.all([
        api.getStoreStats(storeId),
        api.getNodeStatus().catch(() => null),
      ]);
      stats = s;
      nodeStatus = n;
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to load store overview.';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    const id = storeId;
    if (id) {
      void loadData(id);
    } else {
      stats = null;
      loading = false;
    }
  });

  const syncPct = $derived.by(() => {
    if (!nodeStatus || !nodeStatus.connected) return 0;
    if (nodeStatus.synced) return 100;
    if (nodeStatus.header_height <= 0) return 0;
    return Math.min(99, Math.round((nodeStatus.height / nodeStatus.header_height) * 100));
  });
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">{store ? store.name : 'Overview'}</h1>
      <p class="page-subtitle">Real-time Scruple payment metrics, wallet health, and node sync status.</p>
    </div>
    {#if store}
      <div class="row">
        <button type="button" class="btn" onclick={() => loadData(store.id)} disabled={loading}>
          Refresh
        </button>
        <button type="button" class="btn btn-primary" onclick={() => router.navigate('/admin/invoices?create=1')}>
          + Create Invoice
        </button>
      </div>
    {/if}
  </div>

  {#if !store}
    <div class="card card-body empty-state">
      <h3>No store selected</h3>
      <p class="text-sm">Create a store from the sidebar to start accepting Scruple payments.</p>
    </div>
  {:else if error}
    <div class="alert alert-danger">{error}</div>
  {:else if loading && !stats}
    <div class="card card-body row" style="justify-content: center; padding: 48px;">
      <span class="spinner"></span>
      <span class="muted">Loading store metrics…</span>
    </div>
  {:else if stats}
    <!-- Low Address Pool Warning Banner -->
    {#if stats.pool.wallet_mode === 'address_pool' && (stats.pool.low_pool_warning || stats.pool.available_addresses === 0)}
      <div class="alert" class:alert-danger={stats.pool.available_addresses === 0} class:alert-warning={stats.pool.available_addresses > 0}>
        <div class="spacer">
          <strong>
            {stats.pool.available_addresses === 0
              ? 'Watch-only address pool is empty — new invoices cannot be created'
              : `Address pool running low (${stats.pool.available_addresses} remaining, threshold ${stats.pool.low_pool_threshold})`}
          </strong>
          <p class="text-xs" style="margin-top: 2px;">
            Generate fresh receiving addresses on your offline Scruple wallet and import them into this store.
          </p>
        </div>
        <button type="button" class="btn btn-sm" onclick={() => router.navigate('/admin/wallet')}>
          Import Addresses
        </button>
      </div>
    {/if}

    <!-- Static address not configured warning -->
    {#if stats.pool.wallet_mode === 'static_address' && !store.static_address}
      <div class="alert alert-warning">
        <div class="spacer">
          <strong>Static cold address is not configured</strong>
          <p class="text-xs" style="margin-top: 2px;">
            Set a watch-only v1 or v2 multisig Scruple address before creating invoices.
          </p>
        </div>
        <button type="button" class="btn btn-sm" onclick={() => router.navigate('/admin/wallet')}>
          Configure Wallet
        </button>
      </div>
    {/if}

    <!-- Key Metrics Grid -->
    <div class="metrics-grid">
      <div class="card metric-card">
        <div class="metric-label">Total Settled</div>
        <div class="metric-value tabular">
          <span class="metric-symbol">{SCRUPLE_SYMBOL}</span>
          {stats.total_settled_xsl}
          <span class="metric-unit">XSL</span>
        </div>
        <div class="metric-meta text-xs muted tabular">
          {stats.counts.settled} settled {stats.counts.settled === 1 ? 'invoice' : 'invoices'}
        </div>
      </div>

      <div class="card metric-card">
        <div class="metric-label">Active Invoices</div>
        <div class="metric-value tabular">
          {stats.counts.new + stats.counts.processing}
        </div>
        <div class="metric-meta text-xs muted tabular">
          {stats.counts.processing} confirming · {stats.counts.new} awaiting payment
        </div>
      </div>

      <div class="card metric-card">
        <div class="metric-label">Store Wallet</div>
        {#if stats.pool.wallet_mode === 'address_pool'}
          <div class="metric-value tabular" class:text-warn={stats.pool.low_pool_warning}>
            {stats.pool.available_addresses}
            <span class="metric-unit">ready</span>
          </div>
          <div class="metric-meta text-xs muted tabular">
            Watch-only pool · {stats.pool.assigned_addresses} assigned
          </div>
        {:else if stats.pool.wallet_mode === 'hot_wallet'}
          <div class="metric-value" style="font-size: 20px;">Hot Wallet</div>
          <div class="metric-meta text-xs muted">
            HD auto-derivation · 2FA sends
          </div>
        {:else}
          <div class="metric-value" style="font-size: 20px;">Static Cold</div>
          <div class="metric-meta text-xs muted">
            {store.static_addr_version === 2 ? 'v2 Multisig Vault' : 'v1 Single-Sig'}
          </div>
        {/if}
      </div>

      <div class="card metric-card">
        <div class="row" style="justify-content: space-between; margin-bottom: 6px;">
          <div class="metric-label" style="margin: 0;">Scruple Node</div>
          {#if nodeStatus}
            <StatusBadge
              status={nodeStatus.connected ? (nodeStatus.synced ? 'synced' : 'syncing') : 'offline'}
              label={nodeStatus.connected ? (nodeStatus.synced ? 'Synced' : `${syncPct}%`) : 'Offline'}
            />
          {:else}
            <StatusBadge status="offline" label="Unknown" />
          {/if}
        </div>
        <div class="metric-value tabular">
          {#if nodeStatus?.connected}
            {nodeStatus.height.toLocaleString()}
          {:else}
            —
          {/if}
        </div>
        <div class="metric-meta text-xs muted tabular">
          {#if nodeStatus?.connected}
            {nodeStatus.network} · {nodeStatus.connected_peers} peers · {nodeStatus.mempool_len} mempool
          {:else}
            {nodeStatus?.last_error ?? 'Node unreachable'}
          {/if}
        </div>
      </div>
    </div>

    <!-- Webhook Alert if any failures in 24h -->
    {#if stats.webhooks.failed_deliveries_24h > 0 || stats.webhooks.dead_deliveries_24h > 0}
      <div class="alert alert-warning">
        <div class="spacer">
          <strong>Webhook delivery issues in the last 24h:</strong>
          {stats.webhooks.failed_deliveries_24h} retrying, {stats.webhooks.dead_deliveries_24h} dead.
        </div>
        <button type="button" class="btn btn-sm" onclick={() => router.navigate('/admin/webhooks')}>
          Inspect Deliveries
        </button>
      </div>
    {/if}

    <!-- Recent Invoices Table -->
    <div class="card">
      <div class="card-header">
        <div>
          <h2 style="font-size: 15px;">Recent Invoices</h2>
          <p class="text-xs muted">Latest payment requests for {store.name}</p>
        </div>
        <button type="button" class="btn btn-sm" onclick={() => router.navigate('/admin/invoices')}>
          View All ({stats.counts.total})
        </button>
      </div>

      {#if stats.recent_invoices.length === 0}
        <div class="empty-state">
          <h3>No invoices yet</h3>
          <p class="text-sm" style="margin-bottom: 14px;">
            Create your first invoice or integrate via the REST API or MCP endpoint.
          </p>
          <button type="button" class="btn btn-primary btn-sm" onclick={() => router.navigate('/admin/invoices?create=1')}>
            Create Invoice
          </button>
        </div>
      {:else}
        <div class="table-wrap">
          <table class="data-table">
            <thead>
              <tr>
                <th>Invoice</th>
                <th>Order / Description</th>
                <th>Amount</th>
                <th>Status</th>
                <th>Created</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {#each stats.recent_invoices as inv (inv.id)}
                <tr
                  class="clickable"
                  onclick={() => router.navigate(`/admin/invoices/${inv.id}`)}
                >
                  <td class="mono text-xs">{inv.id}</td>
                  <td>
                    <div style="font-weight: 500;">{inv.order_id || '—'}</div>
                    {#if inv.description}
                      <div class="text-xs muted">{inv.description}</div>
                    {/if}
                  </td>
                  <td class="mono tabular" style="font-weight: 600;">
                    {inv.amount_xsl} XSL
                  </td>
                  <td>
                    <StatusBadge status={inv.status} />
                  </td>
                  <td class="text-xs muted">{formatRelativeTime(inv.created_at)}</td>
                  <td style="text-align: right;">
                    <a
                      href={`/i/${inv.id}`}
                      target="_blank"
                      rel="noreferrer"
                      class="btn btn-ghost btn-xs"
                      onclick={(e) => e.stopPropagation()}
                    >
                      Checkout ↗
                    </a>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>
  {/if}
</div>

<style>
  .metrics-grid {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 14px;
  }

  @media (max-width: 1024px) {
    .metrics-grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }

  @media (max-width: 560px) {
    .metrics-grid {
      grid-template-columns: 1fr;
    }
  }

  .metric-card {
    padding: 18px 20px;
  }

  .metric-label {
    font-size: 12px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--muted);
    margin-bottom: 6px;
  }

  .metric-value {
    font-size: 24px;
    font-weight: 700;
    letter-spacing: -0.02em;
    color: var(--text);
    line-height: 1.2;
  }

  .metric-symbol {
    color: var(--accent);
    margin-right: 2px;
  }

  .metric-unit {
    font-size: 13px;
    font-weight: 600;
    color: var(--muted);
    margin-left: 3px;
  }

  .metric-meta {
    margin-top: 6px;
  }

  .text-warn {
    color: var(--warning);
  }
</style>
