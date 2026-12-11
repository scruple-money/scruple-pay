<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatRelativeTime, invoiceMethodBadge, SCRUPLE_SYMBOL } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import type { NodeStatus, StoreStats } from '../lib/types';
  import StatusBadge from '../components/StatusBadge.svelte';

  let stats = $state<StoreStats | null>(null);
  let nodeStatus = $state<NodeStatus | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

  const store = $derived(auth.activeStore);
  const storeId = $derived(auth.activeStore?.id ?? null);

  let loadSeq = 0;

  async function loadData(id: string) {
    const seq = ++loadSeq;
    loading = true;
    error = null;
    try {
      const [s, n] = await Promise.all([
        api.getStoreStats(id),
        api.getNodeStatus().catch(() => null),
      ]);
      if (seq !== loadSeq) return;
      stats = s;
      nodeStatus = n;
    } catch (err) {
      if (seq !== loadSeq) return;
      error = err instanceof ApiError ? err.message : 'Failed to load store overview.';
    } finally {
      if (seq === loadSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    const id = storeId;
    ++loadSeq;
    stats = null;
    error = null;
    if (id) {
      void loadData(id);
    } else {
      loading = false;
    }
  });

  const syncPct = $derived.by(() => {
    if (!nodeStatus || !nodeStatus.connected) return 0;
    if (nodeStatus.synced) return 100;
    if (nodeStatus.header_height <= 0) return 0;
    return Math.min(99, Math.round((nodeStatus.height / nodeStatus.header_height) * 100));
  });

  const ecashActiveReady = $derived(Boolean(store?.ecash_enabled && stats?.ecash_ready));

  const onchainReady = $derived.by(() => {
    if (!store || !stats || !store.onchain_enabled) return false;
    if (stats.pool.wallet_mode === 'address_pool') return stats.pool.available_addresses > 0;
    if (stats.pool.wallet_mode === 'static_address') return Boolean(store.static_address);
    return true;
  });
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">{store ? store.name : 'Overview'}</h1>
      <p class="page-subtitle">Real-time Ecash &amp; on-chain payment metrics, mint health, and Scruple node status.</p>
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
    <!-- No Payment Rail Ready Banner -->
    {#if !ecashActiveReady && !onchainReady}
      <div class="alert alert-danger">
        <div class="spacer">
          <strong>No payment rail configured — connect an Ecash Mint or On-Chain Wallet</strong>
          <p class="text-xs" style="margin-top: 2px;">
            Connect a <span class="mono">scruple-mint</span> federation (recommended for instant checkout) or import watch-only Scruple addresses before creating invoices.
          </p>
        </div>
        <button type="button" class="btn btn-primary btn-sm" onclick={() => router.navigate('/admin/wallet')}>
          Connect Ecash Mint
        </button>
      </div>
    {:else if store.ecash_enabled && !stats.ecash_ready}
      <div class="alert alert-info">
        <div class="spacer">
          <strong>Connect an Ecash Mint to enable instant default checkouts</strong>
          <p class="text-xs" style="margin-top: 2px;">
            Ecash is enabled on this store, but no mint federation is connected yet. Invoices currently fall back to On-Chain XSL.
          </p>
        </div>
        <button type="button" class="btn btn-sm" onclick={() => router.navigate('/admin/wallet')}>
          Connect Mint
        </button>
      </div>
    {/if}

    <!-- On-Chain Address Pool Notice (softened when ecash is ready!) -->
    {#if store.onchain_enabled && stats.pool.wallet_mode === 'address_pool' && (stats.pool.low_pool_warning || stats.pool.available_addresses === 0) && (ecashActiveReady || stats.pool.available_addresses > 0)}
      <div class="alert" class:alert-info={ecashActiveReady && stats.pool.available_addresses === 0} class:alert-warning={!ecashActiveReady || stats.pool.available_addresses > 0}>
        <div class="spacer">
          <strong>
            {#if stats.pool.available_addresses === 0 && ecashActiveReady}
              On-chain address pool is empty (Ecash invoices remain active)
            {:else if stats.pool.available_addresses === 0}
              Watch-only address pool is empty
            {:else}
              On-chain address pool running low ({stats.pool.available_addresses} remaining, threshold {stats.pool.low_pool_threshold})
            {/if}
          </strong>
          <p class="text-xs" style="margin-top: 2px;">
            {#if ecashActiveReady && stats.pool.available_addresses === 0}
              Customers can still pay instantly via Ecash. Import watch-only Scruple addresses to also offer the On-Chain XSL rail on new invoices.
            {:else}
              Generate fresh receiving addresses on your offline Scruple wallet and import them into the On-Chain Wallet tab.
            {/if}
          </p>
        </div>
        <button type="button" class="btn btn-sm" onclick={() => router.navigate('/admin/wallet?tab=onchain')}>
          Import Addresses
        </button>
      </div>
    {/if}

    <!-- Static address not configured notice (softened when ecash is ready) -->
    {#if store.onchain_enabled && stats.pool.wallet_mode === 'static_address' && !store.static_address && ecashActiveReady}
      <div class="alert alert-info">
        <div class="spacer">
          <strong>Static cold address is not configured (Ecash invoices remain active)</strong>
          <p class="text-xs" style="margin-top: 2px;">
            Set a watch-only v1 or v2 multisig Scruple address in On-Chain Wallet to also accept on-chain payments.
          </p>
        </div>
        <button type="button" class="btn btn-sm" onclick={() => router.navigate('/admin/wallet?tab=onchain')}>
          Configure On-Chain
        </button>
      </div>
    {/if}

    <!-- Key Metrics Grid -->
    <div class="metrics-grid">
      <!-- Ecash Wallet Balance (Featured) -->
      <div class="card metric-card metric-card-accent">
        <div class="row" style="justify-content: space-between; margin-bottom: 6px;">
          <div class="metric-label" style="margin: 0;">Ecash Balance</div>
          {#if stats.ecash_ready}
            <StatusBadge status="active" label={`${stats.ecash_mint_count} ${stats.ecash_mint_count === 1 ? 'mint' : 'mints'}`} />
          {:else}
            <StatusBadge status="pending" label="No mint" />
          {/if}
        </div>
        <div class="metric-value tabular">
          <span class="metric-symbol">{SCRUPLE_SYMBOL}</span>
          {stats.ecash_balance_xsl}
          <span class="metric-unit">XSL</span>
        </div>
        <div class="metric-meta text-xs muted row" style="justify-content: space-between;">
          <span>{store.default_payment_method === 'ecash' ? 'Default rail · Instant' : 'Secondary rail · Instant'}</span>
          <a
            href="/admin/wallet"
            onclick={(e) => {
              e.preventDefault();
              router.navigate('/admin/wallet');
            }}
          >
            Manage →
          </a>
        </div>
      </div>

      <!-- Total Settled (with Ecash vs On-Chain breakdown) -->
      <div class="card metric-card">
        <div class="metric-label">Total Settled</div>
        <div class="metric-value tabular">
          <span class="metric-symbol">{SCRUPLE_SYMBOL}</span>
          {stats.total_settled_xsl}
          <span class="metric-unit">XSL</span>
        </div>
        <div class="metric-meta text-xs muted tabular">
          Ecash: <strong>{stats.settled_ecash_xsl}</strong> ({stats.settled_ecash_count}) · L1: <strong>{stats.settled_onchain_xsl}</strong> ({stats.settled_onchain_count})
        </div>
      </div>

      <!-- Active Invoices -->
      <div class="card metric-card">
        <div class="metric-label">Active Invoices</div>
        <div class="metric-value tabular">
          {stats.counts.new + stats.counts.processing}
        </div>
        <div class="metric-meta text-xs muted tabular">
          {stats.counts.processing} confirming · {stats.counts.new} awaiting · {stats.counts.settled} settled
        </div>
      </div>

      <!-- On-Chain Wallet & Node -->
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
          {#if stats.pool.wallet_mode === 'address_pool'}
            L1 pool: {stats.pool.available_addresses} free
          {:else if stats.pool.wallet_mode === 'hot_wallet'}
            L1: Hot Wallet
          {:else}
            L1: Static Cold
          {/if}
          {#if nodeStatus?.connected}
            · {nodeStatus.connected_peers} peers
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
                <th>Method</th>
                <th>Status</th>
                <th>Created</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {#each stats.recent_invoices as inv (inv.id)}
                {@const mBadge = invoiceMethodBadge(inv)}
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
                    <span class={`badge ${mBadge.cls}`}>{mBadge.label}</span>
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

  .metric-card-accent {
    border-color: var(--accent-border);
    background: linear-gradient(180deg, var(--accent-soft) 0%, var(--surface) 48%);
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
</style>
