<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatDateTime, truncateMiddle } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import type {
    AddressImportResult,
    EcashTransactionResponse,
    EcashWalletOverview,
    HotWalletCreateResponse,
    HotWalletImportResponse,
    WalletBalance,
    WalletMode,
    WalletReceiveResponse,
    WalletSummary,
    WalletTransaction,
  } from '../lib/types';
  import CopyButton from '../components/CopyButton.svelte';
  import MnemonicBackupModal from '../components/MnemonicBackupModal.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';
  import EcashBalanceCards from '../components/wallet/EcashBalanceCards.svelte';
  import EcashMintsPanel from '../components/wallet/EcashMintsPanel.svelte';
  import EcashReceivePanel from '../components/wallet/EcashReceivePanel.svelte';
  import EcashSendMeltPanel from '../components/wallet/EcashSendMeltPanel.svelte';
  import EcashTransactionsTable from '../components/wallet/EcashTransactionsTable.svelte';
  import HotWalletSetup from '../components/wallet/HotWalletSetup.svelte';
  import WalletBalanceCards from '../components/wallet/WalletBalanceCards.svelte';
  import WalletReceivePanel from '../components/wallet/WalletReceivePanel.svelte';
  import WalletSendPanel from '../components/wallet/WalletSendPanel.svelte';
  import WalletTransactionsTable from '../components/wallet/WalletTransactionsTable.svelte';

  // Top-level wallet tab: Ecash Wallet is the DEFAULT active tab
  let activeTab = $state<'ecash' | 'onchain'>('ecash');

  // Ecash wallet state
  let ecashOverview = $state<EcashWalletOverview | null>(null);
  let ecashTxs = $state<EcashTransactionResponse[]>([]);
  let ecashLoading = $state(true);
  let ecashError = $state<string | null>(null);

  // One-time Ecash mnemonic backup modal (kept at page root so store refreshes never wipe it)
  let revealedEcashMnemonic = $state<string | null>(null);

  // Shared consolidate / migrate busy states (passed to EcashBalanceCards & EcashMintsPanel)
  let consolidatingFed = $state<string | null>(null);
  let migratingFed = $state<string | null>(null);

  // Monotonic request counters to prevent slow Store A responses overwriting Store B
  let ecashReqSeq = 0;
  let walletReqSeq = 0;
  let hotReqSeq = 0;

  // On-chain wallet state
  let wallet = $state<WalletSummary | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

  // Store-level role checks (global admins always allowed)
  let isStoreOwner = $state(false);
  let isStoreManager = $state(false);
  const canManageWallet = $derived(auth.isAdmin || isStoreOwner);
  const canReceiveEcash = $derived(auth.isAdmin || isStoreOwner || isStoreManager);

  // On-chain mode config form
  let mode = $state<WalletMode>('address_pool');
  let staticAddress = $state('');
  let lowPoolThreshold = $state(20);
  let savingConfig = $state(false);
  let configError = $state<string | null>(null);

  // Hot wallet operational data
  let balance = $state<WalletBalance | null>(null);
  let receiveData = $state<WalletReceiveResponse | null>(null);
  let transactions = $state<WalletTransaction[]>([]);
  let hotDataLoading = $state(false);
  let hotDataError = $state<string | null>(null);
  let confirmingBackup = $state(false);

  // One-time 24-word Hot Wallet mnemonic backup modal
  let revealedWallet = $state<HotWalletCreateResponse | null>(null);
  let modalConfirmingBackup = $state(false);
  let modalBackupError = $state<string | null>(null);

  // Bulk import form (watch-only)
  let rawAddresses = $state('');
  let importLabel = $state('');
  let skipSeenCheck = $state(false);
  let importing = $state(false);
  let importError = $state<string | null>(null);
  let importResult = $state<AddressImportResult | null>(null);

  // Address filter (watch-only)
  let addrStatusFilter = $state<'all' | 'available' | 'assigned' | 'retired'>('all');

  const store = $derived(auth.activeStore);
  // Primitive storeId so auth.refreshStores() object refreshes NEVER re-trigger $effect or wipe modals
  const storeId = $derived(auth.activeStore?.id ?? null);

  const filteredAddresses = $derived.by(() => {
    if (!wallet) return [];
    if (addrStatusFilter === 'all') return wallet.addresses;
    return wallet.addresses.filter((a) => a.status === addrStatusFilter);
  });

  const isHotWalletActive = $derived(
    Boolean(wallet && wallet.wallet_mode === 'hot_wallet' && wallet.hot_wallet_initialized)
  );

  // Respect optional ?tab=onchain or ?tab=ecash query parameter
  $effect(() => {
    const params = new URLSearchParams(router.search);
    const tabParam = params.get('tab');
    if (tabParam === 'onchain' || tabParam === 'ecash') {
      activeTab = tabParam;
      router.navigate('/admin/wallet', { replace: true });
    }
  });

  async function loadEcashData(id: string) {
    const seq = ++ecashReqSeq;
    ecashLoading = true;
    ecashError = null;
    try {
      const [ov, txs] = await Promise.all([
        api.getEcashOverview(id),
        api.listEcashTransactions(id).catch(() => [] as EcashTransactionResponse[]),
      ]);
      if (seq !== ecashReqSeq) return;
      ecashOverview = ov;
      ecashTxs = txs;
    } catch (err) {
      if (seq !== ecashReqSeq) return;
      ecashError = err instanceof ApiError ? err.message : 'Failed to load ecash wallet.';
    } finally {
      if (seq === ecashReqSeq) {
        ecashLoading = false;
      }
    }
  }

  async function loadHotWalletData(id: string) {
    const seq = ++hotReqSeq;
    hotDataLoading = true;
    hotDataError = null;
    try {
      const [bal, recv, txs] = await Promise.all([
        api.getWalletBalance(id),
        api.getWalletReceive(id),
        api.listWalletTransactions(id),
      ]);
      if (seq !== hotReqSeq) return;
      balance = bal;
      receiveData = recv;
      transactions = txs;
    } catch (err) {
      if (seq !== hotReqSeq) return;
      hotDataError =
        err instanceof ApiError ? err.message : 'Failed to load hot wallet balance and history.';
    } finally {
      if (seq === hotReqSeq) {
        hotDataLoading = false;
      }
    }
  }

  async function loadWallet(id: string, preserveSelectedMode = false) {
    const seq = ++walletReqSeq;
    loading = true;
    error = null;
    try {
      const [w, members] = await Promise.all([
        api.getWallet(id),
        auth.isAdmin ? Promise.resolve(null) : api.listStoreMembers(id).catch(() => null),
      ]);
      if (seq !== walletReqSeq) return;
      wallet = w;
      if (!preserveSelectedMode) {
        mode = w.wallet_mode;
      }
      staticAddress = w.static_address ?? '';
      lowPoolThreshold = w.low_pool_threshold;

      if (auth.isAdmin) {
        isStoreOwner = true;
        isStoreManager = true;
      } else if (members && auth.user) {
        const me = members.find((m) => m.user_id === auth.user?.id);
        isStoreOwner = me?.role === 'owner';
        isStoreManager = me?.role === 'manager' || me?.role === 'owner';
      } else {
        isStoreOwner = false;
        isStoreManager = false;
      }

      if (w.wallet_mode === 'hot_wallet' && w.hot_wallet_initialized) {
        void loadHotWalletData(id);
      } else {
        ++hotReqSeq;
        balance = null;
        receiveData = null;
        transactions = [];
        hotDataLoading = false;
        hotDataError = null;
      }
    } catch (err) {
      if (seq !== walletReqSeq) return;
      error = err instanceof ApiError ? err.message : 'Failed to load wallet configuration.';
    } finally {
      if (seq === walletReqSeq) {
        loading = false;
      }
    }
  }

  $effect(() => {
    const id = storeId;
    // Invalidate any in-flight loads from the previous store and reset state synchronously
    ++ecashReqSeq;
    ++walletReqSeq;
    ++hotReqSeq;

    ecashOverview = null;
    ecashTxs = [];
    ecashError = null;
    wallet = null;
    error = null;
    balance = null;
    receiveData = null;
    transactions = [];
    hotDataLoading = false;
    hotDataError = null;
    isStoreOwner = false;
    isStoreManager = false;
    importResult = null;
    importError = null;
    configError = null;
    rawAddresses = '';
    importLabel = '';
    addrStatusFilter = 'all';
    consolidatingFed = null;
    migratingFed = null;
    revealedEcashMnemonic = null;
    revealedWallet = null;
    modalBackupError = null;

    if (id) {
      void loadEcashData(id);
      void loadWallet(id);
    } else {
      ecashLoading = false;
      loading = false;
    }
  });

  function handleEcashMutated() {
    if (!storeId) return;
    void loadEcashData(storeId);
    void auth.refreshStores(storeId);
  }

  function handleEcashMnemonic(mnemonic: string) {
    revealedEcashMnemonic = mnemonic;
  }

  async function handleConsolidateEcash(federationId: string, mintName: string) {
    const id = storeId;
    if (!id) return;
    consolidatingFed = federationId;
    try {
      const res = await api.consolidateEcashNotes(id, federationId);
      if (storeId !== id) return;
      toast.success(
        `Consolidated ${res.inputs_merged} notes on ${mintName} into ${res.output_xsl} XSL (fee: ${res.fee_grains} gr).`
      );
      handleEcashMutated();
    } catch (err) {
      if (storeId !== id) return;
      toast.error(err instanceof ApiError ? err.message : 'Note consolidation failed.');
    } finally {
      if (consolidatingFed === federationId) {
        consolidatingFed = null;
      }
    }
  }

  async function handleMigrateEcash(federationId: string, mintName: string) {
    const id = storeId;
    if (!id) return;
    migratingFed = federationId;
    try {
      const res = await api.migrateEcashNotes(id, federationId);
      if (storeId !== id) return;
      toast.success(
        `Migrated ${res.migrated_notes} retired ${res.migrated_notes === 1 ? 'note' : 'notes'} (${res.migrated_xsl} XSL) on ${mintName}.`
      );
      handleEcashMutated();
    } catch (err) {
      if (storeId !== id) return;
      toast.error(err instanceof ApiError ? err.message : 'Retired-tree migration failed.');
    } finally {
      if (migratingFed === federationId) {
        migratingFed = null;
      }
    }
  }

  async function handleSaveConfig(e: SubmitEvent) {
    e.preventDefault();
    if (!storeId) return;
    configError = null;

    if (mode === 'static_address' && !staticAddress.trim()) {
      configError = 'Enter a validated Scruple Bech32m or legacy address for static mode.';
      return;
    }
    if (mode === 'hot_wallet' && !wallet?.hot_wallet_initialized) {
      configError = 'Create or import a hot wallet below before activating Hot Wallet mode.';
      return;
    }

    savingConfig = true;
    try {
      const updated = await api.updateWallet(storeId, {
        wallet_mode: mode,
        static_address: mode === 'static_address' ? staticAddress.trim() : undefined,
        low_pool_threshold: mode === 'address_pool' ? Number(lowPoolThreshold) : undefined,
      });
      wallet = updated;
      mode = updated.wallet_mode;
      staticAddress = updated.static_address ?? '';
      lowPoolThreshold = updated.low_pool_threshold;
      toast.success('On-chain wallet configuration saved.');
      if (updated.wallet_mode === 'hot_wallet' && updated.hot_wallet_initialized) {
        void loadHotWalletData(storeId);
      }
      void auth.refreshStores(storeId);
    } catch (err) {
      configError = err instanceof ApiError ? err.message : 'Failed to update wallet settings.';
    } finally {
      savingConfig = false;
    }
  }

  async function handleHotWalletCreated(res: HotWalletCreateResponse) {
    revealedWallet = res;
    modalBackupError = null;
    if (storeId) {
      await loadWallet(storeId);
      void auth.refreshStores(storeId);
    }
  }

  async function handleHotWalletImported(_res: HotWalletImportResponse) {
    if (storeId) {
      await loadWallet(storeId);
      void auth.refreshStores(storeId);
    }
  }

  async function handleConfirmMnemonicModal() {
    if (!storeId) return;
    modalBackupError = null;
    modalConfirmingBackup = true;
    try {
      await api.confirmHotWalletBackup(storeId);
      revealedWallet = null;
      toast.success('24-word recovery phrase backup confirmed.');
      await loadWallet(storeId);
    } catch (err) {
      modalBackupError =
        err instanceof ApiError ? err.message : 'Failed to confirm backup status.';
    } finally {
      modalConfirmingBackup = false;
    }
  }

  async function handleMarkBackedUpBanner() {
    if (!storeId) return;
    confirmingBackup = true;
    try {
      await api.confirmHotWalletBackup(storeId);
      toast.success('Hot wallet marked as backed up.');
      await loadWallet(storeId);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to confirm backup.');
    } finally {
      confirmingBackup = false;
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
    if (!storeId) return;
    importError = null;
    importResult = null;

    const addresses = parseAddressLines(rawAddresses);
    if (addresses.length === 0) {
      importError = 'Paste or upload at least one Scruple receiving address.';
      return;
    }

    importing = true;
    try {
      const result = await api.importAddresses(storeId, {
        addresses,
        label: importLabel.trim() || undefined,
        skip_seen_check: skipSeenCheck,
      });
      importResult = result;
      if (result.imported > 0) {
        rawAddresses = '';
        toast.success(
          `Imported ${result.imported} watch-only ${result.imported === 1 ? 'address' : 'addresses'}.`
        );
      }
      await loadWallet(storeId, true);
      void auth.refreshStores(storeId);
    } catch (err) {
      importError = err instanceof ApiError ? err.message : 'Address import failed.';
    } finally {
      importing = false;
    }
  }

  async function handleRetire(addressId: string) {
    if (!storeId) return;
    try {
      await api.retireAddress(storeId, addressId);
      toast.success('Address retired from pool.');
      await loadWallet(storeId, true);
      void auth.refreshStores(storeId);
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
      <h1 class="page-title">Store Wallet</h1>
      <p class="page-subtitle">
        Manage instant post-quantum Ecash mints (default checkout rail) and on-chain Scruple addresses.
      </p>
    </div>
    {#if store}
      <div class="row-wrap">
        <span class="badge badge-accent">Network: {auth.network}</span>
        {#if store.default_payment_method === 'ecash'}
          <span class="badge badge-success">Default: Ecash (Instant)</span>
        {:else}
          <span class="badge badge-info">Default: On-Chain XSL</span>
        {/if}
      </div>
    {/if}
  </div>

  {#if !store || !storeId}
    <div class="card card-body empty-state"><h3>No store selected</h3></div>
  {:else}
    <!-- Top-Level Segmented Tabs: Ecash Wallet (Default) | On-Chain Wallet -->
    <div class="wallet-tabs" role="tablist" aria-label="Wallet sections">
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'ecash'}
        class="wallet-tab"
        class:wallet-tab-active={activeTab === 'ecash'}
        onclick={() => { activeTab = 'ecash'; }}
      >
        <span>Ecash Wallet</span>
        <span class="badge badge-accent" style="height: 19px; font-size: 10.5px;">
          {store.default_payment_method === 'ecash' ? 'Default' : 'Instant'}
        </span>
        {#if ecashOverview}
          <span class="mono text-xs muted tabular">{ecashOverview.total_balance_xsl} XSL</span>
        {/if}
      </button>

      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'onchain'}
        class="wallet-tab"
        class:wallet-tab-active={activeTab === 'onchain'}
        onclick={() => { activeTab = 'onchain'; }}
      >
        <span>On-Chain Wallet</span>
        {#if wallet}
          <span class="badge badge-neutral" style="height: 19px; font-size: 10.5px;">
            {wallet.wallet_mode === 'hot_wallet'
              ? 'Hot Wallet'
              : wallet.wallet_mode === 'static_address'
                ? 'Static Cold'
                : `Pool (${wallet.counts.available})`}
          </span>
        {/if}
      </button>
    </div>

    <!-- ================================================================ -->
    <!-- TAB 1: ECASH WALLET (DEFAULT)                                    -->
    <!-- ================================================================ -->
    {#if activeTab === 'ecash'}
      {#if ecashError}
        <div class="alert alert-danger">{ecashError}</div>
      {:else if ecashLoading && !ecashOverview}
        <div class="card card-body row" style="justify-content: center; padding: 48px;">
          <span class="spinner"></span>
          <span class="muted">Loading ecash wallet…</span>
        </div>
      {:else if ecashOverview}
        <EcashBalanceCards
          overview={ecashOverview}
          loading={ecashLoading}
          canManage={canManageWallet}
          {consolidatingFed}
          {migratingFed}
          onrefresh={() => loadEcashData(storeId)}
          onconsolidate={handleConsolidateEcash}
          onmigrate={handleMigrateEcash}
        />

        <EcashMintsPanel
          {storeId}
          overview={ecashOverview}
          canManage={canManageWallet}
          canSync={canReceiveEcash}
          {consolidatingFed}
          {migratingFed}
          onmutated={handleEcashMutated}
          onmnemonic={handleEcashMnemonic}
          onconsolidate={handleConsolidateEcash}
          onmigrate={handleMigrateEcash}
        />

        <div class="hot-ops-grid">
          <EcashReceivePanel
            {storeId}
            hasMints={ecashOverview.mints.some((m) => m.enabled)}
            canReceive={canReceiveEcash}
            onreceived={handleEcashMutated}
          />

          <EcashSendMeltPanel
            {storeId}
            mints={ecashOverview.mints}
            canManage={canManageWallet}
            totpEnabled={ecashOverview.totp_enabled}
            onmutated={handleEcashMutated}
          />
        </div>

        <EcashTransactionsTable
          transactions={ecashTxs}
          loading={ecashLoading}
          onrefresh={() => loadEcashData(storeId)}
        />
      {/if}

    <!-- ================================================================ -->
    <!-- TAB 2: ON-CHAIN WALLET                                           -->
    <!-- ================================================================ -->
    {:else}
      {#if error}
        <div class="alert alert-danger">{error}</div>
      {:else if loading && !wallet}
        <div class="card card-body row" style="justify-content: center; padding: 48px;">
          <span class="spinner"></span>
          <span class="muted">Loading on-chain wallet…</span>
        </div>
      {:else if wallet}
        <!-- Mode Selector Card -->
        <div class="card">
          <div class="card-header">
            <div>
              <h2 style="font-size: 15px;">On-Chain Wallet Mode</h2>
              <p class="text-xs muted">
                Select how on-chain XSL invoices receive addresses and whether this store manages spendable L1 funds.
              </p>
            </div>
            <div class="row" style="gap: 6px;">
              {#if wallet.wallet_mode === 'hot_wallet'}
                <span class="badge badge-warning">Hot Wallet Active</span>
              {:else}
                <span class="badge badge-success">Watch-Only · Zero Keys</span>
              {/if}
              {#if wallet.hot_wallet_initialized && wallet.wallet_mode !== 'hot_wallet'}
                <span class="badge badge-neutral">Hot wallet initialized (inactive)</span>
              {/if}
            </div>
          </div>
          <div class="card-body">
            <form class="stack" onsubmit={handleSaveConfig}>
              {#if configError}
                <div class="alert alert-danger">{configError}</div>
              {/if}

              <div class="mode-grid">
                <!-- Watch-Only Address Pool -->
                <label class="mode-option" class:mode-option-active={mode === 'address_pool'}>
                  <input type="radio" name="wallet_mode" value="address_pool" bind:group={mode} />
                  <div class="mode-content">
                    <div class="row-wrap" style="gap: 6px;">
                      <strong>Address Pool</strong>
                      <span class="badge badge-success">Recommended</span>
                    </div>
                    <div class="mode-tag text-xs">Watch-Only · Zero private keys on server</div>
                    <p class="text-xs muted" style="margin-top: 4px;">
                      Assigns one unique pre-generated offline address per invoice. Best privacy, cold custody, and unlimited concurrent checkouts.
                    </p>
                  </div>
                </label>

                <!-- Watch-Only Static / v2 Multisig -->
                <label class="mode-option" class:mode-option-active={mode === 'static_address'}>
                  <input type="radio" name="wallet_mode" value="static_address" bind:group={mode} />
                  <div class="mode-content">
                    <div class="row-wrap" style="gap: 6px;">
                      <strong>Static Cold / Multisig</strong>
                      <span class="badge badge-neutral">v1 or v2</span>
                    </div>
                    <div class="mode-tag text-xs">Watch-Only · Zero private keys on server</div>
                    <p class="text-xs muted" style="margin-top: 4px;">
                      Single cold address (<span class="mono">xsl1p…</span>) or native <span class="mono">v2</span> M-of-N multisig vault (<span class="mono">xsl1z…</span>). Rejects overlapping identical invoice amounts.
                    </p>
                  </div>
                </label>

                <!-- Optional HD Hot Wallet -->
                <label class="mode-option" class:mode-option-active={mode === 'hot_wallet'}>
                  <input type="radio" name="wallet_mode" value="hot_wallet" bind:group={mode} />
                  <div class="mode-content">
                    <div class="row-wrap" style="gap: 6px;">
                      <strong>Hot Wallet (HD)</strong>
                      <span class="badge badge-warning">2FA to Send</span>
                    </div>
                    <div class="mode-tag mode-tag-hot text-xs">AES-256-GCM encrypted seed on server</div>
                    <p class="text-xs muted" style="margin-top: 4px;">
                      Auto-derives unique SQIsign invoice addresses on demand with built-in Send, Receive &amp; Balance. Use Watch-Only for cold storage.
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
              {:else if mode === 'address_pool'}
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
              {:else if mode === 'hot_wallet' && wallet.hot_wallet_initialized}
                <div class="alert alert-warning text-xs">
                  <div>
                    <strong>Hot Wallet security note:</strong> The store's HD master seed is AES-256-GCM encrypted at rest on this server. Every outgoing send requires a live 6-digit 2FA authenticator code. Sweep excess balances to a cold Watch-Only address regularly.
                  </div>
                </div>
              {/if}

              {#if !(mode === 'hot_wallet' && !wallet.hot_wallet_initialized)}
                <div class="row" style="justify-content: flex-end;">
                  <button type="submit" class="btn btn-primary" disabled={savingConfig}>
                    {savingConfig ? 'Saving…' : 'Save Wallet Mode'}
                  </button>
                </div>
              {/if}
            </form>
          </div>
        </div>

        <!-- Hot Wallet Setup (when user selects Hot Wallet and none is initialized yet) -->
        {#if mode === 'hot_wallet' && !wallet.hot_wallet_initialized}
          <HotWalletSetup
            {storeId}
            canManage={canManageWallet}
            oncreated={handleHotWalletCreated}
            onimported={handleHotWalletImported}
          />
        {/if}

        <!-- Active Hot Wallet Management Interface -->
        {#if isHotWalletActive}
          {#if hotDataError}
            <div class="alert alert-danger">{hotDataError}</div>
          {/if}

          <WalletBalanceCards
            {balance}
            loading={hotDataLoading}
            backedUp={wallet.hot_wallet_backed_up}
            {confirmingBackup}
            canManage={canManageWallet}
            onrefresh={() => loadHotWalletData(storeId)}
            onconfirmbackup={handleMarkBackedUpBanner}
          />

          <div class="hot-ops-grid">
            <WalletReceivePanel
              {storeId}
              receive={receiveData}
              loading={hotDataLoading}
              canManage={canManageWallet}
              ongenerated={() => {
                void loadHotWalletData(storeId);
                void loadWallet(storeId, true);
              }}
            />

            <WalletSendPanel
              {storeId}
              {balance}
              canManage={canManageWallet}
              onsent={() => {
                void loadHotWalletData(storeId);
              }}
            />
          </div>

          <WalletTransactionsTable
            {transactions}
            loading={hotDataLoading}
            onrefresh={() => loadHotWalletData(storeId)}
          />
        {/if}

        <!-- Watch-Only Sections -->
        {#if wallet.wallet_mode !== 'hot_wallet'}
          <div class="alert alert-info">
            <div>
              <strong>Zero private keys on server (Watch-Only Mode).</strong>
              <p class="text-xs" style="margin-top: 3px;">
                Scruple uses post-quantum SQIsign signatures (no xpub/view-key). Generate receiving addresses on an offline wallet, Scruple GUI, or Scruple Android and import only the public addresses here. Every imported address is checksum-verified and checked against the node's <span class="code-inline">seen_addresses</span> index so used addresses are never reused.
              </p>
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
      {/if}
    {/if}
  {/if}
</div>

<!-- One-Time Ecash Wallet Mnemonic Backup Modal -->
<MnemonicBackupModal
  open={revealedEcashMnemonic !== null}
  mnemonic={revealedEcashMnemonic}
  title="Back Up Your Ecash Wallet Recovery Phrase"
  subtitle="Shown ONCE when your store's SIP-0002 ecash wallet is initialized. Save it offline to recover notes from connected mints."
  warningLabel="Important:"
  warningText="This recovery phrase deterministically derives all ecash note secrets for this store. ScruplePay will not display it again after you close this dialog."
  copyLabel="Copy Recovery Phrase"
  ackStrong="I have saved my ecash recovery phrase offline."
  ackSuffix="I understand it will not be shown again."
  confirmLabel="I Saved It — Continue"
  onconfirm={() => {
    revealedEcashMnemonic = null;
    toast.success('Ecash recovery phrase backup acknowledged.');
  }}
/>

<!-- One-Time 24-Word Hot Wallet Mnemonic Backup Modal -->
<MnemonicBackupModal
  open={revealedWallet !== null}
  mnemonic={revealedWallet?.mnemonic ?? null}
  title="Back Up Your 24-Word Recovery Phrase"
  subtitle="Shown ONCE and never stored on the server. Write all 24 words down in order and keep them offline."
  warningLabel="Critical:"
  warningText="Anyone with these 24 words can spend all funds in this hot wallet. ScruplePay does not store this phrase — once you close this dialog, it cannot be recovered."
  metaLabel="First Receive Address (#0):"
  metaMonoValue={revealedWallet ? truncateMiddle(revealedWallet.first_address, 14, 10) : undefined}
  copyLabel="Copy 24 Words"
  ackStrong="I have written down my 24-word recovery phrase offline."
  ackSuffix="I understand ScruplePay will never display it again."
  confirmLabel="Confirm Backup & Continue"
  confirmBusyLabel="Confirming…"
  busy={modalConfirmingBackup}
  error={modalBackupError}
  onconfirm={handleConfirmMnemonicModal}
/>

<style>
  .wallet-tabs {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
    padding: 5px;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius);
    box-shadow: var(--shadow-xs);
  }

  @media (max-width: 600px) {
    .wallet-tabs {
      grid-template-columns: 1fr;
    }
  }

  .wallet-tab {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    gap: 8px;
    min-height: 42px;
    padding: 8px 14px;
    border-radius: var(--radius-sm);
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-secondary);
    font-family: inherit;
    font-size: 13.5px;
    font-weight: 600;
    cursor: pointer;
    transition: all 0.14s ease;
  }

  .wallet-tab:hover:not(.wallet-tab-active) {
    background: var(--surface-subtle);
    color: var(--text);
  }

  .wallet-tab-active {
    background: var(--accent-soft);
    border-color: var(--accent-border);
    color: var(--text);
  }

  .mode-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 12px;
  }

  @media (max-width: 920px) {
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
    flex-shrink: 0;
  }

  .mode-content {
    min-width: 0;
  }

  .mode-tag {
    margin-top: 4px;
    font-weight: 600;
    color: var(--success);
  }

  .mode-tag-hot {
    color: var(--warning);
  }

  .mode-option-active {
    border-color: var(--accent);
    background: var(--accent-soft);
  }

  .hot-ops-grid {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: 16px;
    align-items: stretch;
  }

  @media (max-width: 980px) {
    .hot-ops-grid {
      grid-template-columns: 1fr;
    }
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
