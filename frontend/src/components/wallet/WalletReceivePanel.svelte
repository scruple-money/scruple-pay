<script lang="ts">
  import { api, ApiError } from '../../lib/api';
  import { formatDateTime, truncateMiddle } from '../../lib/format';
  import { router } from '../../lib/router.svelte';
  import { toast } from '../../lib/toast.svelte';
  import type { WalletReceiveResponse } from '../../lib/types';
  import CopyButton from '../CopyButton.svelte';
  import QrCode from '../QrCode.svelte';

  interface Props {
    storeId: string;
    receive: WalletReceiveResponse | null;
    loading: boolean;
    canManage: boolean;
    ongenerated: () => void;
  }

  let { storeId, receive, loading, canManage, ongenerated }: Props = $props();

  let newLabel = $state('');
  let generating = $state(false);
  let genError = $state<string | null>(null);
  let showHistory = $state(false);

  const activeAddress = $derived(receive?.current_address ?? null);
  const qrValue = $derived(
    receive?.payment_uri ?? (activeAddress ? `scruple:${activeAddress}` : '')
  );

  async function handleGenerate() {
    genError = null;
    generating = true;
    try {
      const created = await api.generateWalletReceiveAddress(storeId, {
        label: newLabel.trim() || null,
      });
      newLabel = '';
      toast.success(`Derived fresh receive address #${created.hd_index}.`);
      ongenerated();
    } catch (err) {
      genError = err instanceof ApiError ? err.message : 'Failed to derive receive address.';
    } finally {
      generating = false;
    }
  }
</script>

<div class="card" style="display: flex; flex-direction: column;">
  <div class="card-header">
    <div>
      <h2 style="font-size: 15px;">Receive Scruple</h2>
      <p class="text-xs muted">Deposit XSL directly into this store's HD hot wallet.</p>
    </div>
    {#if receive}
      <span class="badge badge-neutral tabular">{receive.addresses.length} derived</span>
    {/if}
  </div>

  <div class="card-body stack" style="flex: 1;">
    {#if genError}
      <div class="alert alert-danger">{genError}</div>
    {/if}

    {#if loading && !receive}
      <div class="row" style="justify-content: center; padding: 36px;">
        <span class="spinner"></span>
        <span class="muted text-sm">Loading receive address…</span>
      </div>
    {:else if activeAddress}
      <div class="receive-hero">
        <QrCode value={qrValue} size={176} label="Scruple receive address QR code" />
        <div class="receive-addr-col stack" style="gap: 10px;">
          <div class="field">
            <span class="field-label">Current Receive Address</span>
            <div class="addr-box mono">{activeAddress}</div>
          </div>

          <div class="row-wrap">
            <CopyButton text={activeAddress} label="Copy Address" size="sm" />
            <CopyButton text={qrValue} label="Copy URI" size="sm" />
          </div>
        </div>
      </div>

      {#if receive?.can_generate && canManage}
        <div class="gen-row">
          <input
            class="input"
            style="height: 32px; font-size: 12.5px; flex: 1; min-width: 160px;"
            type="text"
            bind:value={newLabel}
            placeholder="Optional label (e.g. Treasury refill)"
          />
          <button
            type="button"
            class="btn btn-sm"
            disabled={generating}
            onclick={handleGenerate}
          >
            {generating ? 'Deriving…' : 'Generate Fresh Address'}
          </button>
        </div>
      {/if}
    {:else}
      <div class="empty-state" style="padding: 24px 12px;">
        <p class="text-sm">No receive address available yet.</p>
        {#if receive?.can_generate && canManage}
          <button
            type="button"
            class="btn btn-primary btn-sm"
            style="margin-top: 10px;"
            disabled={generating}
            onclick={handleGenerate}
          >
            {generating ? 'Deriving…' : 'Generate First Address'}
          </button>
        {/if}
      </div>
    {/if}

    {#if receive && receive.addresses.length > 0}
      <div style="padding-top: 8px; border-top: 1px solid var(--border);">
        <button
          type="button"
          class="btn btn-ghost btn-xs"
          style="padding-left: 0;"
          onclick={() => { showHistory = !showHistory; }}
        >
          {showHistory ? '▾ Hide' : '▸ Show'} derived receive addresses ({receive.addresses.length})
        </button>

        {#if showHistory}
          <div class="addr-list">
            {#each receive.addresses.slice(0, 12) as item (item.id)}
              <div class="addr-row">
                <div style="min-width: 0;">
                  <div class="row" style="gap: 6px;">
                    {#if item.hd_index !== null}
                      <span class="badge badge-neutral tabular" style="height: 18px; font-size: 10.5px;">
                        #{item.hd_index}
                      </span>
                    {/if}
                    <span class="mono text-xs" title={item.address}>
                      {truncateMiddle(item.address, 14, 10)}
                    </span>
                  </div>
                  <div class="text-xs muted" style="margin-top: 2px;">
                    {#if item.assigned_invoice_id}
                      Invoice
                      <a
                        href={`/admin/invoices/${item.assigned_invoice_id}`}
                        class="mono"
                        onclick={(e) => {
                          e.preventDefault();
                          if (item.assigned_invoice_id) {
                            router.navigate(`/admin/invoices/${item.assigned_invoice_id}`);
                          }
                        }}
                      >
                        {item.assigned_invoice_id}
                      </a>
                    {:else if item.label}
                      {item.label}
                    {:else}
                      Direct deposit · {formatDateTime(item.created_at)}
                    {/if}
                  </div>
                </div>
                <CopyButton text={item.address} label="Copy" size="xs" />
              </div>
            {/each}
          </div>
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .receive-hero {
    display: flex;
    align-items: flex-start;
    gap: 18px;
  }

  @media (max-width: 560px) {
    .receive-hero {
      flex-direction: column;
      align-items: center;
    }

    .receive-addr-col {
      width: 100%;
    }
  }

  .receive-addr-col {
    flex: 1;
    min-width: 0;
  }

  .addr-box {
    padding: 9px 11px;
    background: var(--surface-subtle);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    font-size: 12px;
    line-height: 1.45;
    word-break: break-all;
    color: var(--text);
  }

  .gen-row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
    padding-top: 10px;
    border-top: 1px solid var(--border);
  }

  @media (max-width: 480px) {
    .gen-row {
      flex-direction: column;
      align-items: stretch;
    }
  }

  .addr-list {
    margin-top: 8px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    max-height: 220px;
    overflow-y: auto;
  }

  .addr-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
  }
</style>
