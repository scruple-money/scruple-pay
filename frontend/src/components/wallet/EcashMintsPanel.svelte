<script lang="ts">
  import { untrack } from 'svelte';
  import { api, ApiError } from '../../lib/api';
  import {
    formatGrainsAsXsl,
    formatRelativeTime,
    parseXslToGrains,
    truncateMiddle,
  } from '../../lib/format';
  import { toast } from '../../lib/toast.svelte';
  import type { EcashMintSummary, EcashWalletOverview } from '../../lib/types';
  import CopyButton from '../CopyButton.svelte';
  import Modal from '../Modal.svelte';
  import StatusBadge from '../StatusBadge.svelte';

  interface Props {
    storeId: string;
    overview: EcashWalletOverview;
    canManage: boolean;
    canSync: boolean;
    consolidatingFed: string | null;
    migratingFed: string | null;
    onmutated: () => void;
    onmnemonic: (mnemonic: string) => void;
    onconsolidate: (federationId: string, mintName: string) => void;
    onmigrate: (federationId: string, mintName: string) => void;
  }

  let {
    storeId,
    overview,
    canManage,
    canSync,
    consolidatingFed,
    migratingFed,
    onmutated,
    onmnemonic,
    onconsolidate,
    onmigrate,
  }: Props = $props();

  type TotpMintAction =
    | { kind: 'toggle'; mint: EcashMintSummary }
    | { kind: 'primary'; mint: EcashMintSummary }
    | { kind: 'delete'; mint: EcashMintSummary };

  // Connect mint form
  let showAddForm = $state(false);
  let mintUrlsInput = $state('');
  let mintName = $state('');
  let softCapXsl = $state('10000');
  let makePrimary = $state(true);
  let addTotp = $state('');
  let addingMint = $state(false);
  let addError = $state<string | null>(null);
  let prefilledForStore = $state<string | null>(null);
  let didPrefillDefault = $state(false);

  // Optional wallet init / mnemonic restore when not yet initialized
  let showRestoreInit = $state(false);
  let restoreMnemonic = $state('');
  let initTotp = $state('');
  let initializingWallet = $state(false);
  let initError = $state<string | null>(null);

  // Per-mint action state
  let busyFed = $state<string | null>(null);
  let editingMint = $state<EcashMintSummary | null>(null);
  let editName = $state('');
  let editSoftCapXsl = $state('');
  let editTotp = $state('');
  let editSaving = $state(false);
  let editError = $state<string | null>(null);

  // 2FA confirmation modal for custody-altering quick actions (enable/disable/primary/remove)
  let pendingTotpAction = $state<TotpMintAction | null>(null);
  let actionTotp = $state('');
  let actionSubmitting = $state(false);
  let actionError = $state<string | null>(null);

  const defaultMintText = $derived.by(() => {
    if (overview.default_mint_urls && overview.default_mint_urls.length > 0) {
      return overview.default_mint_urls.join('\n');
    }
    return overview.default_mint_url ?? '';
  });

  // Pre-fill default mint URL(s) once per store without refilling if the user clears the textarea
  $effect(() => {
    const sid = storeId;
    const defaultText = defaultMintText;
    const hasNoMints = overview.mints.length === 0;

    if (untrack(() => prefilledForStore) !== sid) {
      prefilledForStore = sid;
      didPrefillDefault = false;
      showAddForm = hasNoMints;
      mintUrlsInput = defaultText;
      if (defaultText) {
        didPrefillDefault = true;
      }
      mintName = '';
      softCapXsl = '10000';
      makePrimary = hasNoMints;
      addTotp = '';
      addError = null;
      showRestoreInit = false;
      restoreMnemonic = '';
      initTotp = '';
      initError = null;
      editingMint = null;
      editTotp = '';
      editError = null;
      pendingTotpAction = null;
      actionTotp = '';
      actionError = null;
    } else if (!untrack(() => didPrefillDefault) && hasNoMints && defaultText) {
      if (!untrack(() => mintUrlsInput)) {
        mintUrlsInput = defaultText;
      }
      didPrefillDefault = true;
    }
  });

  function parseUrls(raw: string): string[] {
    return raw
      .split(/[\r\n,]+/)
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
  }

  function validateSixDigitTotp(raw: string): string | null {
    const cleaned = raw.replace(/\s+/g, '');
    return /^\d{6}$/.test(cleaned) ? cleaned : null;
  }

  function formatCustodyError(err: unknown, fallback: string): string {
    if (err instanceof ApiError) {
      if (err.code === 'TOTP_INVALID' || err.code === 'INVALID_TOTP') {
        return 'Invalid or already-used 6-digit authenticator code. Wait for the next code and try again.';
      }
      if (err.code === 'TOTP_REQUIRED') {
        return 'A live 6-digit 2FA authenticator code is required for this custody change.';
      }
      return err.message;
    }
    return fallback;
  }

  function closeRestorePanel() {
    showRestoreInit = false;
    restoreMnemonic = '';
    initTotp = '';
    initError = null;
  }

  async function handleInitWallet(e: SubmitEvent) {
    e.preventDefault();
    initError = null;
    const cleaned = restoreMnemonic.trim().replace(/\s+/g, ' ');
    let totpCode: string | undefined;

    if (cleaned) {
      const words = cleaned.split(' ').filter(Boolean);
      if (words.length !== 24) {
        initError = `Expected a 24-word BIP-39 mnemonic (got ${words.length} words).`;
        return;
      }
      if (overview.totp_enabled) {
        const valid = validateSixDigitTotp(initTotp);
        if (!valid) {
          initError = 'Enter a valid 6-digit code from your authenticator app to restore a seed.';
          return;
        }
        totpCode = valid;
      }
    }

    initializingWallet = true;
    try {
      const res = await api.initEcashWallet(
        storeId,
        cleaned ? { mnemonic: cleaned, ...(totpCode ? { totp_code: totpCode } : {}) } : {}
      );
      closeRestorePanel();
      if (res.mnemonic) {
        onmnemonic(res.mnemonic);
      } else {
        toast.success('Ecash wallet initialized.');
      }
      onmutated();
    } catch (err) {
      initError = formatCustodyError(err, 'Failed to initialize ecash wallet.');
    } finally {
      initializingWallet = false;
    }
  }

  async function handleAddMint(e: SubmitEvent) {
    e.preventDefault();
    addError = null;

    const urls = parseUrls(mintUrlsInput);
    if (urls.length === 0) {
      addError =
        'Enter at least one scruple-mint guardian URL (e.g. https://mint.example.com or http://127.0.0.1:3338).';
      return;
    }

    let softCapGrains: number | undefined;
    if (softCapXsl.trim()) {
      const parsed = parseXslToGrains(softCapXsl);
      if (!parsed.ok) {
        addError = `Soft balance cap: ${parsed.error}`;
        return;
      }
      if (parsed.grains <= 0) {
        addError = 'Soft balance cap must be greater than 0.';
        return;
      }
      softCapGrains = parsed.grains;
    }

    let totpCode: string | undefined;
    if (overview.totp_enabled) {
      const valid = validateSixDigitTotp(addTotp);
      if (!valid) {
        addError = 'Enter a valid 6-digit code from your authenticator app to connect a mint.';
        return;
      }
      totpCode = valid;
    }

    addingMint = true;
    try {
      const res = await api.addEcashMint(storeId, {
        urls,
        name: mintName.trim() || undefined,
        soft_balance_cap_grains: softCapGrains,
        make_primary: makePrimary,
        ...(totpCode ? { totp_code: totpCode } : {}),
      });
      mintUrlsInput = '';
      mintName = '';
      addTotp = '';
      showAddForm = false;
      toast.success(`Connected mint "${res.mint.name}".`);
      if (res.mnemonic) {
        onmnemonic(res.mnemonic);
      }
      onmutated();
    } catch (err) {
      addError = formatCustodyError(err, 'Failed to connect mint federation.');
    } finally {
      addingMint = false;
    }
  }

  async function handleSyncMint(m: EcashMintSummary) {
    busyFed = m.federation_id;
    try {
      await api.syncEcashMint(storeId, m.federation_id);
      toast.success(`Synced ${m.name}.`);
      onmutated();
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : `Failed to sync ${m.name}.`);
      onmutated();
    } finally {
      busyFed = null;
    }
  }

  function openTotpActionModal(action: TotpMintAction) {
    pendingTotpAction = action;
    actionTotp = '';
    actionError = null;
  }

  function closeTotpActionModal() {
    if (actionSubmitting) return;
    pendingTotpAction = null;
    actionTotp = '';
    actionError = null;
  }

  async function handleToggleEnabled(m: EcashMintSummary) {
    if (overview.totp_enabled) {
      openTotpActionModal({ kind: 'toggle', mint: m });
      return;
    }
    busyFed = m.federation_id;
    try {
      await api.updateEcashMint(storeId, m.federation_id, { enabled: !m.enabled });
      toast.success(
        m.enabled ? `Disabled ${m.name} for checkout.` : `Enabled ${m.name} for checkout.`
      );
      onmutated();
    } catch (err) {
      toast.error(formatCustodyError(err, 'Failed to update mint.'));
    } finally {
      busyFed = null;
    }
  }

  async function handleSetPrimary(m: EcashMintSummary) {
    if (overview.totp_enabled) {
      openTotpActionModal({ kind: 'primary', mint: m });
      return;
    }
    busyFed = m.federation_id;
    try {
      await api.updateEcashMint(storeId, m.federation_id, { is_primary: true });
      toast.success(`${m.name} set as primary mint.`);
      onmutated();
    } catch (err) {
      toast.error(formatCustodyError(err, 'Failed to set primary mint.'));
    } finally {
      busyFed = null;
    }
  }

  async function handleDeleteMint(m: EcashMintSummary) {
    if (m.balance_grains > 0) return;
    if (overview.totp_enabled) {
      openTotpActionModal({ kind: 'delete', mint: m });
      return;
    }
    if (!window.confirm(`Remove mint "${m.name}" from this store?`)) return;
    busyFed = m.federation_id;
    try {
      await api.deleteEcashMint(storeId, m.federation_id);
      toast.success(`Removed mint "${m.name}".`);
      onmutated();
    } catch (err) {
      toast.error(formatCustodyError(err, 'Failed to remove mint.'));
    } finally {
      busyFed = null;
    }
  }

  async function handleConfirmTotpAction(e: SubmitEvent) {
    e.preventDefault();
    if (!pendingTotpAction) return;
    actionError = null;

    const cleanedTotp = validateSixDigitTotp(actionTotp);
    if (!cleanedTotp) {
      actionError = 'Enter a valid 6-digit code from your authenticator app.';
      return;
    }

    const action = pendingTotpAction;
    actionSubmitting = true;
    busyFed = action.mint.federation_id;
    try {
      if (action.kind === 'toggle') {
        await api.updateEcashMint(storeId, action.mint.federation_id, {
          enabled: !action.mint.enabled,
          totp_code: cleanedTotp,
        });
        toast.success(
          action.mint.enabled
            ? `Disabled ${action.mint.name} for checkout.`
            : `Enabled ${action.mint.name} for checkout.`
        );
      } else if (action.kind === 'primary') {
        await api.updateEcashMint(storeId, action.mint.federation_id, {
          is_primary: true,
          totp_code: cleanedTotp,
        });
        toast.success(`${action.mint.name} set as primary mint.`);
      } else {
        await api.deleteEcashMint(storeId, action.mint.federation_id, cleanedTotp);
        toast.success(`Removed mint "${action.mint.name}".`);
      }
      pendingTotpAction = null;
      actionTotp = '';
      onmutated();
    } catch (err) {
      actionError = formatCustodyError(err, 'Failed to complete mint action.');
    } finally {
      actionSubmitting = false;
      busyFed = null;
    }
  }

  function openEditModal(m: EcashMintSummary) {
    editingMint = m;
    editName = m.name;
    editSoftCapXsl = formatGrainsAsXsl(m.soft_balance_cap_grains);
    editTotp = '';
    editError = null;
  }

  function closeEditModal() {
    editingMint = null;
    editTotp = '';
    editError = null;
  }

  async function handleSaveEdit(e: SubmitEvent) {
    e.preventDefault();
    if (!editingMint) return;
    editError = null;

    const parsedCap = parseXslToGrains(editSoftCapXsl);
    if (!parsedCap.ok || parsedCap.grains <= 0) {
      editError = parsedCap.ok ? 'Soft balance cap must be greater than 0.' : parsedCap.error;
      return;
    }

    let totpCode: string | undefined;
    if (overview.totp_enabled) {
      const valid = validateSixDigitTotp(editTotp);
      if (!valid) {
        editError = 'Enter a valid 6-digit code from your authenticator app to save mint changes.';
        return;
      }
      totpCode = valid;
    }

    editSaving = true;
    try {
      await api.updateEcashMint(storeId, editingMint.federation_id, {
        name: editName.trim() || undefined,
        soft_balance_cap_grains: parsedCap.grains,
        ...(totpCode ? { totp_code: totpCode } : {}),
      });
      toast.success('Mint settings updated.');
      closeEditModal();
      onmutated();
    } catch (err) {
      editError = formatCustodyError(err, 'Failed to update mint settings.');
    } finally {
      editSaving = false;
    }
  }

  const totpActionMeta = $derived.by(() => {
    if (!pendingTotpAction) return null;
    const { kind, mint } = pendingTotpAction;
    if (kind === 'toggle') {
      return {
        title: mint.enabled ? 'Disable Mint for Checkout' : 'Enable Mint for Checkout',
        subtitle: `${mint.name} (${truncateMiddle(mint.federation_id, 12, 8)})`,
        description: mint.enabled
          ? `Disable "${mint.name}" so new checkouts no longer accept bearer tokens from this federation.`
          : `Enable "${mint.name}" so hosted checkouts accept bearer tokens from this federation.`,
        confirmLabel: mint.enabled ? 'Disable Mint' : 'Enable Mint',
        danger: false,
      };
    }
    if (kind === 'primary') {
      return {
        title: 'Set Primary Checkout Mint',
        subtitle: `${mint.name} (${truncateMiddle(mint.federation_id, 12, 8)})`,
        description: `Make "${mint.name}" the primary mint advertised on new ecash checkouts.`,
        confirmLabel: 'Set as Primary',
        danger: false,
      };
    }
    return {
      title: 'Remove Mint Federation',
      subtitle: `${mint.name} (${truncateMiddle(mint.federation_id, 12, 8)})`,
      description: `Remove "${mint.name}" from this store's allowlist. Existing zero-balance mint metadata will be removed.`,
      confirmLabel: 'Remove Mint',
      danger: true,
    };
  });
