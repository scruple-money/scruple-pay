<script lang="ts">
  import { api, ApiError } from '../../lib/api';
  import { toast } from '../../lib/toast.svelte';
  import type { HotWalletCreateResponse, HotWalletImportResponse } from '../../lib/types';

  interface Props {
    storeId: string;
    canManage: boolean;
    oncreated: (res: HotWalletCreateResponse) => void;
    onimported: (res: HotWalletImportResponse) => void;
  }

  let { storeId, canManage, oncreated, onimported }: Props = $props();

  let activeTab = $state<'create' | 'import'>('create');

  // Create state
  let creating = $state(false);
  let createError = $state<string | null>(null);

  // Import state
  let mnemonicInput = $state('');
  let gapLimit = $state(20);
  let importing = $state(false);
  let importError = $state<string | null>(null);

  const wordCount = $derived(
    mnemonicInput
      .trim()
      .split(/\s+/)
      .filter((w) => w.length > 0).length
  );

  async function handleCreate() {
    createError = null;
    creating = true;
    try {
      const res = await api.createHotWallet(storeId, { activate: true });
      toast.success('Hot wallet generated. Write down your 24-word recovery phrase.');
      oncreated(res);
    } catch (err) {
      createError = err instanceof ApiError ? err.message : 'Failed to create hot wallet.';
    } finally {
      creating = false;
    }
  }

  async function handleImport(e: SubmitEvent) {
    e.preventDefault();
    importError = null;
    const normalized = mnemonicInput.trim().replace(/\s+/g, ' ');
    if (wordCount !== 12 && wordCount !== 24) {
      importError = 'Enter a valid 12-word or 24-word BIP-39 recovery phrase.';
      return;
    }
    importing = true;
    try {
      const res = await api.importHotWallet(storeId, {
        mnemonic: normalized,
        activate: true,
        gap_limit: Math.max(1, Math.min(200, Number(gapLimit) || 20)),
      });
      mnemonicInput = '';
      toast.success(
        `Hot wallet restored (${res.discovered_receive_count} receive, ${res.discovered_change_count} change addresses scanned).`
      );
      onimported(res);
    } catch (err) {
      importError = err instanceof ApiError ? err.message : 'Failed to import hot wallet seed.';
    } finally {
      importing = false;
    }
  }
</script>

<div class="card">
  <div class="card-header">
    <div>
      <h2 style="font-size: 15px;">Initialize Store Hot Wallet</h2>
      <p class="text-xs muted">
        Create a fresh 24-word Scruple HD wallet or restore an existing BIP-39 seed phrase.
      </p>
    </div>
    <div class="tab-group" role="tablist" aria-label="Hot wallet setup method">
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'create'}
        class="tab-btn"
        class:tab-btn-active={activeTab === 'create'}
        onclick={() => { activeTab = 'create'; }}
      >
        Create New
      </button>
      <button
        type="button"
        role="tab"
        aria-selected={activeTab === 'import'}
        class="tab-btn"
        class:tab-btn-active={activeTab === 'import'}
        onclick={() => { activeTab = 'import'; }}
      >
        Import Seed
      </button>
    </div>
  </div>

  <div class="card-body stack">
    <div class="alert alert-warning text-xs">
      <div>
        <strong>Security disclosure:</strong> A Hot Wallet stores an <strong>AES-256-GCM encrypted</strong> 64-byte master seed on this server so ScruplePay can auto-derive fresh SQIsign invoice addresses and sign outgoing spends. Outgoing sends strictly require a live 6-digit 2FA code. Keep cold treasury funds in a <strong>Watch-Only</strong> mode instead.
      </div>
    </div>

    {#if !canManage}
      <div class="alert alert-info text-xs">
        Only store owners or global administrators can initialize or import a hot wallet.
      </div>
    {:else if activeTab === 'create'}
      {#if createError}
        <div class="alert alert-danger">{createError}</div>
      {/if}

      <div class="create-box">
        <div class="stack" style="gap: 8px;">
          <h3 style="font-size: 14.5px;">Generate New 24-Word HD Wallet</h3>
          <p class="text-xs muted">
            Generates 256-bit OS entropy on the server, derives your first SQIsign receiving address (<span class="mono">index 0</span>), and displays the 24-word recovery phrase <strong>once</strong>. The mnemonic itself is never stored in the database.
          </p>
          <ul class="bullet-list text-xs muted">
            <li>Compatible with upstream Scruple CLI / GUI / Android HD derivation (<span class="mono">scruple-hd-v1</span>).</li>
            <li>Back up both your 24-word phrase offline and your server master key if migrating data volumes.</li>
          </ul>
        </div>
        <div class="row" style="justify-content: flex-end; margin-top: 14px;">
          <button
            type="button"
            class="btn btn-primary"
            disabled={creating}
            onclick={handleCreate}
          >
            {#if creating}
              <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
              Generating SQIsign Keys…
            {:else}
              Create New Hot Wallet
            {/if}
          </button>
        </div>
      </div>
    {:else}
      <form class="stack" onsubmit={handleImport}>
        {#if importError}
          <div class="alert alert-danger">{importError}</div>
        {/if}

        <div class="field">
          <div class="row" style="justify-content: space-between;">
            <label for="hot-import-mnemonic">BIP-39 Recovery Phrase (12 or 24 words)</label>
            <span class="text-xs muted tabular">{wordCount} {wordCount === 1 ? 'word' : 'words'}</span>
          </div>
          <textarea
            id="hot-import-mnemonic"
            class="textarea mono"
            rows={4}
            bind:value={mnemonicInput}
            placeholder="word1 word2 word3 ... word24"
            spellcheck="false"
            autocomplete="off"
            required
          ></textarea>
          <span class="field-hint">
            Words are separated by spaces. ScruplePay validates the BIP-39 checksum and scans your node for previously used receive &amp; change addresses.
          </span>
        </div>

        <div class="field" style="max-width: 240px;">
          <label for="hot-gap-limit">Address Discovery Gap Limit</label>
          <input
            id="hot-gap-limit"
            class="input mono tabular"
            type="number"
            min="1"
            max="200"
            bind:value={gapLimit}
          />
          <span class="field-hint">Consecutive unused indices to scan (default 20).</span>
        </div>

        <div class="row" style="justify-content: flex-end;">
          <button type="submit" class="btn btn-primary" disabled={importing}>
            {#if importing}
              <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
              Importing &amp; Scanning…
            {:else}
              Import Existing Seed
            {/if}
          </button>
        </div>
      </form>
    {/if}
  </div>
</div>

<style>
  .tab-group {
    display: inline-flex;
    background: var(--surface-subtle);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    padding: 2px;
    gap: 2px;
  }

  .tab-btn {
    border: none;
    background: transparent;
    color: var(--text-secondary);
    font-family: inherit;
    font-size: 12.5px;
    font-weight: 500;
    padding: 5px 12px;
    border-radius: 4px;
    cursor: pointer;
    transition: background-color 0.12s ease, color 0.12s ease;
  }

  .tab-btn-active {
    background: var(--surface);
    color: var(--text);
    font-weight: 600;
    box-shadow: var(--shadow-xs);
  }

  .create-box {
    padding: 16px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
  }

  .bullet-list {
    margin: 4px 0 0 18px;
    padding: 0;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
</style>
