<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatDateTime, truncateMiddle } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import type { AddressImportResult, WalletMode, WalletSummary } from '../lib/types';
  import CopyButton from '../components/CopyButton.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';

  let wallet = $state<WalletSummary | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

  // Mode config form
  let mode = $state<WalletMode>('address_pool');
  let staticAddress = $state('');
  let lowPoolThreshold = $state(20);
  let savingConfig = $state(false);
  let configError = $state<string | null>(null);

  // Bulk import form
  let rawAddresses = $state('');
  let importLabel = $state('');
  let skipSeenCheck = $state(false);
  let importing = $state(false);
  let importError = $state<string | null>(null);
  let importResult = $state<AddressImportResult | null>(null);

  // Address filter
  let addrStatusFilter = $state<'all' | 'available' | 'assigned' | 'retired'>('all');

  const store = $derived(auth.activeStore);
  const storeId = $derived(auth.activeStore?.id ?? null);

  const filteredAddresses = $derived.by(() => {
    if (!wallet) return [];
    if (addrStatusFilter === 'all') return wallet.addresses;
    return wallet.addresses.filter((a) => a.status === addrStatusFilter);
  });

  async function loadWallet(storeId: string) {
    loading = true;
    error = null;
    try {
      const w = await api.getWallet(storeId);
      wallet = w;
      mode = w.wallet_mode;
      staticAddress = w.static_address ?? '';
      lowPoolThreshold = w.low_pool_threshold;
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to load wallet configuration.';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    const id = storeId;
    if (id) {
      importResult = null;
      void loadWallet(id);
    }
  });

  async function handleSaveConfig(e: SubmitEvent) {
    e.preventDefault();
    if (!store) return;
    configError = null;

    if (mode === 'static_address' && !staticAddress.trim()) {
      configError = 'Enter a validated Scruple Bech32m or legacy address for static mode.';
      return;
    }

    savingConfig = true;
    try {
      const updated = await api.updateWallet(store.id, {
        wallet_mode: mode,
        static_address: mode === 'static_address' ? staticAddress.trim() : undefined,
        low_pool_threshold: Number(lowPoolThreshold),
      });
      wallet = updated;
      staticAddress = updated.static_address ?? '';
      lowPoolThreshold = updated.low_pool_threshold;
      toast.success('Watch-only wallet configuration saved.');
      void auth.refreshStores(store.id);
    } catch (err) {
      configError = err instanceof ApiError ? err.message : 'Failed to update wallet settings.';
    } finally {
      savingConfig = false;
    }
  }

  function parseAddressLines(input: string): string[] {
    return input
      .split(/[\r\n,;]+/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0 && !s.startsWith('#'));
  }

  async function handleFileUpload(e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const file = input.files?.[0];
    if (!file) return;
    const text = await file.text();
    rawAddresses = rawAddresses.trim() ? `${rawAddresses.trim()}\n${text.trim()}` : text.trim();
    input.value = '';
  }

  async function handleBulkImport(e: SubmitEvent) {
    e.preventDefault();
    if (!store) return;
    importError = null;
    importResult = null;

    const addresses = parseAddressLines(rawAddresses);
    if (addresses.length === 0) {
      importError = 'Paste or upload at least one Scruple receiving address.';
      return;
    }

    importing = true;
    try {
      const result = await api.importAddresses(store.id, {
        addresses,
        label: importLabel.trim() || undefined,
        skip_seen_check: skipSeenCheck,
      });
      importResult = result;
      if (result.imported > 0) {
        rawAddresses = '';
        toast.success(`Imported ${result.imported} watch-only ${result.imported === 1 ? 'address' : 'addresses'}.`);
      }
      await loadWallet(store.id);
      void auth.refreshStores(store.id);
    } catch (err) {
      importError = err instanceof ApiError ? err.message : 'Address import failed.';
    } finally {
      importing = false;
    }
  }

  async function handleRetire(addressId: string) {
    if (!store) return;
    try {
      await api.retireAddress(store.id, addressId);
      toast.success('Address retired from pool.');
      await loadWallet(store.id);
      void auth.refreshStores(store.id);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Could not retire address.');
    }
  }

  const cliSnippet = $derived(
    `# Run on your offline / cold device:\nfor i in $(seq 1 50); do scruple wallet new; done\nscruple wallet list --network ${auth.network}`
  );
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">Watch-Only / Cold Wallet</h1>
      <p class="page-subtitle">Strictly non-custodial receiving addresses verified directly against your Scruple node.</p>
    </div>
  </div>

  <!-- Non-Custodial Guarantee -->
  <div class="alert alert-info">
    <div>
      <strong>Private keys never touch ScruplePay.</strong>
      <p class="text-xs" style="margin-top: 3px;">
        Scruple uses post-quantum SQIsign signatures (no xpub/view-key). Generate receiving addresses on an offline wallet, Scruple GUI, or Scruple Android and import only the public addresses here. Every imported address is checksum-verified and checked against the node's <span class="code-inline">seen_addresses</span> index so used addresses are never reused.
      </p>
    </div>
  </div>

  {#if !store}
    <div class="card card-body empty-state"><h3>No store selected</h3></div>
  {:else if error}
    <div class="alert alert-danger">{error}</div>
  {:else if loading && !wallet}
    <div class="card card-body row" style="justify-content: center; padding: 48px;">
      <span class="spinner"></span>
      <span class="muted">Loading wallet…</span>
    </div>
  {:else if wallet}
    <!-- Mode Configuration -->
    <div class="card">
      <div class="card-header">
        <div>
          <h2 style="font-size: 15px;">Receiving Mode</h2>
          <p class="text-xs muted">Choose how invoices receive watch-only payment addresses.</p>
        </div>
        <span class="badge badge-accent">Network: {auth.network}</span>
      </div>
      <div class="card-body">
        <form class="stack" onsubmit={handleSaveConfig}>
          {#if configError}
            <div class="alert alert-danger">{configError}</div>
          {/if}

          <div class="mode-grid">
            <label class="mode-option" class:mode-option-active={mode === 'address_pool'}>
              <input type="radio" name="wallet_mode" value="address_pool" bind:group={mode} />
              <div>
                <div class="row" style="gap: 8px;">
                  <strong>Address Pool</strong>
                  <span class="badge badge-success">Recommended</span>
                </div>
                <p class="text-xs muted" style="margin-top: 4px;">
                  Assigns one unique unused pre-generated address per invoice. Best privacy and unlimited concurrent checkouts with identical amounts.
                </p>
              </div>
            </label>

            <label class="mode-option" class:mode-option-active={mode === 'static_address'}>
              <input type="radio" name="wallet_mode" value="static_address" bind:group={mode} />
              <div>
                <div class="row" style="gap: 8px;">
                  <strong>Static Cold / Multisig</strong>
                  <span class="badge badge-neutral">v1 or v2</span>
                </div>
                <p class="text-xs muted" style="margin-top: 4px;">
                  Single cold address (<span class="mono">xsl1p…</span>) or native <span class="mono">v2</span> M-of-N multisig vault (<span class="mono">xsl1z…</span>). Rejects overlapping active invoices with identical amounts.
                </p>
              </div>
            </label>
          </div>

          {#if mode === 'static_address'}
            <div class="field">
              <label for="static-addr">Static Receiving Address ({auth.network})</label>
              <input
                id="static-addr"
                class="input mono"
                type="text"
                bind:value={staticAddress}
                placeholder={auth.network === 'mainnet' ? 'xsl1p... or xsl1z...' : auth.network === 'testnet' ? 'txsl1p...' : 'dxsl1p...'}
                required
              />
              <span class="field-hint">
                Accepts canonical BIP-350 Bech32m (v1 single-sig or v2 multisig) or legacy hex (<span class="mono">xsl1:...</span> / <span class="mono">xsl2:...</span>).
              </span>
            </div>
          {:else}
            <div class="field" style="max-width: 260px;">
              <label for="low-pool">Low-Pool Alert Threshold</label>
              <input
                id="low-pool"
                class="input mono"
                type="number"
                min="0"
                max="10000"
                bind:value={lowPoolThreshold}
              />
              <span class="field-hint">Warn on dashboard when available addresses fall at or below this count.</span>
            </div>
          {/if}

          <div class="row" style="justify-content: flex-end;">
            <button type="submit" class="btn btn-primary" disabled={savingConfig}>
              {savingConfig ? 'Saving…' : 'Save Wallet Mode'}
            </button>
          </div>
        </form>
      </div>
    </div>

    <!-- Pool Stats + Bulk Import -->
    <div class="wallet-grid">
      <!-- Bulk Import Form -->
      <div class="card">
        <div class="card-header">
          <div>
            <h2 style="font-size: 15px;">Bulk Import Watch-Only Addresses</h2>
            <p class="text-xs muted">One address per line, comma-separated, or upload a CSV/TXT export.</p>
          </div>
          <label class="btn btn-sm" style="cursor: pointer;">
            Upload File
            <input type="file" accept=".txt,.csv,text/plain" style="display: none;" onchange={handleFileUpload} />
          </label>
        </div>

        <div class="card-body stack">
          <div>
            <div class="row" style="justify-content: space-between; margin-bottom: 6px;">
              <span class="text-xs muted" style="font-weight: 600;">Generate addresses offline</span>
              <CopyButton text={cliSnippet} label="Copy CLI" size="xs" />
            </div>
            <pre class="code-block">{cliSnippet}</pre>
          </div>

          <form class="stack" onsubmit={handleBulkImport}>
            {#if importError}
              <div class="alert alert-danger">{importError}</div>
            {/if}

            <div class="field">
              <label for="bulk-addrs">Receiving Addresses</label>
              <textarea
                id="bulk-addrs"
                class="textarea mono"
                rows={6}
                bind:value={rawAddresses}
                placeholder={auth.network === 'mainnet' ? 'xsl1p...\nxsl1p...\nxsl1z...' : `${auth.network === 'testnet' ? 'txsl' : 'dxsl'}1p...\n${auth.network === 'testnet' ? 'txsl' : 'dxsl'}1p...`}
              ></textarea>
            </div>

            <div class="form-grid">
              <div class="field">
                <label for="import-label">Batch Label <span class="muted">(optional)</span></label>
                <input id="import-label" class="input" type="text" bind:value={importLabel} placeholder="Cold Ledger Batch #1" />
              </div>

              <div class="field" style="justify-content: center; padding-top: 18px;">
                <label class="row text-xs" style="cursor: pointer;">
                  <input type="checkbox" bind:checked={skipSeenCheck} />
                  <span>Skip on-chain <span class="mono">seen_addresses</span> check (only if node is offline)</span>
                </label>
              </div>
            </div>

            <div class="row" style="justify-content: flex-end;">
              <button type="submit" class="btn btn-primary" disabled={importing}>
                {importing ? 'Validating & Importing…' : 'Validate & Import Addresses'}
              </button>
            </div>
          </form>

          {#if importResult}
            <div class="import-summary">
              <div class="row-wrap" style="gap: 12px;">
                <span class="badge badge-success">{importResult.imported} imported</span>
                <span class="badge badge-neutral">{importResult.skipped_duplicate} duplicates</span>
                <span class="badge badge-warning">{importResult.skipped_used_on_chain} already used on-chain</span>
                {#if importResult.invalid.length > 0}
                  <span class="badge badge-danger">{importResult.invalid.length} invalid</span>
                {/if}
              </div>

              {#if importResult.invalid.length > 0}
                <div class="invalid-list">
                  {#each importResult.invalid as item (item.address + item.reason)}
                    <div class="invalid-row text-xs">
                      <span class="mono">{truncateMiddle(item.address, 18, 10)}</span>
                      <span style="color: var(--danger);">{item.reason}</span>
                    </div>
                  {/each}
                </div>
              {/if}
            </div>
          {/if}
        </div>
      </div>

      <!-- Pool Health Summary -->
      <div class="card card-body stack" style="align-self: start;">
        <h2 style="font-size: 15px;">Address Pool Health</h2>
        {#if wallet.low_pool_warning && wallet.wallet_mode === 'address_pool'}
          <div class="alert alert-warning text-xs">
            Available pool ({wallet.counts.available}) is at or below alert threshold ({wallet.low_pool_threshold}).
          </div>
        {/if}
        <div class="pool-stat-list">
          <div class="pool-stat">
            <span class="text-sm muted">Available</span>
            <span class="pool-num tabular" style="color: var(--success);">{wallet.counts.available}</span>
          </div>
          <div class="pool-stat">
            <span class="text-sm muted">Assigned to Invoices</span>
            <span class="pool-num tabular">{wallet.counts.assigned}</span>
          </div>
          <div class="pool-stat">
            <span class="text-sm muted">Retired</span>
            <span class="pool-num tabular muted">{wallet.counts.retired}</span>
          </div>
          <div class="pool-stat">
            <span class="text-sm muted">Alert Threshold</span>
            <span class="pool-num tabular">{wallet.low_pool_threshold}</span>
          </div>
        </div>
      </div>
    </div>

    <!-- Address Pool Table -->
    <div class="card">
      <div class="card-header">
        <div>
          <h2 style="font-size: 15px;">Imported Addresses ({filteredAddresses.length})</h2>
          <p class="text-xs muted">Showing recent pool inventory and invoice assignments.</p>
        </div>
        <select class="select" style="width: auto;" bind:value={addrStatusFilter} aria-label="Filter addresses">
          <option value="all">All statuses</option>
          <option value="available">Available</option>
          <option value="assigned">Assigned</option>
          <option value="retired">Retired</option>
        </select>
      </div>

      {#if filteredAddresses.length === 0}
        <div class="empty-state">
          <p class="text-sm">No addresses in this view yet.</p>
        </div>
      {:else}
        <div class="table-wrap">
          <table class="data-table">
            <thead>
              <tr>
                <th>Address</th>
                <th>Type</th>
                <th>Label</th>
                <th>Status</th>
                <th>Invoice</th>
                <th>Added</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {#each filteredAddresses as addr (addr.id)}
                <tr>
                  <td class="mono text-xs" title={addr.address}>
                    {truncateMiddle(addr.address, 14, 10)}
                  </td>
                  <td class="text-xs">
                    <span class="badge badge-neutral">v{addr.addr_version} {addr.addr_version === 2 ? 'Multisig' : 'Single'}</span>
                  </td>
                  <td class="text-xs muted">{addr.label || '—'}</td>
                  <td><StatusBadge status={addr.status} /></td>
                  <td class="mono text-xs">
                    {#if addr.assigned_invoice_id}
                      <a
                        href={`/admin/invoices/${addr.assigned_invoice_id}`}
                        onclick={(e) => {
                          e.preventDefault();
                          if (addr.assigned_invoice_id) {
                            router.navigate(`/admin/invoices/${addr.assigned_invoice_id}`);
                          }
                        }}
                      >
                        {addr.assigned_invoice_id}
                      </a>
                    {:else}
                      —
                    {/if}
                  </td>
                  <td class="text-xs muted">{formatDateTime(addr.created_at)}</td>
                  <td style="text-align: right;">
                    <div class="row" style="justify-content: flex-end; gap: 6px;">
                      <CopyButton text={addr.address} label="Copy" size="xs" />
                      {#if addr.status === 'available'}
                        <button
                          type="button"
                          class="btn btn-danger-outline btn-xs"
                          onclick={() => handleRetire(addr.id)}
                        >
                          Retire
                        </button>
                      {/if}
                    </div>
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
  .mode-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 12px;
  }

  @media (max-width: 720px) {
    .mode-grid {
      grid-template-columns: 1fr;
    }
  }

  .mode-option {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 14px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    cursor: pointer;
    transition: border-color 0.12s ease, background-color 0.12s ease;
  }

  .mode-option input {
    margin-top: 3px;
  }

  .mode-option-active {
    border-color: var(--accent);
    background: var(--accent-soft);
  }

  .wallet-grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 280px;
    gap: 16px;
  }

  @media (max-width: 880px) {
    .wallet-grid {
      grid-template-columns: 1fr;
    }
  }

  .pool-stat-list {
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .pool-stat {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 0;
    border-bottom: 1px solid var(--border);
  }

  .pool-stat:last-child {
    border-bottom: none;
  }

  .pool-num {
    font-size: 18px;
    font-weight: 700;
  }

  .import-summary {
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    padding: 12px 14px;
    background: var(--surface-hover);
  }

  .invalid-list {
    margin-top: 10px;
    padding-top: 10px;
    border-top: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: 180px;
    overflow-y: auto;
  }

  .invalid-row {
    display: flex;
    justify-content: space-between;
    gap: 12px;
  }
</style>
