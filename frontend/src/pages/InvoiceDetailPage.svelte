<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatDateTime, safeHttpUrl, SCRUPLE_SYMBOL, truncateMiddle } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import type { Invoice, PaymentMethod } from '../lib/types';
  import CopyButton from '../components/CopyButton.svelte';
  import Modal from '../components/Modal.svelte';
  import QrCode from '../components/QrCode.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';

  interface Props {
    invoiceId: string;
  }

  let { invoiceId }: Props = $props();

  let invoice = $state<Invoice | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let qrMode = $state<PaymentMethod>('ecash');
  let qrInitialized = $state(false);

  let invalidateOpen = $state(false);
  let invalidateReason = $state('');
  let invalidating = $state(false);

  const store = $derived(auth.activeStore);
  const storeId = $derived(auth.activeStore?.id ?? null);
  const checkoutLink = $derived(
    typeof window !== 'undefined' ? `${window.location.origin}/i/${invoiceId}` : `/i/${invoiceId}`
  );
  const safeRedirect = $derived(safeHttpUrl(invoice?.redirect_url));
  const canInvalidate = $derived(
    invoice !== null && invoice.status !== 'settled' && invoice.status !== 'invalid'
  );
  const effectiveRequiredConfs = $derived(
    invoice ? Math.max(invoice.required_confirmations, invoice.double_spend_detected ? 1 : 0) : 0
  );

  const hasEcashQr = $derived(Boolean(invoice?.ecash?.enabled && invoice?.ecash?.payment_request_uri));
  const hasOnchainQr = $derived(Boolean(invoice?.payment_uri));
  const activeQrValue = $derived.by(() => {
    if (!invoice) return null;
    if (qrMode === 'ecash' && hasEcashQr && invoice.ecash) {
      return invoice.ecash.payment_request_uri;
    }
    if (hasOnchainQr && invoice.payment_uri) {
      return invoice.payment_uri;
    }
    if (hasEcashQr && invoice.ecash) {
      return invoice.ecash.payment_request_uri;
    }
    return null;
  });

  let loadSeq = 0;

  async function loadInvoice(sid: string, id: string) {
    const seq = ++loadSeq;
    loading = true;
    error = null;
    try {
      const data = await api.getInvoice(sid, id);
      if (seq !== loadSeq) return;
      invoice = data;
      if (!qrInitialized) {
        const ecashOk = Boolean(data.ecash?.enabled && data.ecash?.payment_request_uri);
        const onchainOk = Boolean(data.payment_uri);
        if (ecashOk && onchainOk) {
          qrMode = data.default_payment_method === 'onchain' ? 'onchain' : 'ecash';
        } else if (ecashOk) {
          qrMode = 'ecash';
        } else {
          qrMode = 'onchain';
        }
        qrInitialized = true;
      }
    } catch (err) {
      if (seq !== loadSeq) return;
      error = err instanceof ApiError ? err.message : 'Failed to load invoice.';
    } finally {
      if (seq === loadSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    const sid = storeId;
    const id = invoiceId;
    ++loadSeq;
    invoice = null;
    error = null;
    qrInitialized = false;
    invalidateOpen = false;
    invalidateReason = '';
    if (sid && id) {
      void loadInvoice(sid, id);
    } else {
      loading = false;
    }
  });

  async function handleInvalidate(e: SubmitEvent) {
    e.preventDefault();
    if (!store || !invoice) return;
    invalidating = true;
    try {
      invoice = await api.invalidateInvoice(store.id, invoice.id, invalidateReason.trim() || undefined);
      invalidateOpen = false;
      invalidateReason = '';
      toast.success('Invoice marked invalid.');
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to mark invoice invalid.');
    } finally {
      invalidating = false;
    }
  }
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <button
        type="button"
        class="btn btn-ghost btn-xs"
        style="margin-bottom: 6px; padding-left: 0;"
        onclick={() => router.navigate('/admin/invoices')}
      >
        ← Back to Invoices
      </button>
      <div class="row-wrap">
        <h1 class="page-title mono" style="font-size: 18px;">{invoiceId}</h1>
        {#if invoice}
          <StatusBadge status={invoice.status} />
          {#if invoice.paid_method === 'ecash'}
            <span class="badge badge-accent">Paid via Ecash (Instant)</span>
          {:else if invoice.paid_method === 'onchain'}
            <span class="badge badge-info">Paid On-Chain</span>
          {:else}
            {#if invoice.ecash_enabled}
              <span class="badge badge-accent">Ecash</span>
            {/if}
            {#if invoice.onchain_enabled}
              <span class="badge badge-info">On-Chain</span>
            {/if}
          {/if}
          {#if invoice.double_spend_detected}
            <span class="badge badge-danger">Double-Spend Detected</span>
          {/if}
        {/if}
      </div>
    </div>

    {#if invoice}
      <div class="row-wrap">
        <CopyButton text={checkoutLink} label="Copy Checkout URL" copiedLabel="Copied URL" />
        <a href={`/i/${invoice.id}`} target="_blank" rel="noreferrer" class="btn btn-primary btn-sm">
          Open Checkout ↗
        </a>
        {#if canInvalidate}
          <button
            type="button"
            class="btn btn-danger-outline btn-sm"
            onclick={() => {
              invalidateReason = '';
              invalidateOpen = true;
            }}
          >
            Mark Invalid
          </button>
        {/if}
      </div>
    {/if}
  </div>

  {#if loading}
    <div class="card card-body row" style="justify-content: center; padding: 48px;">
      <span class="spinner"></span>
      <span class="muted">Loading invoice…</span>
    </div>
  {:else if error || !invoice}
    <div class="alert alert-danger">{error ?? 'Invoice not found.'}</div>
  {:else}
    {#if invoice.double_spend_detected}
      <div class="alert alert-danger">
        <strong>Double-spend fraud proof detected on this invoice.</strong> Zero-confirmation settlement is blocked until on-chain confirmation.
      </div>
    {/if}

    <div class="detail-grid">
      <!-- Main Info -->
      <div class="card card-body stack">
        <div class="amount-summary">
          <div>
            <div class="text-xs muted" style="text-transform: uppercase; letter-spacing: 0.05em;">Requested</div>
            <div class="big-num tabular">{SCRUPLE_SYMBOL} {invoice.amount_xsl} <span class="text-sm muted">XSL</span></div>
            <div class="text-xs muted mono tabular">{invoice.amount_grains.toLocaleString()} grains</div>
          </div>
          <div>
            <div class="text-xs muted" style="text-transform: uppercase; letter-spacing: 0.05em;">Received</div>
            <div class="big-num tabular">{invoice.received_xsl} <span class="text-sm muted">XSL</span></div>
            <div class="text-xs muted mono tabular">
              {#if invoice.paid_method === 'ecash'}
                Settled via Ecash (Instant)
              {:else}
                Confirmed: {invoice.confirmed_xsl} XSL
              {/if}
            </div>
          </div>
        </div>

        <dl class="kv-list">
          <div class="kv-row">
            <dt>Order ID</dt>
            <dd class="mono">{invoice.order_id || '—'}</dd>
          </div>
          <div class="kv-row">
            <dt>Description</dt>
            <dd>{invoice.description || '—'}</dd>
          </div>
          <div class="kv-row">
            <dt>Payment Rails</dt>
            <dd class="row-wrap" style="gap: 6px;">
              {#if invoice.ecash_enabled}
                <span class="badge badge-accent">
                  Ecash{invoice.default_payment_method === 'ecash' ? ' (Default)' : ''}
                </span>
              {/if}
              {#if invoice.onchain_enabled}
                <span class="badge badge-info">
                  On-Chain{invoice.default_payment_method === 'onchain' ? ' (Default)' : ''}
                </span>
              {/if}
            </dd>
          </div>
          <div class="kv-row">
            <dt>Settlement</dt>
            <dd class="mono tabular">
              {#if invoice.paid_method === 'ecash'}
                Instant (Ecash STARK swap)
              {:else if !invoice.onchain_enabled}
                Ecash Instant (no on-chain confirmations)
              {:else if effectiveRequiredConfs === 0}
                {invoice.confirmations ?? 0} <span class="muted">(0-conf instant)</span>
              {:else}
                {invoice.confirmations ?? 0} / {effectiveRequiredConfs}
                {#if invoice.double_spend_detected && invoice.required_confirmations === 0}
                  <span class="muted">(raised from 0 due to DS-proof)</span>
                {/if}
              {/if}
            </dd>
          </div>
          {#if invoice.status_reason}
            <div class="kv-row">
              <dt>Status Reason</dt>
              <dd class="mono">{invoice.status_reason}</dd>
            </div>
          {/if}

          {#if invoice.ecash && invoice.ecash.enabled}
            <div class="kv-row">
              <dt>Ecash Mints</dt>
              <dd class="stack" style="gap: 4px;">
                {#each invoice.ecash.accepted_mints as m (m.federation_id)}
                  <div class="text-xs">
                    <strong>{m.name}</strong>
                    <span class="mono muted" style="margin-left: 6px;" title={m.federation_id}>
                      ({truncateMiddle(m.federation_id, 10, 8)})
                    </span>
                  </div>
                {/each}
              </dd>
            </div>
            <div class="kv-row">
              <dt>Ecash Request URI</dt>
              <dd class="row-wrap" style="gap: 8px;">
                <span class="mono text-xs" style="word-break: break-all;">{invoice.ecash.payment_request_uri}</span>
                <CopyButton text={invoice.ecash.payment_request_uri} label="Copy" size="xs" />
              </dd>
            </div>
            {#if invoice.ecash.cli_command}
              <div class="kv-row">
                <dt>Ecash CLI Helper</dt>
                <dd class="row-wrap" style="gap: 8px;">
                  <span class="mono text-xs" style="word-break: break-all;">{invoice.ecash.cli_command}</span>
                  <CopyButton text={invoice.ecash.cli_command} label="Copy" size="xs" />
                </dd>
              </div>
            {/if}
          {/if}

          <div class="kv-row">
            <dt>On-Chain Address</dt>
            <dd class="row-wrap" style="gap: 8px;">
              {#if invoice.payment_address}
                <span class="mono text-xs" style="word-break: break-all;">{invoice.payment_address}</span>
                <CopyButton text={invoice.payment_address} label="Copy" size="xs" />
              {:else}
                <span class="muted text-xs">— (Ecash only)</span>
              {/if}
            </dd>
          </div>
          {#if invoice.payment_uri}
            <div class="kv-row">
              <dt>On-Chain URI</dt>
              <dd class="row-wrap" style="gap: 8px;">
                <span class="mono text-xs" style="word-break: break-all;">{invoice.payment_uri}</span>
                <CopyButton text={invoice.payment_uri} label="Copy" size="xs" />
              </dd>
            </div>
          {/if}
          <div class="kv-row">
            <dt>Redirect URL</dt>
            <dd>
              {#if safeRedirect}
                <a href={safeRedirect} target="_blank" rel="noreferrer" class="text-xs" style="word-break: break-all;">
                  {safeRedirect}
                </a>
              {:else}
                —
              {/if}
            </dd>
          </div>
          <div class="kv-row">
            <dt>Created</dt>
            <dd class="text-xs">{formatDateTime(invoice.created_at)}</dd>
          </div>
          <div class="kv-row">
            <dt>Expires</dt>
            <dd class="text-xs">{formatDateTime(invoice.expires_at)}</dd>
          </div>
          {#if invoice.paid_at}
            <div class="kv-row">
              <dt>Paid Detected</dt>
              <dd class="text-xs">{formatDateTime(invoice.paid_at)}</dd>
            </div>
          {/if}
          {#if invoice.settled_at}
            <div class="kv-row">
              <dt>Settled</dt>
              <dd class="text-xs">{formatDateTime(invoice.settled_at)}</dd>
            </div>
          {/if}
        </dl>
      </div>

      <!-- QR Card -->
      <div class="card card-body qr-panel">
        <h2 style="font-size: 14px;">Payment QR</h2>

        {#if hasEcashQr && hasOnchainQr}
          <div class="qr-toggle" role="tablist" aria-label="QR rail">
            <button
              type="button"
              role="tab"
              aria-selected={qrMode === 'ecash'}
              class="qr-toggle-btn"
              class:qr-toggle-active={qrMode === 'ecash'}
              onclick={() => { qrMode = 'ecash'; }}
            >
              Ecash
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={qrMode === 'onchain'}
              class="qr-toggle-btn"
              class:qr-toggle-active={qrMode === 'onchain'}
              onclick={() => { qrMode = 'onchain'; }}
            >
              On-Chain
            </button>
          </div>
        {/if}

        {#if activeQrValue}
          <QrCode
            value={activeQrValue}
            size={184}
            label={qrMode === 'ecash' && hasEcashQr ? 'Ecash payment request QR' : 'On-chain Scruple payment QR'}
          />
          <p class="text-xs muted" style="text-align: center;">
            {#if qrMode === 'ecash' && hasEcashQr}
              Ecash payment request URI for instant settlement.
            {:else}
              Scan with any Scruple wallet or open the hosted checkout page.
            {/if}
          </p>
        {:else}
          <p class="text-xs muted" style="text-align: center; padding: 24px 0;">
            No payment QR available.
          </p>
        {/if}

        <button
          type="button"
          class="btn btn-sm"
          style="width: 100%;"
          onclick={() => storeId && loadInvoice(storeId, invoiceId)}
        >
          Refresh Status
        </button>
      </div>
    </div>

    <!-- Payments / Receipts -->
    <div class="card">
      <div class="card-header">
        <h2 style="font-size: 15px;">Detected Payments &amp; Receipts</h2>
        <span class="text-xs muted">{invoice.payments?.length ?? 0} total</span>
      </div>
      {#if !invoice.payments || invoice.payments.length === 0}
        <div class="empty-state">
          <p class="text-sm">No ecash or on-chain payments detected for this invoice yet.</p>
        </div>
      {:else}
        <div class="table-wrap">
          <table class="data-table">
            <thead>
              <tr>
                <th>Method</th>
                <th>Receipt / TXID</th>
                <th>Amount</th>
                <th>Details</th>
                <th>Flags</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {#each invoice.payments as p, i (p.txid + ':' + (p.out_index ?? i))}
                {@const isEcash = p.payment_method === 'ecash'}
                <tr>
                  <td>
                    <span class={`badge ${isEcash ? 'badge-accent' : 'badge-info'}`}>
                      {isEcash ? 'Ecash' : 'On-Chain'}
                    </span>
                  </td>
                  <td class="mono text-xs" style="word-break: break-all;">{p.txid}</td>
                  <td class="mono tabular" style="font-weight: 600;">{p.amount_xsl} XSL</td>
                  <td class="mono tabular text-xs muted">
                    {#if isEcash}
                      Instant
                      {#if p.fee_grains != null && p.fee_grains > 0}
                        · fee {p.fee_grains} gr
                      {/if}
                      {#if p.federation_id}
                        · fed {truncateMiddle(p.federation_id, 8, 6)}
                      {/if}
                    {:else}
                      {p.confirmations} {p.confirmations === 1 ? 'conf' : 'confs'} · {p.block_height !== null && p.block_height !== undefined ? `block #${p.block_height}` : 'Mempool'}
                    {/if}
                  </td>
                  <td>
                    {#if isEcash}
                      <span class="badge badge-success">Attested</span>
                    {:else if p.double_spend_detected}
                      <span class="badge badge-danger">Double-Spend</span>
                    {:else}
                      <span class="badge badge-success">Clean</span>
                    {/if}
                  </td>
                  <td style="text-align: right;">
                    <CopyButton text={p.txid} label="Copy" size="xs" />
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

<Modal
  open={invalidateOpen}
  title="Mark Invoice Invalid"
  subtitle="This stops monitoring this invoice and dispatches an invoice.invalid webhook event."
  onclose={() => { invalidateOpen = false; }}
>
  <form class="stack" onsubmit={handleInvalidate}>
    <div class="field">
      <label for="inv-reason">Reason <span class="muted">(optional)</span></label>
      <input
        id="inv-reason"
        class="input"
        type="text"
        bind:value={invalidateReason}
        placeholder="manual_cancel"
      />
    </div>
    <div class="row" style="justify-content: flex-end;">
      <button type="button" class="btn" onclick={() => { invalidateOpen = false; }}>
        Cancel
      </button>
      <button type="submit" class="btn btn-danger" disabled={invalidating}>
        {invalidating ? 'Invalidating…' : 'Mark Invalid'}
      </button>
    </div>
  </form>
</Modal>

<style>
  .detail-grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 260px;
    gap: 16px;
    align-items: start;
  }

  @media (max-width: 820px) {
    .detail-grid {
      grid-template-columns: 1fr;
    }
  }

  .amount-summary {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 16px;
    padding-bottom: 16px;
    border-bottom: 1px solid var(--border);
  }

  .big-num {
    font-size: 22px;
    font-weight: 700;
    margin-top: 2px;
  }

  .kv-list {
    margin: 0;
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .kv-row {
    display: grid;
    grid-template-columns: 170px minmax(0, 1fr);
    gap: 12px;
    align-items: baseline;
  }

  @media (max-width: 560px) {
    .kv-row {
      grid-template-columns: 1fr;
      gap: 2px;
    }
  }

  .kv-row dt {
    font-size: 12.5px;
    font-weight: 500;
    color: var(--muted);
  }

  .kv-row dd {
    margin: 0;
    font-size: 13.5px;
    color: var(--text);
  }

  .qr-panel {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 12px;
  }

  .qr-toggle {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 4px;
    width: 100%;
    padding: 3px;
    border-radius: var(--radius-sm);
    background: var(--surface-subtle);
    border: 1px solid var(--border);
  }

  .qr-toggle-btn {
    height: 26px;
    border: 1px solid transparent;
    border-radius: 4px;
    background: transparent;
    color: var(--text-secondary);
    font-family: inherit;
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
  }

  .qr-toggle-active {
    background: var(--surface);
    color: var(--text);
    border-color: var(--border);
    box-shadow: var(--shadow-xs);
  }
</style>