</script>

<div class="card">
  <div class="card-header">
    <div>
      <h2 style="font-size: 15px;">Connected Mint Federations ({overview.mints.length})</h2>
      <p class="text-xs muted">
        Only explicitly connected &amp; enabled <span class="mono">scruple-mint</span> federations are accepted at checkout (strict allowlist).
      </p>
    </div>
    {#if canManage}
      <div class="row-wrap" style="gap: 8px;">
        {#if !overview.initialized}
          <button
            type="button"
            class="btn btn-sm"
            onclick={() => {
              if (showRestoreInit) {
                closeRestorePanel();
              } else {
                showRestoreInit = true;
              }
            }}
          >
            {showRestoreInit ? 'Hide Restore' : 'Restore Seed'}
          </button>
        {/if}
        <button
          type="button"
          class="btn btn-primary btn-sm"
          onclick={() => {
            showAddForm = !showAddForm;
            if (showAddForm && !mintUrlsInput && defaultMintText) {
              mintUrlsInput = defaultMintText;
            }
          }}
        >
          {showAddForm && overview.mints.length > 0 ? 'Close Form' : '+ Connect Mint'}
        </button>
      </div>
    {/if}
  </div>

  <div class="card-body stack">
    <!-- Optional Restore / Pre-Init Ecash Seed -->
    {#if canManage && !overview.initialized && showRestoreInit}
      <form class="sub-panel stack" onsubmit={handleInitWallet}>
        <div>
          <strong class="text-sm">Initialize or Restore Ecash Wallet Seed</strong>
          <p class="text-xs muted" style="margin-top: 2px;">
            Leave blank to generate a fresh 24-word seed, or paste an existing 24-word BIP-39 phrase to restore a previous merchant ecash wallet. Connecting your first mint below will also auto-initialize a new seed.
          </p>
        </div>

        {#if initError}
          <div class="alert alert-danger text-xs">{initError}</div>
        {/if}

        <div class="field">
          <label for="ecash-restore-mnemonic">BIP-39 Recovery Phrase <span class="muted">(optional)</span></label>
          <textarea
            id="ecash-restore-mnemonic"
            class="textarea mono"
            rows={2}
            style="min-height: 64px;"
            bind:value={restoreMnemonic}
            placeholder="word1 word2 word3 ... (leave empty to generate a new 24-word seed)"
            spellcheck="false"
            autocomplete="off"
          ></textarea>
        </div>

        {#if overview.totp_enabled && restoreMnemonic.trim().length > 0}
          <div class="field" style="max-width: 240px;">
            <label for="ecash-restore-totp">6-Digit 2FA Code</label>
            <input
              id="ecash-restore-totp"
              class="input mono tabular"
              style="letter-spacing: 0.16em; font-weight: 600;"
              type="text"
              inputmode="numeric"
              maxlength={8}
              bind:value={initTotp}
              placeholder="000000"
              autocomplete="one-time-code"
              required
            />
            <span class="field-hint">Required because 2FA is enabled on your account.</span>
          </div>
        {/if}

        <div class="row" style="justify-content: flex-end;">
          <button type="button" class="btn btn-sm" onclick={closeRestorePanel}>
            Cancel
          </button>
          <button type="submit" class="btn btn-primary btn-sm" disabled={initializingWallet}>
            {initializingWallet ? 'Initializing…' : restoreMnemonic.trim() ? 'Restore Ecash Seed' : 'Generate Ecash Seed'}
          </button>
        </div>
      </form>
    {/if}

    <!-- Connect Mint Form -->
    {#if canManage && (showAddForm || overview.mints.length === 0)}
      <form class="sub-panel stack" onsubmit={handleAddMint}>
        <div class="row-wrap" style="justify-content: space-between;">
          <div>
            <strong class="text-sm">Connect a Scruple Mint Federation</strong>
            <p class="text-xs muted" style="margin-top: 2px;">
              Verifies ML-DSA-65 guardian quorum attestations and network match before adding to your allowlist.
            </p>
          </div>
          {#if defaultMintText && mintUrlsInput !== defaultMintText}
            <button
              type="button"
              class="btn btn-xs"
              onclick={() => { mintUrlsInput = defaultMintText; }}
            >
              Use Default Mint URL
            </button>
          {/if}
        </div>

        {#if addError}
          <div class="alert alert-danger text-xs">{addError}</div>
        {/if}

        <div class="field">
          <label for="mint-urls">Guardian URL(s)</label>
          <textarea
            id="mint-urls"
            class="textarea mono"
            rows={2}
            style="min-height: 62px;"
            bind:value={mintUrlsInput}
            placeholder="https://mint.example.com (one URL per line or comma-separated for multi-guardian federations)"
            spellcheck="false"
            required
          ></textarea>
          <span class="field-hint">
            HTTPS required in production; <span class="mono">http://127.0.0.1</span> / <span class="mono">localhost</span> permitted for local dev/testnet.
          </span>
        </div>

        <div class="form-grid">
          <div class="field">
            <label for="mint-name">Display Name <span class="muted">(optional)</span></label>
            <input
              id="mint-name"
              class="input"
              type="text"
              bind:value={mintName}
              placeholder="Primary Scruple Mint"
            />
          </div>

          <div class="field">
            <label for="mint-cap">Soft Balance Cap (XSL)</label>
            <input
              id="mint-cap"
              class="input mono tabular"
              type="text"
              inputmode="decimal"
              bind:value={softCapXsl}
              placeholder="10000"
            />
            <span class="field-hint">High merchant default (10,000 XSL). Alerts when approached.</span>
          </div>
        </div>

        {#if overview.totp_enabled}
          <div class="field" style="max-width: 240px;">
            <label for="mint-add-totp">6-Digit 2FA Code</label>
            <input
              id="mint-add-totp"
              class="input mono tabular"
              style="letter-spacing: 0.16em; font-weight: 600;"
              type="text"
              inputmode="numeric"
              maxlength={8}
              bind:value={addTotp}
              placeholder="000000"
              autocomplete="one-time-code"
              required
            />
            <span class="field-hint">Required to modify this store's mint allowlist.</span>
          </div>
        {/if}

        <div class="row-wrap" style="justify-content: space-between;">
          <label class="row text-xs" style="cursor: pointer;">
            <input type="checkbox" bind:checked={makePrimary} />
            <span>Set as primary checkout mint</span>
          </label>
          <div class="row" style="gap: 8px;">
            {#if overview.mints.length > 0}
              <button type="button" class="btn btn-sm" onclick={() => { showAddForm = false; }}>
                Cancel
              </button>
            {/if}
            <button type="submit" class="btn btn-primary btn-sm" disabled={addingMint}>
              {#if addingMint}
                <span class="spinner" style="width: 13px; height: 13px; border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
                Verifying &amp; Connecting…
              {:else}
                Connect Mint
              {/if}
            </button>
          </div>
        </div>
      </form>
    {/if}

    <!-- Connected Mints List -->
    {#if overview.mints.length === 0}
      {#if !canManage}
        <div class="empty-state">
          <h3>No mint federations connected</h3>
          <p class="text-sm">Ask a store owner or administrator to connect a Scruple mint to enable instant ecash checkout.</p>
        </div>
      {/if}
    {:else}
      <div class="stack" style="gap: 12px;">
        {#each overview.mints as m (m.federation_id)}
          {@const isBusy =
            busyFed === m.federation_id ||
            consolidatingFed === m.federation_id ||
            migratingFed === m.federation_id}
          <div class="mint-card" class:mint-card-primary={m.is_primary}>
            <div class="mint-head">
              <div class="stack" style="gap: 4px; min-width: 0;">
                <div class="row-wrap" style="gap: 6px;">
                  <strong style="font-size: 14.5px;">{m.name}</strong>
                  {#if m.is_primary}
                    <span class="badge badge-accent">Primary</span>
                  {/if}
                  <StatusBadge status={m.enabled ? 'enabled' : 'disabled'} />
                  <StatusBadge status={m.status || 'online'} />
                  {#if m.reserves_healthy === true}
                    <span class="badge badge-success">Reserves OK</span>
                  {:else if m.reserves_healthy === false}
                    <span class="badge badge-danger">Reserves Alert</span>
                  {/if}
                  <span class="badge badge-neutral">{m.network}</span>
                </div>

                <div class="row-wrap text-xs muted" style="gap: 8px;">
                  <span class="mono" title={m.federation_id}>
                    Fed: {truncateMiddle(m.federation_id, 12, 10)}
                  </span>
                  <CopyButton text={m.federation_id} label="Copy ID" size="xs" />
                  {#if m.last_synced_at}
                    <span>· Synced {formatRelativeTime(m.last_synced_at)}</span>
                  {/if}
                </div>

                <div class="mono text-xs muted" style="word-break: break-all;">
                  {m.urls.join(' · ')}
                </div>
              </div>

              <div class="mint-bal">
                <div class="mono tabular" style="font-size: 18px; font-weight: 700;">
                  {m.balance_xsl} <span class="text-xs muted">XSL</span>
                </div>
                <div class="text-xs muted tabular">
                  {m.unspent_note_count} {m.unspent_note_count === 1 ? 'note' : 'notes'} · Max send {m.max_single_send_xsl} XSL
                </div>
              </div>
            </div>

            {#if m.last_error}
              <div class="alert alert-danger text-xs" style="margin-top: 10px; padding: 8px 10px;">
                <div><strong>Last sync error:</strong> {m.last_error}</div>
              </div>
            {/if}

            <div class="mint-footer">
              <div class="row-wrap text-xs muted tabular" style="gap: 10px;">
                <span>Swap fee: <strong class="mono">{m.swap_fee_grains} gr</strong></span>
                <span>·</span>
                <span>Min melt reserve: <strong class="mono">{m.min_melt_fee_reserve_grains.toLocaleString()} gr</strong></span>
                <span>·</span>
                <span>Cap: <strong class="mono">{formatGrainsAsXsl(m.soft_balance_cap_grains)} XSL</strong></span>
              </div>

              <div class="row-wrap" style="gap: 6px;">
                {#if canSync}
                  <button
                    type="button"
                    class="btn btn-xs"
                    disabled={isBusy}
                    onclick={() => handleSyncMint(m)}
                  >
                    {isBusy ? 'Working…' : 'Sync'}
                  </button>
                {/if}

                {#if canManage}
                  {#if m.unspent_note_count > 4}
                    <button
                      type="button"
                      class="btn btn-xs"
                      disabled={isBusy}
                      onclick={() => onconsolidate(m.federation_id, m.name)}
                    >
                      Consolidate
                    </button>
                  {/if}

                  {#if m.retired_tree_grains > 0}
                    <button
                      type="button"
                      class="btn btn-danger-outline btn-xs"
                      disabled={isBusy}
                      onclick={() => onmigrate(m.federation_id, m.name)}
                    >
                      Migrate Retired
                    </button>
                  {/if}

                  {#if !m.is_primary}
                    <button
                      type="button"
                      class="btn btn-xs"
                      disabled={isBusy}
                      onclick={() => handleSetPrimary(m)}
                    >
                      Make Primary
                    </button>
                  {/if}

                  <button
                    type="button"
                    class="btn btn-xs"
                    disabled={isBusy}
                    onclick={() => handleToggleEnabled(m)}
                  >
                    {m.enabled ? 'Disable' : 'Enable'}
                  </button>

                  <button
                    type="button"
                    class="btn btn-xs"
                    disabled={isBusy}
                    onclick={() => openEditModal(m)}
                  >
                    Edit
                  </button>

                  <button
                    type="button"
                    class="btn btn-danger-outline btn-xs"
                    disabled={isBusy || m.balance_grains > 0}
                    title={m.balance_grains > 0 ? 'Withdraw or melt balance to 0 before removing this mint' : 'Remove mint federation'}
                    onclick={() => handleDeleteMint(m)}
                  >
                    Remove
                  </button>
                {/if}
              </div>
            </div>
          </div>
        {/each}
      </div>
    {/if}
  </div>
</div>

<!-- Edit Mint Modal -->
<Modal
  open={editingMint !== null}
  title="Edit Mint Settings"
  subtitle={editingMint ? `Federation ${truncateMiddle(editingMint.federation_id, 14, 10)}` : undefined}
  onclose={closeEditModal}
>
  <form class="stack" onsubmit={handleSaveEdit}>
    {#if editError}
      <div class="alert alert-danger text-xs">{editError}</div>
    {/if}

    <div class="field">
      <label for="edit-mint-name">Display Name</label>
      <input id="edit-mint-name" class="input" type="text" bind:value={editName} required />
    </div>

    <div class="field">
      <label for="edit-mint-cap">Soft Balance Cap (XSL)</label>
      <input
        id="edit-mint-cap"
        class="input mono tabular"
        type="text"
        inputmode="decimal"
        bind:value={editSoftCapXsl}
        required
      />
      <span class="field-hint">Maximum recommended ecash balance held on this federation before sweeping to on-chain.</span>
    </div>

    {#if overview.totp_enabled}
      <div class="field">
        <label for="edit-mint-totp">6-Digit 2FA Code</label>
        <input
          id="edit-mint-totp"
          class="input mono tabular"
          style="letter-spacing: 0.16em; font-weight: 600;"
          type="text"
          inputmode="numeric"
          maxlength={8}
          bind:value={editTotp}
          placeholder="000000"
          autocomplete="one-time-code"
          required
        />
      </div>
    {/if}

    <div class="row" style="justify-content: flex-end;">
      <button type="button" class="btn" onclick={closeEditModal}>Cancel</button>
      <button type="submit" class="btn btn-primary" disabled={editSaving}>
        {editSaving ? 'Saving…' : 'Save Changes'}
      </button>
    </div>
  </form>
</Modal>

<!-- 2FA Confirmation Modal for Enable / Disable / Make Primary / Remove -->
<Modal
  open={pendingTotpAction !== null}
  title={totpActionMeta?.title ?? 'Confirm 2FA Code'}
  subtitle={totpActionMeta?.subtitle}
  onclose={closeTotpActionModal}
>
  {#if totpActionMeta}
    <form class="stack" onsubmit={handleConfirmTotpAction}>
      <p class="text-sm muted">{totpActionMeta.description}</p>

      {#if actionError}
        <div class="alert alert-danger text-xs">{actionError}</div>
      {/if}

      <div class="field">
        <label for="mint-action-totp">6-Digit 2FA Code</label>
        <input
          id="mint-action-totp"
          class="input mono tabular"
          style="letter-spacing: 0.16em; font-weight: 600;"
          type="text"
          inputmode="numeric"
          maxlength={8}
          bind:value={actionTotp}
          placeholder="000000"
          autocomplete="one-time-code"
          required
        />
        <span class="field-hint">Enter a live 6-digit code from your authenticator app to authorize this change.</span>
      </div>

      <div class="row" style="justify-content: flex-end;">
        <button type="button" class="btn" disabled={actionSubmitting} onclick={closeTotpActionModal}>
          Cancel
        </button>
        <button
          type="submit"
          class={totpActionMeta.danger ? 'btn btn-danger' : 'btn btn-primary'}
          disabled={actionSubmitting}
        >
          {actionSubmitting ? 'Confirming…' : totpActionMeta.confirmLabel}
        </button>
      </div>
    </form>
  {/if}
</Modal>

<style>
  .sub-panel {
    padding: 16px;
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
    border: 1px solid var(--border);
  }

  .mint-card {
    padding: 14px 16px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border);
    background: var(--surface);
  }

  .mint-card-primary {
    border-color: var(--accent-border);
    background: linear-gradient(180deg, var(--accent-soft) 0%, var(--surface) 38%);
  }

  .mint-head {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }

  .mint-bal {
    text-align: right;
    flex-shrink: 0;
  }

  @media (max-width: 640px) {
    .mint-bal {
      text-align: left;
    }
  }

  .mint-footer {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    margin-top: 12px;
    padding-top: 10px;
    border-top: 1px solid var(--border);
  }
</style>
