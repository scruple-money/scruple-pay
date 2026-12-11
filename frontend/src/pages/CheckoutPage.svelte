<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import {
    formatCountdown,
    formatDateTime,
    safeBrandColor,
    safeHttpUrl,
    safeScrupleUri,
    SCRUPLE_SYMBOL,
    truncateMiddle,
  } from '../lib/format';
  import type { CheckoutInvoice, EcashCheckoutReceipt, PaymentMethod } from '../lib/types';
  import CopyButton from '../components/CopyButton.svelte';
  import QrCode from '../components/QrCode.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';

  interface Props {
    invoiceId: string;
  }

  let { invoiceId }: Props = $props();

  let invoice = $state<CheckoutInvoice | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let liveState = $state<'connecting' | 'live' | 'polling'>('connecting');
  let serverOffsetMs = $state(0);
  let nowMs = $state(Date.now());

  // Active payment rail tab
  let activeTab = $state<PaymentMethod>('ecash');
  let tabInitialized = $state(false);

  // Ecash payment submission state
  let ecashToken = $state('');
  let payingEcash = $state(false);
  let ecashError = $state<string | null>(null);
  let ecashReceipt = $state<EcashCheckoutReceipt | null>(null);

  // Optional auto-redirect countdown on settlement
  let autoRedirectEnabled = $state(true);
  let redirectSeconds = $state<number | null>(null);

  const brandColor = $derived(safeBrandColor(invoice?.brand_color));
  const safeLogo = $derived(safeHttpUrl(invoice?.logo_url));
  const safeRedirect = $derived(safeHttpUrl(invoice?.redirect_url));
  const safePaymentUri = $derived(safeScrupleUri(invoice?.payment_uri));

  const ecashAvailable = $derived(Boolean(invoice?.ecash_enabled && invoice?.ecash?.enabled));
  const onchainAvailable = $derived(
    Boolean(invoice?.onchain_enabled && invoice?.payment_address && invoice?.payment_uri)
  );
  const showMethodTabs = $derived(ecashAvailable && onchainAvailable);

  const settledViaEcash = $derived.by(() => {
    if (!invoice) return false;
    if (invoice.paid_method === 'ecash') return true;
    if (ecashReceipt !== null) return true;
    return invoice.payments.some((p) => p.payment_method === 'ecash');
  });

  const ecashPaymentRecord = $derived(
    invoice?.payments.find((p) => p.payment_method === 'ecash') ?? null
  );

  const remainingSeconds = $derived.by(() => {
    if (!invoice) return 0;
    const exp = Date.parse(invoice.expires_at);
    if (Number.isNaN(exp)) return 0;
    const adjustedNow = nowMs + serverOffsetMs;
    return Math.max(0, Math.floor((exp - adjustedNow) / 1000));
  });

  const isTerminal = $derived(
    invoice?.status === 'settled' || invoice?.status === 'expired' || invoice?.status === 'invalid'
  );

  const requiredConfs = $derived(
    invoice ? Math.max(invoice.required_confirmations, invoice.double_spend_detected ? 1 : 0) : 0
  );

  const confProgressPct = $derived.by(() => {
    if (!invoice) return 0;
    if (invoice.status === 'settled') return 100;
    if (requiredConfs <= 0) return invoice.received_grains > 0 ? 100 : 0;
    return Math.min(100, Math.round((invoice.confirmations / requiredConfs) * 100));
  });

  function applySnapshot(data: CheckoutInvoice) {
    invoice = data;
    error = null;
    loading = false;

    const hasEcash = Boolean(data.ecash_enabled && data.ecash?.enabled);
    const hasOnchain = Boolean(data.onchain_enabled && data.payment_address && data.payment_uri);

    if (!tabInitialized) {
      if (hasEcash && hasOnchain) {
        activeTab = data.default_payment_method === 'onchain' ? 'onchain' : 'ecash';
      } else if (hasEcash) {
        activeTab = 'ecash';
      } else {
        activeTab = 'onchain';
      }
      tabInitialized = true;
    } else if (activeTab === 'ecash' && !hasEcash && hasOnchain) {
      activeTab = 'onchain';
    } else if (activeTab === 'onchain' && !hasOnchain && hasEcash) {
      activeTab = 'ecash';
    }

    const srv = Date.parse(data.server_time);
    if (!Number.isNaN(srv)) {
      serverOffsetMs = srv - Date.now();
    }
  }

  function formatEcashError(err: unknown): string {
    if (!(err instanceof ApiError)) {
      return 'Failed to verify and settle ecash token. Please try again.';
    }
    switch (err.code) {
      case 'ECASH_INVALID_TOKEN':
        return `Invalid ecash token format. Paste a complete scashA… bearer token. (${err.message})`;
      case 'ECASH_UNTRUSTED_MINT':
        return `This token is from a mint federation not accepted by this store. (${err.message})`;
      case 'ECASH_LOCKED_TOKEN_UNSUPPORTED':
        return 'Locked (P2PK/HTLC) ecash tokens are not supported on standard checkout. Send an unconditional bearer token.';
      case 'ECASH_UNDERPAID':
        return `Token amount is less than the invoice amount due. Your token was not spent — please send at least ${invoice?.amount_xsl ?? ''} XSL.`;
      case 'ECASH_TOKEN_ALREADY_SPENT':
        return 'This ecash token has already been spent on the mint federation.';
      case 'ECASH_TOKEN_PENDING':
        return 'This ecash token is currently pending in another swap. Please wait a moment and try again.';
      case 'ECASH_CONFLICT_AFTER_SWAP':
        return (
          err.message ||
          'Your ecash token was redeemed on the mint, but this invoice could not be settled due to a concurrent status change. Please contact the merchant with your payment details.'
        );
      case 'INVOICE_EXPIRED':
        return 'This invoice has expired. Your token was not spent.';
      case 'INVOICE_NOT_PAYABLE':
        return 'This invoice is no longer accepting payments. Your token was not spent.';
      default:
        return err.message;
    }
  }

  async function handleEcashSubmit(e: SubmitEvent) {
    e.preventDefault();
    if (!invoice) return;
    ecashError = null;

    const trimmed = ecashToken.trim();
    if (!trimmed) {
      ecashError = 'Paste an ecash bearer token starting with scashA…';
      return;
    }
    if (!trimmed.startsWith('scashA')) {
      ecashError = 'Scruple ecash tokens must start with "scashA". Check that you copied the complete token.';
      return;
    }

    payingEcash = true;
    try {
      const res = await api.payInvoiceWithEcash(invoice.id, trimmed);
      ecashReceipt = res.receipt;
      ecashToken = '';
      applySnapshot(res.invoice);
    } catch (err) {
      ecashError = formatEcashError(err);
    } finally {
      payingEcash = false;
    }
  }

  function reasonText(reason: string | null): string {
    switch (reason) {
      case 'underpaid':
        return 'The payment received before expiration was less than the invoice amount.';
      case 'paid_after_expiry':
        return 'A payment arrived after this invoice had already expired. Please contact the merchant with your transaction ID.';
      case 'payment_dropped':
        return 'The unconfirmed transaction was dropped from the mempool before confirmation.';
      case 'double_spend_detected':
        return 'A conflicting double-spend transaction was detected on the network.';
      default:
        return reason || 'This invoice is no longer valid.';
    }
  }

  // Tick local clock every second for smooth countdown
  $effect(() => {
    const id = setInterval(() => {
      nowMs = Date.now();
    }, 1000);
    return () => clearInterval(id);
  });

  // Load initial snapshot + maintain SSE stream with automatic fallback polling
  $effect(() => {
    const id = invoiceId;
    let disposed = false;
    let es: EventSource | null = null;
    let pollTimer: ReturnType<typeof setInterval> | null = null;
    let reconnectTimer: ReturnType<typeof setTimeout> | null = null;

    loading = true;
    error = null;
    invoice = null;
    liveState = 'connecting';
    redirectSeconds = null;
    autoRedirectEnabled = true;
    tabInitialized = false;
    activeTab = 'ecash';
    ecashToken = '';
    ecashError = null;
    ecashReceipt = null;

    async function fetchSnapshot() {
      try {
        const data = await api.getCheckout(id);
        if (!disposed) {
          applySnapshot(data);
        }
      } catch (err) {
        if (!disposed) {
          loading = false;
          if (!invoice) {
            error = err instanceof ApiError ? err.message : 'Unable to load invoice.';
          }
        }
      }
    }

    function startPolling() {
      if (pollTimer) return;
      liveState = 'polling';
      pollTimer = setInterval(() => {
        if (!disposed && !isTerminal) {
          void fetchSnapshot();
        }
      }, 4000);
    }

    function stopPolling() {
      if (pollTimer) {
        clearInterval(pollTimer);
        pollTimer = null;
      }
    }

    function connectSse() {
      if (disposed || typeof EventSource === 'undefined') {
        startPolling();
        return;
      }
      if (es) {
        es.close();
        es = null;
      }

      const stream = new EventSource(`/api/v1/checkout/${encodeURIComponent(id)}/events`);
      es = stream;

      stream.addEventListener('open', () => {
        if (!disposed) {
          liveState = 'live';
          stopPolling();
        }
      });

      stream.addEventListener('invoice', (evt: MessageEvent) => {
        if (disposed) return;
        try {
          const parsed = JSON.parse(evt.data) as CheckoutInvoice;
          applySnapshot(parsed);
          liveState = 'live';
          stopPolling();
        } catch {
          // Ignore malformed event
        }
      });

      stream.onerror = () => {
        if (disposed) return;
        stream.close();
        es = null;
        if (isTerminal) return;
        startPolling();
        if (!reconnectTimer) {
          reconnectTimer = setTimeout(() => {
            reconnectTimer = null;
            if (!disposed && !isTerminal) {
              connectSse();
            }
          }, 8000);
        }
      };
    }

    void fetchSnapshot().then(() => {
      if (!disposed && !error && !isTerminal) {
        connectSse();
      }
    });

    return () => {
      disposed = true;
      if (es) es.close();
      stopPolling();
      if (reconnectTimer) clearTimeout(reconnectTimer);
    };
  });

  // Trigger optional 5-second auto-redirect when invoice becomes settled with redirect_url
  $effect(() => {
    const settled = invoice?.status === 'settled';
    const targetUrl = safeRedirect;
    if (!settled || !targetUrl || !autoRedirectEnabled) {
      redirectSeconds = null;
      return;
    }

    redirectSeconds = 5;
    const interval = setInterval(() => {
      if (redirectSeconds === null) return;
      if (redirectSeconds <= 1) {
        clearInterval(interval);
        window.location.assign(targetUrl);
      } else {
        redirectSeconds -= 1;
      }
    }, 1000);

    return () => clearInterval(interval);
  });
