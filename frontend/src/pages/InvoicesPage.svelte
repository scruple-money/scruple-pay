<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import {
    DUST_FLOOR_GRAINS,
    formatDateTime,
    formatRelativeTime,
    parseXslToGrains,
    truncateMiddle,
  } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import type { Invoice, InvoiceStatus } from '../lib/types';
  import Modal from '../components/Modal.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';

  let invoices = $state<Invoice[]>([]);
  let total = $state(0);
  let limit = $state(25);
  let offset = $state(0);
  let loading = $state(true);
  let error = $state<string | null>(null);

  let statusFilter = $state<InvoiceStatus | ''>('');
  let searchOrderId = $state('');

  // Create invoice modal
  let createOpen = $state(false);
  let amountXsl = $state('');
  let orderId = $state('');
  let description = $state('');
  let expirySecs = $state('');
  let redirectUrl = $state('');
  let creating = $state(false);
  let createError = $state<string | null>(null);

  const store = $derived(auth.activeStore);
  const storeId = $derived(auth.activeStore?.id ?? null);

  const statuses: Array<{ value: InvoiceStatus | ''; label: string }> = [
    { value: '', label: 'All' },
    { value: 'new', label: 'New' },
    { value: 'processing', label: 'Processing' },
    { value: 'settled', label: 'Settled' },
    { value: 'expired', label: 'Expired' },
    { value: 'invalid', label: 'Invalid' },
  ];

  async function fetchInvoices(id: string) {
    loading = true;
    error = null;
    try {
      const res = await api.listInvoices(id, {
        status: statusFilter,
        order_id: searchOrderId.trim() || undefined,
        limit,
        offset,
      });
      invoices = res.items;
      total = res.total;
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to load invoices.';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    const id = storeId;
    const _status = statusFilter;
    const _offset = offset;
    if (id) {
      void _status;
      void _offset;
      void fetchInvoices(id);
    }
  });

  $effect(() => {
    const params = new URLSearchParams(router.search);
    if (params.get('create') === '1') {
      openCreate();
      router.navigate('/admin/invoices', { replace: true });
    }
  });

  function openCreate() {
    amountXsl = '';
    orderId = '';
    description = '';
    expirySecs = store ? String(store.default_expiry_secs) : '900';
    redirectUrl = '';
    createError = null;
    createOpen = true;
  }

  async function handleCreate(e: SubmitEvent) {
    e.preventDefault();
    if (!store) return;
    createError = null;

    const parsed = parseXslToGrains(amountXsl);
    if (!parsed.ok) {
      createError = parsed.error;
      return;
    }
    if (parsed.grains < DUST_FLOOR_GRAINS) {
      createError = 'Amount must be at least 0.00005 XSL (5,000 grains dust floor).';
      return;
    }

    const parsedExpiry = expirySecs.trim() ? Number(expirySecs.trim()) : undefined;
    if (parsedExpiry !== undefined && (!Number.isInteger(parsedExpiry) || parsedExpiry < 60 || parsedExpiry > 86400)) {
      createError = 'Expiry must be between 60 and 86,400 seconds.';
      return;
    }

    creating = true;
    try {
      const created = await api.createInvoice(store.id, {
        amount_xsl: parsed.normalized,
        order_id: orderId.trim() || undefined,
        description: description.trim() || undefined,
        expiry_secs: parsedExpiry,
        redirect_url: redirectUrl.trim() || undefined,
      });
      createOpen = false;
      toast.success(`Invoice ${created.id} created.`);
      void auth.refreshStores(store.id);
      router.navigate(`/admin/invoices/${created.id}`);
    } catch (err) {
      createError = err instanceof ApiError ? err.message : 'Failed to create invoice.';
    } finally {
      creating = false;
    }
  }

  function handleSearchSubmit(e: SubmitEvent) {
    e.preventDefault();
    offset = 0;
    if (storeId) {
      void fetchInvoices(storeId);
    }
  }
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">Invoices</h1>
      <p class="page-subtitle">Create payment requests and inspect live settlement status.</p>
    </div>
    {#if store}
      <button type="button" class="btn btn-primary" onclick={openCreate}>
        + Create Invoice
      </button>
    {/if}
  </div>

  {#if !store}
    <div class="card card-body empty-state">
      <h3>No store selected</h3>
    </div>
  {:else}
    <!-- Filters -->
    <div class="card card-body filter-bar">
      <div class="status-pills" role="tablist" aria-label="Filter by status">
        {#each statuses as st (st.value)}
          <button
            type="button"
            class="pill-btn"
            class:pill-btn-active={statusFilter === st.value}
            onclick={() => {
              statusFilter = st.value;
              offset = 0;
            }}
          >
            {st.label}
          </button>
        {/each}
      </div>

      <form class="row search-form" onsubmit={handleSearchSubmit}>
        <input
          type="search"
          class="input"
          bind:value={searchOrderId}
          placeholder="Filter by Order ID…"
          aria-label="Filter by Order ID"
        />
        <button type="submit" class="btn btn-sm">Search</button>
      </form>
    </div>

    {#if error}
      <div class="alert alert-danger">{error}</div>
    {/if}

    <div class="card">
      {#if loading && invoices.length === 0}
        <div class="card-body row" style="justify-content: center; padding: 48px;">
          <span class="spinner"></span>
          <span class="muted">Loading invoices…</span>
        </div>
      {:else if invoices.length === 0}
        <div class="empty-state">
          <h3>No matching invoices</h3>
          <p class="text-sm" style="margin-bottom: 14px;">
            {statusFilter || searchOrderId ? 'Try clearing your filters.' : 'Create an invoice to generate a hosted checkout page.'}
          </p>
          {#if !statusFilter && !searchOrderId}
            <button type="button" class="btn btn-primary btn-sm" onclick={openCreate}>
              Create Invoice
            </button>
          {/if}
        </div>
      {:else}
        <div class="table-wrap">
          <table class="data-table">
            <thead>
              <tr>
                <th>Invoice ID</th>
                <th>Order / Description</th>
                <th>Amount</th>
                <th>Received</th>
                <th>Address</th>
                <th>Status</th>
                <th>Created</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {#each invoices as inv (inv.id)}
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
                  <td class="mono tabular" style="font-weight: 600;">{inv.amount_xsl} XSL</td>
                  <td class="mono tabular text-xs muted">{inv.received_xsl} XSL</td>
                  <td class="mono text-xs muted" title={inv.payment_address}>
                    {truncateMiddle(inv.payment_address, 10, 6)}
                  </td>
                  <td>
                    <div class="row" style="gap: 5px;">
                      <StatusBadge status={inv.status} />
                      {#if inv.double_spend_detected}
                        <span class="badge badge-danger">DS</span>
                      {/if}
                    </div>
                  </td>
                  <td class="text-xs muted" title={formatDateTime(inv.created_at)}>
                    {formatRelativeTime(inv.created_at)}
                  </td>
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

        <!-- Pagination -->
        {#if total > limit}
          <div class="pagination-bar">
            <span class="text-xs muted tabular">
              Showing {offset + 1}–{Math.min(offset + invoices.length, total)} of {total}
            </span>
            <div class="row" style="gap: 6px;">
              <button
                type="button"
                class="btn btn-sm"
                disabled={offset === 0}
                onclick={() => { offset = Math.max(0, offset - limit); }}
              >
                Previous
              </button>
              <button
                type="button"
                class="btn btn-sm"
                disabled={offset + limit >= total}
                onclick={() => { offset = offset + limit; }}
              >
                Next
              </button>
            </div>
          </div>
        {/if}
      {/if}
    </div>
  {/if}
</div>

<Modal
  open={createOpen}
  title="Create Scruple Invoice"
  subtitle={store ? `Store: ${store.name}` : undefined}
  onclose={() => { createOpen = false; }}
>
  <form class="stack" onsubmit={handleCreate}>
    {#if createError}
      <div class="alert alert-danger">{createError}</div>
    {/if}

    <div class="field">
      <label for="inv-amount">Amount (XSL)</label>
      <input
        id="inv-amount"
        class="input mono"
        type="text"
        inputmode="decimal"
        bind:value={amountXsl}
        placeholder="2.5"
        required
      />
      <span class="field-hint">Up to 8 decimal places. Minimum 0.00005 XSL (5,000 grains).</span>
    </div>

    <div class="form-grid">
      <div class="field">
        <label for="inv-order">Order ID <span class="muted">(optional)</span></label>
        <input id="inv-order" class="input mono" type="text" bind:value={orderId} placeholder="ORD-1042" />
      </div>

      <div class="field">
        <label for="inv-expiry">Expiry (seconds)</label>
        <input
          id="inv-expiry"
          class="input mono"
          type="number"
          min="60"
          max="86400"
          bind:value={expirySecs}
        />
      </div>
    </div>

    <div class="field">
      <label for="inv-desc">Description <span class="muted">(optional)</span></label>
      <input
        id="inv-desc"
        class="input"
        type="text"
        bind:value={description}
        placeholder="Mechanical Keyboard"
      />
    </div>

    <div class="field">
      <label for="inv-redirect">Redirect URL <span class="muted">(optional)</span></label>
      <input
        id="inv-redirect"
        class="input"
        type="url"
        bind:value={redirectUrl}
        placeholder="https://shop.example.com/orders/1042/thanks"
      />
      <span class="field-hint">Overrides store default redirect URL when payment settles.</span>
    </div>

    <div class="row" style="justify-content: flex-end; margin-top: 6px;">
      <button type="button" class="btn" onclick={() => { createOpen = false; }}>
        Cancel
      </button>
      <button type="submit" class="btn btn-primary" disabled={creating}>
        {creating ? 'Creating…' : 'Create Invoice'}
      </button>
    </div>
  </form>
</Modal>

<style>
  .filter-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 12px 16px;
  }

  .status-pills {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }

  .pill-btn {
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text-secondary);
    border-radius: 999px;
    padding: 5px 12px;
    font-size: 12.5px;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.12s ease;
  }

  .pill-btn:hover {
    background: var(--surface-subtle);
    color: var(--text);
  }

  .pill-btn-active {
    background: var(--accent);
    border-color: var(--accent);
    color: #ffffff;
  }

  .pill-btn-active:hover {
    background: var(--accent-hover);
    color: #ffffff;
  }

  .search-form {
    min-width: 240px;
  }

  .pagination-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 16px;
    border-top: 1px solid var(--border);
  }
</style>