</script>

<div class="checkout-page" style={`--checkout-brand: ${brandColor};`}>
  <div class="checkout-container">
    {#if loading}
      <div class="card checkout-card">
        <div class="checkout-loading">
          <span class="spinner" style="width: 24px; height: 24px;"></span>
          <p class="muted">Loading Scruple invoice…</p>
        </div>
      </div>
    {:else if error || !invoice}
      <div class="card checkout-card">
        <div class="checkout-body center-block">
          <div class="state-icon state-icon-danger" aria-hidden="true">!</div>
          <h1 style="font-size: 18px;">Invoice unavailable</h1>
          <p class="muted" style="max-width: 340px;">{error ?? 'This invoice could not be found.'}</p>
        </div>
      </div>
    {:else}
      <div class="card checkout-card">
        <div class="brand-accent-bar"></div>

        <!-- Store Header -->
        <header class="checkout-header">
          <div class="store-identity">
            {#if safeLogo}
              <img src={safeLogo} alt={invoice.store_name} class="store-logo" />
            {:else}
              <div class="store-monogram" aria-hidden="true">
                {SCRUPLE_SYMBOL}
              </div>
            {/if}
            <div>
              <div class="store-name">{invoice.store_name}</div>
              <div class="store-meta text-xs muted">
                {#if invoice.order_id}
                  <span>Order <span class="mono">{invoice.order_id}</span></span>
                {:else}
                  <span class="mono">{invoice.id}</span>
                {/if}
              </div>
            </div>
          </div>

          <div class="row" style="gap: 6px;">
            {#if invoice.network && invoice.network !== 'mainnet'}
              <span class="badge badge-warning">{invoice.network.toUpperCase()}</span>
            {/if}
            <StatusBadge status={invoice.status} />
          </div>
        </header>

        <!-- Amount Summary -->
        <section class="amount-band">
          <div class="amount-label text-xs muted">
            {#if invoice.status === 'settled'}
              Amount Paid
            {:else if invoice.status === 'new' && invoice.received_grains > 0}
              Remaining Due
            {:else}
              Amount Due
            {/if}
          </div>
          <div class="amount-primary tabular">
            <span class="symbol">{SCRUPLE_SYMBOL}</span>
            <span>
              {invoice.status === 'new' && invoice.received_grains > 0
                ? invoice.remaining_xsl
                : invoice.amount_xsl}
            </span>
            <span class="ticker">XSL</span>
          </div>
          <div class="text-xs muted mono tabular" style="margin-top: 3px;">
            {(invoice.status === 'new' && invoice.received_grains > 0
              ? invoice.remaining_grains
              : invoice.amount_grains
            ).toLocaleString()} grains
          </div>
          {#if invoice.description}
            <p class="invoice-desc text-sm">{invoice.description}</p>
          {/if}
          {#if invoice.status === 'new' && invoice.received_grains > 0}
            <div class="partial-note text-xs tabular">
              Total invoice: <strong>{invoice.amount_xsl} XSL</strong> · Received:
              <strong>{invoice.received_xsl} XSL</strong>
            </div>
          {/if}
        </section>

        <!-- Status Body -->
        <div class="checkout-body">
          {#if invoice.status === 'new'}
            <!-- Countdown strip -->
            <div class="countdown-row">
              <span class="text-sm muted">Expires in</span>
              <span
                class="countdown-value mono tabular"
                class:countdown-urgent={remainingSeconds > 0 && remainingSeconds <= 120}
              >
                {remainingSeconds > 0 ? formatCountdown(remainingSeconds) : 'Expiring…'}
              </span>
            </div>

            <!-- Payment Method Segmented Tabs (Ecash Default) -->
            {#if showMethodTabs}
              <div class="rail-tabs" role="tablist" aria-label="Payment method">
                <button
                  type="button"
                  role="tab"
                  aria-selected={activeTab === 'ecash'}
                  class="rail-tab"
                  class:rail-tab-active={activeTab === 'ecash'}
                  onclick={() => {
                    activeTab = 'ecash';
                  }}
                >
                  <span class="rail-tab-title">Ecash</span>
                  <span class="rail-tab-pill">Instant</span>
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={activeTab === 'onchain'}
                  class="rail-tab"
                  class:rail-tab-active={activeTab === 'onchain'}
                  onclick={() => {
                    activeTab = 'onchain';
                  }}
                >
                  <span class="rail-tab-title">On-Chain XSL</span>
                </button>
              </div>
            {/if}

            {#if activeTab === 'ecash' && ecashAvailable && invoice.ecash}
              {@const ecash = invoice.ecash}
              <!-- Ecash Instant Payment Panel -->
              <div class="ecash-banner">
                <div class="row" style="gap: 8px;">
                  <span class="badge badge-accent">Instant Settlement</span>
                  <span class="text-xs muted">Post-quantum STARK ecash · Zero block wait</span>
                </div>
              </div>

              <!-- Token Paste & Pay Form (Fastest Path) -->
              <form class="ecash-pay-form" onsubmit={handleEcashSubmit}>
                {#if ecashError}
                  <div class="alert alert-danger text-xs" role="alert">
                    <div>{ecashError}</div>
                  </div>
                {/if}

                <div class="field">
                  <label for="ecash-token-input">Paste Scruple Ecash Token</label>
                  <textarea
                    id="ecash-token-input"
                    class="textarea mono"
                    rows={3}
                    style="min-height: 76px;"
                    bind:value={ecashToken}
                    placeholder="scashA..."
                    spellcheck="false"
                    autocomplete="off"
                    disabled={payingEcash}
                  ></textarea>
                  <span class="field-hint">
                    Send an unconditional bearer token of at least <strong class="mono">{ecash.amount_xsl} XSL</strong> ({ecash.amount_grains.toLocaleString()} grains). Merchant covers swap fees.
                  </span>
                </div>

                <button
                  type="submit"
                  class="btn btn-primary"
                  style="width: 100%; height: 42px;"
                  disabled={payingEcash || !ecashToken.trim()}
                >
                  {#if payingEcash}
                    <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
                    Verifying &amp; settling ecash…
                  {:else}
                    Pay {ecash.amount_xsl} XSL with Ecash
                  {/if}
                </button>
              </form>

              <!-- Accepted Mint(s) -->
              <div class="detail-box">
                <div class="detail-head">
                  <span class="text-xs muted" style="font-weight: 600;">
                    Accepted {ecash.accepted_mints.length === 1 ? 'Mint Federation' : `Mint Federations (${ecash.accepted_mints.length})`}
                  </span>
                </div>
                <div class="stack" style="gap: 8px;">
                  {#each ecash.accepted_mints as mint (mint.federation_id)}
                    <div class="mint-row">
                      <div class="row-wrap" style="justify-content: space-between; gap: 6px;">
                        <strong class="text-sm">{mint.name || 'Scruple Mint'}</strong>
                        <CopyButton text={mint.federation_id} label="Copy Fed ID" copiedLabel="Copied" size="xs" />
                      </div>
                      <div class="mono text-xs muted" title={mint.federation_id} style="margin-top: 2px;">
                        Fed ID: {truncateMiddle(mint.federation_id, 14, 10)}
                      </div>
                      {#if mint.urls.length > 0}
                        <div class="mono text-xs muted" style="word-break: break-all; margin-top: 2px;">
                          {mint.urls[0]}{mint.urls.length > 1 ? ` (+${mint.urls.length - 1} guardians)` : ''}
                        </div>
                      {/if}
                    </div>
                  {/each}
                </div>
              </div>

              <!-- Payment Request QR + CLI Helper -->
              <div class="qr-section">
                <QrCode value={ecash.payment_request_uri} size={184} label="Scruple ecash payment request QR code" />
                <div class="row-wrap" style="justify-content: center; gap: 6px;">
                  <CopyButton text={ecash.payment_request_uri} label="Copy Request URI" copiedLabel="URI Copied" size="xs" />
                  <CopyButton text={String(ecash.amount_grains)} label={`Copy ${ecash.amount_grains.toLocaleString()} grains`} copiedLabel="Copied" size="xs" />
                </div>
              </div>

              <!-- CLI Command Helper -->
              {#if ecash.cli_command}
                <div class="detail-box">
                  <div class="detail-head">
                    <span class="text-xs muted">Generate token via <span class="mono">scruple-cash</span> CLI</span>
                    <CopyButton text={ecash.cli_command} label="Copy CLI" copiedLabel="Copied" size="xs" />
                  </div>
                  <pre class="cli-snippet mono">{ecash.cli_command}</pre>
                </div>
              {/if}
            {:else if onchainAvailable && invoice.payment_address && invoice.payment_uri}
              <!-- On-Chain XSL Payment Panel -->
              <div class="qr-section">
                <QrCode value={invoice.payment_uri} size={216} />
                <p class="text-xs muted" style="text-align: center;">
                  Scan with Scruple Wallet or send the exact amount to the address below.
                </p>
              </div>

              <div class="payment-details">
                <div class="detail-box">
                  <div class="detail-head">
                    <span class="text-xs muted">Scruple Address</span>
                    <CopyButton text={invoice.payment_address} label="Copy Address" copiedLabel="Address Copied" size="xs" />
                  </div>
                  <div class="address-text mono">{invoice.payment_address}</div>
                </div>

                <div class="action-grid">
                  <CopyButton
                    text={invoice.received_grains > 0 ? invoice.remaining_xsl : invoice.amount_xsl}
                    label={`Copy Amount (${invoice.received_grains > 0 ? invoice.remaining_xsl : invoice.amount_xsl} XSL)`}
                    copiedLabel="Amount Copied"
                    variant="primary"
                    size="md"
                    fullWidth={true}
                  />
                  {#if safePaymentUri}
                    <a href={safePaymentUri} class="btn" style="width: 100%;">
                      Open in Wallet
                    </a>
                  {/if}
                </div>
              </div>

              {#if invoice.required_confirmations > 0}
                <p class="text-xs muted" style="text-align: center;">
                  Requires {invoice.required_confirmations} network
                  {invoice.required_confirmations === 1 ? 'confirmation' : 'confirmations'} (~{invoice.required_confirmations * 5} min).
                </p>
              {:else}
                <p class="text-xs muted" style="text-align: center;">
                  Instant zero-confirmation settlement enabled (protected by FSS-RBF &amp; double-spend proofs).
                </p>
              {/if}
            {:else}
              <div class="alert alert-warning text-sm">
                No active payment rail is available for this invoice. Please contact {invoice.store_name}.
              </div>
            {/if}
          {:else if invoice.status === 'processing'}
            {#if invoice.double_spend_detected}
              <div class="alert alert-danger" role="alert">
                <div>
                  <strong>Double-spend conflict detected</strong>
                  <p class="text-xs" style="margin-top: 3px;">
                    A conflicting transaction was broadcast on the Scruple network. Zero-confirmation settlement is blocked; awaiting on-chain block confirmation.
                  </p>
                </div>
              </div>
            {/if}

            <div class="center-block" style="padding: 8px 0;">
              <span class="spinner" style="width: 28px; height: 28px; border-width: 3px;"></span>
              <h2 style="font-size: 17px;">Payment detected — confirming</h2>
              <p class="text-sm muted">
                Received <strong class="tabular">{invoice.received_xsl} XSL</strong> on the Scruple network.
                {#if invoice.overpaid}
                  (Overpaid)
                {/if}
              </p>
            </div>

            {#if requiredConfs > 0}
              <div class="conf-card">
                <div class="row" style="justify-content: space-between; margin-bottom: 8px;">
                  <span class="text-xs muted">Confirmation Progress</span>
                  <span class="mono text-sm tabular" style="font-weight: 600;">
                    {invoice.confirmations} / {requiredConfs}
                  </span>
                </div>
                <div class="progress-track" role="progressbar" aria-valuenow={confProgressPct} aria-valuemin={0} aria-valuemax={100}>
                  <div class="progress-fill" style={`width: ${Math.max(12, confProgressPct)}%;`}></div>
                </div>
                <p class="text-xs muted" style="margin-top: 8px;">
                  Scruple blocks average 5 minutes. You can safely keep this tab open for automatic updates.
                </p>
              </div>
            {/if}
          {:else if invoice.status === 'settled'}
            <div class="center-block" style="padding: 10px 0;">
              <div class="state-icon state-icon-success" aria-hidden="true">
                <svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round">
                  <polyline points="20 6 9 17 4 12"></polyline>
                </svg>
              </div>
              {#if settledViaEcash}
                <h2 style="font-size: 19px;">Paid via Ecash (Instant)</h2>
                <p class="text-sm muted">
                  <strong class="tabular">{ecashReceipt?.gross_xsl ?? invoice.received_xsl} XSL</strong> settled instantly
                  {#if ecashReceipt?.settled_at || invoice.settled_at}
                    on {formatDateTime(ecashReceipt?.settled_at ?? invoice.settled_at)}
                  {/if}
                </p>
              {:else}
                <h2 style="font-size: 19px;">{invoice.confirmations > 0 ? 'Payment confirmed' : 'Payment received'}</h2>
                <p class="text-sm muted">
                  <strong class="tabular">{invoice.received_xsl} XSL</strong> settled
                  {#if invoice.settled_at}
                    on {formatDateTime(invoice.settled_at)}
                  {/if}
                </p>
              {/if}
              {#if invoice.overpaid}
                <span class="badge badge-info">Overpaid ({invoice.received_xsl} / {invoice.amount_xsl} XSL)</span>
              {/if}
            </div>

            <div class="receipt-grid text-sm">
              <div class="receipt-row">
                <span class="muted">Payment Method</span>
                {#if settledViaEcash}
                  <span class="badge badge-accent">Ecash (Instant)</span>
                {:else}
                  <span class="badge badge-info">On-Chain XSL</span>
                {/if}
              </div>

              {#if settledViaEcash}
                {@const fedId = ecashReceipt?.federation_id ?? ecashPaymentRecord?.federation_id}
                {#if fedId}
                  <div class="receipt-row">
                    <span class="muted">Mint Federation</span>
                    <div class="row" style="gap: 6px;">
                      <span class="mono text-xs" title={fedId}>{truncateMiddle(fedId, 10, 8)}</span>
                      <CopyButton text={fedId} label="Copy" size="xs" />
                    </div>
                  </div>
                {/if}
                {#if ecashReceipt}
                  <div class="receipt-row">
                    <span class="muted">Receipt / Request ID</span>
                    <span class="mono text-xs" title={ecashReceipt.request_id}>
                      {truncateMiddle(ecashReceipt.request_id, 10, 8)}
                    </span>
                  </div>
                  {#if ecashReceipt.fee_grains > 0}
                    <div class="receipt-row">
                      <span class="muted">Net Settled</span>
                      <span class="mono text-xs tabular">
                        {ecashReceipt.net_xsl} XSL <span class="muted">(swap fee {ecashReceipt.fee_grains} gr)</span>
                      </span>
                    </div>
                  {/if}
                {/if}
              {:else}
                <div class="receipt-row">
                  <span class="muted">Confirmations</span>
                  {#if requiredConfs === 0}
                    <span class="mono tabular">
                      {invoice.confirmations > 0
                        ? `${invoice.confirmations} (0-conf instant)`
                        : '0-conf instant'}
                    </span>
                  {:else}
                    <span class="mono tabular">{invoice.confirmations} / {requiredConfs}</span>
                  {/if}
                </div>
              {/if}

              {#if invoice.order_id}
                <div class="receipt-row">
                  <span class="muted">Order Reference</span>
                  <span class="mono">{invoice.order_id}</span>
                </div>
              {/if}
              <div class="receipt-row">
                <span class="muted">Invoice ID</span>
                <span class="mono">{invoice.id}</span>
              </div>
            </div>

            {#if safeRedirect}
              <div class="stack" style="gap: 8px;">
                <a href={safeRedirect} class="btn btn-primary" style="width: 100%; height: 40px;">
                  Return to {invoice.store_name}
                  {#if redirectSeconds !== null}
                    <span class="tabular" style="opacity: 0.85;">({redirectSeconds}s)</span>
                  {/if}
                </a>
                {#if redirectSeconds !== null}
                  <button
                    type="button"
                    class="btn btn-ghost btn-xs"
                    onclick={() => { autoRedirectEnabled = false; }}
                  >
                    Cancel auto-redirect
                  </button>
                {/if}
              </div>
            {/if}
          {:else if invoice.status === 'expired'}
            <div class="center-block" style="padding: 12px 0;">
              <div class="state-icon state-icon-neutral" aria-hidden="true">
                <svg width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
                  <circle cx="12" cy="12" r="9"></circle>
                  <polyline points="12 7 12 12 15 15"></polyline>
                </svg>
              </div>
              <h2 style="font-size: 18px;">Invoice expired</h2>
              <p class="text-sm muted" style="max-width: 340px;">
                This payment request expired at {formatDateTime(invoice.expires_at)}.
                {#if invoice.payment_address}
                  Please do not send funds to this address.
                {:else}
                  Please request a new checkout link from {invoice.store_name}.
                {/if}
              </p>
              {#if invoice.received_grains > 0}
                <div class="alert alert-warning" style="width: 100%; text-align: left; margin-top: 8px;">
                  <div>
                    <strong>Partial payment detected: {invoice.received_xsl} XSL</strong>
                    <p class="text-xs" style="margin-top: 2px;">
                      Please contact {invoice.store_name} with invoice ID <span class="mono">{invoice.id}</span>.
                    </p>
                  </div>
                </div>
              {/if}
            </div>

            {#if safeRedirect}
              <a href={safeRedirect} class="btn" style="width: 100%;">
                Return to {invoice.store_name}
              </a>
            {/if}
          {:else if invoice.status === 'invalid'}
            <div class="center-block" style="padding: 12px 0;">
              <div class="state-icon state-icon-danger" aria-hidden="true">×</div>
              <h2 style="font-size: 18px;">Invoice invalid</h2>
              <p class="text-sm muted" style="max-width: 360px;">
                {reasonText(invoice.status_reason)}
              </p>
              {#if invoice.received_grains > 0}
                <div class="alert alert-warning" style="width: 100%; text-align: left; margin-top: 8px;">
                  <div>
                    <strong>Funds detected: {invoice.received_xsl} XSL</strong>
                    <p class="text-xs" style="margin-top: 2px;">
                      Reference invoice <span class="mono">{invoice.id}</span> when contacting {invoice.store_name}.
                    </p>
                  </div>
                </div>
              {/if}
            </div>

            {#if safeRedirect}
              <a href={safeRedirect} class="btn" style="width: 100%;">
                Return to {invoice.store_name}
              </a>
            {/if}
          {/if}

          <!-- Payments / Transactions list (shown whenever any payment exists) -->
          {#if invoice.payments && invoice.payments.length > 0}
            <div class="tx-section">
              <div class="text-xs muted" style="font-weight: 600; text-transform: uppercase; letter-spacing: 0.04em;">
                Payments ({invoice.payments.length})
              </div>
              <div class="stack" style="gap: 8px; margin-top: 8px;">
                {#each invoice.payments as p, i (p.txid + ':' + (p.out_index ?? i))}
                  {@const isEcash = p.payment_method === 'ecash'}
                  <div class="tx-row">
                    <div class="tx-main">
                      <div class="row-wrap" style="gap: 6px;">
                        <span class={`badge ${isEcash ? 'badge-accent' : 'badge-info'}`} style="height: 18px; font-size: 10px;">
                          {isEcash ? 'Ecash' : 'On-Chain'}
                        </span>
                        <span class="mono text-xs" title={p.txid}>{truncateMiddle(p.txid, 12, 8)}</span>
                      </div>
                      <div class="row-wrap text-xs muted" style="gap: 6px; margin-top: 3px;">
                        <span class="tabular" style="font-weight: 600; color: var(--text);">{p.amount_xsl} XSL</span>
                        <span>·</span>
                        {#if isEcash}
                          <span>Instant</span>
                          {#if p.federation_id}
                            <span>·</span>
                            <span class="mono" title={p.federation_id}>fed {truncateMiddle(p.federation_id, 6, 4)}</span>
                          {/if}
                        {:else}
                          <span class="tabular">{p.confirmations} {p.confirmations === 1 ? 'conf' : 'confs'}</span>
                          {#if p.double_spend_detected}
                            <span class="badge badge-danger" style="height: 18px; font-size: 10px;">DS-Proof</span>
                          {/if}
                        {/if}
                      </div>
                    </div>
                    <CopyButton text={p.txid} label={isEcash ? 'ID' : 'TXID'} copiedLabel="Copied" size="xs" />
                  </div>
                {/each}
              </div>
            </div>
          {/if}
        </div>

        <!-- Footer -->
        <footer class="checkout-footer text-xs muted">
          <span>Powered by <strong>ScruplePay</strong> · Ecash &amp; XSL</span>
          {#if !isTerminal}
            <span class="live-pill">
              <span class="live-dot" class:live-dot-active={liveState === 'live'}></span>
              {liveState === 'live' ? 'Live updates' : 'Syncing'}
            </span>
          {/if}
        </footer>
      </div>
    {/if}
  </div>
</div>

<style>
  .checkout-page {
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px 16px;
    background: var(--bg);
  }

  .checkout-container {
    width: 100%;
    max-width: 480px;
  }

  .checkout-card {
    overflow: hidden;
    box-shadow: var(--shadow-md);
    border-radius: var(--radius-lg);
  }

  .brand-accent-bar {
    height: 4px;
    background: var(--checkout-brand, var(--accent));
  }

  .checkout-loading {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 56px 24px;
  }

  .checkout-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 16px 20px;
    border-bottom: 1px solid var(--border);
  }

  .store-identity {
    display: flex;
    align-items: center;
    gap: 10px;
    min-width: 0;
  }

  .store-logo {
    width: 34px;
    height: 34px;
    border-radius: 8px;
    object-fit: cover;
    border: 1px solid var(--border);
    flex-shrink: 0;
  }

  .store-monogram {
    width: 34px;
    height: 34px;
    border-radius: 8px;
    background: var(--checkout-brand, var(--accent));
    color: #ffffff;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 18px;
    font-weight: 700;
    flex-shrink: 0;
  }

  .store-name {
    font-weight: 600;
    font-size: 15px;
    color: var(--text);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .amount-band {
    padding: 20px;
    background: var(--surface-hover);
    border-bottom: 1px solid var(--border);
    text-align: center;
  }

  .amount-label {
    text-transform: uppercase;
    letter-spacing: 0.06em;
    font-weight: 600;
    margin-bottom: 4px;
  }

  .amount-primary {
    display: inline-flex;
    align-items: baseline;
    justify-content: center;
    gap: 6px;
    font-size: 32px;
    font-weight: 700;
    letter-spacing: -0.025em;
    color: var(--text);
    line-height: 1.15;
  }

  .amount-primary .symbol {
    color: var(--checkout-brand, var(--accent));
    font-weight: 600;
  }

  .amount-primary .ticker {
    font-size: 16px;
    font-weight: 600;
    color: var(--muted);
  }

  .invoice-desc {
    color: var(--text-secondary);
    margin-top: 8px;
  }

  .partial-note {
    margin-top: 8px;
    color: var(--warning);
  }

  .checkout-body {
    padding: 20px;
    display: flex;
    flex-direction: column;
    gap: 16px;
  }

  .countdown-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 12px;
    background: var(--surface-subtle);
    border-radius: var(--radius-sm);
    border: 1px solid var(--border);
  }

  .countdown-value {
    font-weight: 600;
    font-size: 14px;
    color: var(--text);
  }

  .countdown-urgent {
    color: var(--danger);
  }

  /* Segmented Payment Rail Tabs */
  .rail-tabs {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
    padding: 4px;
    background: var(--surface-subtle);
    border: 1px solid var(--border);
    border-radius: var(--radius);
  }

  .rail-tab {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 6px;
    height: 36px;
    padding: 0 12px;
    border-radius: var(--radius-sm);
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-secondary);
    font-family: inherit;
    font-size: 13px;
    font-weight: 600;
    cursor: pointer;
    transition: all 0.14s ease;
  }

  .rail-tab:hover:not(.rail-tab-active) {
    color: var(--text);
    background: rgba(255, 255, 255, 0.55);
  }

  .rail-tab-active {
    background: var(--surface);
    color: var(--text);
    border-color: var(--border);
    box-shadow: var(--shadow-xs);
  }

  .rail-tab-pill {
    font-size: 10px;
    font-weight: 700;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    padding: 1px 6px;
    border-radius: 999px;
    background: var(--accent-soft);
    color: var(--accent);
    border: 1px solid var(--accent-border);
  }

  .ecash-banner {
    padding: 9px 12px;
    border-radius: var(--radius-sm);
    background: var(--accent-soft);
    border: 1px solid var(--accent-border);
  }

  .ecash-pay-form {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .mint-row {
    padding-top: 6px;
    border-top: 1px solid var(--border);
  }

  .mint-row:first-child {
    padding-top: 0;
    border-top: none;
  }

  .cli-snippet {
    margin: 0;
    padding: 8px 10px;
    border-radius: 5px;
    background: #0f172a;
    color: #e2e8f0;
    font-size: 11.5px;
    line-height: 1.45;
    white-space: pre-wrap;
    word-break: break-all;
  }

  .qr-section {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 10px;
  }

  .payment-details {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .detail-box {
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    padding: 10px 12px;
    background: var(--surface-hover);
  }

  .detail-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-bottom: 6px;
  }

  .address-text {
    font-size: 12px;
    line-height: 1.45;
    word-break: break-all;
    color: var(--text);
    user-select: all;
  }

  .action-grid {
    display: grid;
    grid-template-columns: 1fr;
    gap: 8px;
  }

  .center-block {
    display: flex;
    flex-direction: column;
    align-items: center;
    text-align: center;
    gap: 10px;
  }

  .state-icon {
    width: 48px;
    height: 48px;
    border-radius: 50%;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 24px;
    font-weight: 700;
  }

  .state-icon-success {
    background: var(--success-bg);
    color: var(--success);
    border: 1px solid var(--success-border);
  }

  .state-icon-danger {
    background: var(--danger-bg);
    color: var(--danger);
    border: 1px solid var(--danger-border);
  }

  .state-icon-neutral {
    background: var(--surface-subtle);
    color: var(--muted);
    border: 1px solid var(--border);
  }

  .conf-card {
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    padding: 14px;
    background: var(--surface-hover);
  }

  .progress-track {
    width: 100%;
    height: 8px;
    background: var(--border);
    border-radius: 999px;
    overflow: hidden;
  }

  .progress-fill {
    height: 100%;
    background: var(--checkout-brand, var(--accent));
    border-radius: 999px;
    transition: width 0.3s ease;
  }

  .receipt-grid {
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
    padding: 4px 14px;
  }

  .receipt-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 0;
    border-bottom: 1px solid var(--border);
    gap: 12px;
  }

  .receipt-row:last-child {
    border-bottom: none;
  }

  .tx-section {
    border-top: 1px solid var(--border);
    padding-top: 14px;
  }

  .tx-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
  }

  .tx-main {
    min-width: 0;
  }

  .checkout-footer {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 12px 20px;
    border-top: 1px solid var(--border);
    background: var(--surface-hover);
  }

  .live-pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }

  .live-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--warning);
  }

  .live-dot-active {
    background: var(--success);
  }
</style>
