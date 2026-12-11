<script lang="ts">
  import { api, ApiError } from '../../lib/api';
  import { truncateMiddle } from '../../lib/format';
  import { toast } from '../../lib/toast.svelte';
  import type { EcashReceiveResponse } from '../../lib/types';
  import CopyButton from '../CopyButton.svelte';

  interface Props {
    storeId: string;
    hasMints: boolean;
    canReceive: boolean;
    onreceived: () => void;
  }

  let { storeId, hasMints, canReceive, onreceived }: Props = $props();

  let tokenInput = $state('');
  let receiving = $state(false);
  let error = $state<string | null>(null);
  let lastReceipt = $state<EcashReceiveResponse | null>(null);

  $effect(() => {
    const _id = storeId;
    void _id;
    tokenInput = '';
    error = null;
    lastReceipt = null;
  });

  async function handleReceive(e: SubmitEvent) {
    e.preventDefault();
    error = null;

    const trimmed = tokenInput.trim();
    if (!trimmed) {
      error = 'Paste a Scruple ecash token starting with scashA…';
      return;
    }
    if (!trimmed.startsWith('scashA')) {
      error = 'Invalid token prefix. Scruple ecash bearer tokens start with "scashA".';
      return;
    }

    receiving = true;
    try {
      const res = await api.receiveEcash(storeId, { token: trimmed });
      lastReceipt = res;
      tokenInput = '';
      toast.success(`Redeemed ${res.net_xsl} XSL into merchant ecash wallet.`);
      onreceived();
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to redeem ecash token.';
    } finally {
      receiving = false;
    }
  }
</script>

<div class="card" style="display: flex; flex-direction: column;">
  <div class="card-header">
    <div>
      <h2 style="font-size: 15px;">Receive Ecash</h2>
      <p class="text-xs muted">Redeem a <span class="mono">scashA…</span> bearer token directly into this store's ecash balance.</p>
    </div>
    <span class="badge badge-accent">Instant Swap</span>
  </div>

  <div class="card-body stack" style="flex: 1;">
    {#if !canReceive}
      <div class="alert alert-info text-xs">
        <div>
          <strong>Manager or Owner permission required</strong>
          <p style="margin-top: 3px;">Only store owners, managers, or global admins can redeem ecash tokens manually.</p>
        </div>
      </div>
    {:else if !hasMints}
      <div class="alert alert-warning text-xs">
        <div>
          <strong>Connect a mint first</strong>
          <p style="margin-top: 3px;">
            Connect and enable at least one <span class="mono">scruple-mint</span> federation above before redeeming bearer tokens.
          </p>
        </div>
      </div>
    {:else}
      {#if lastReceipt}
        <div class="receipt-card">
          <div class="row" style="justify-content: space-between; margin-bottom: 8px;">
            <span class="badge badge-success">Ecash Redeemed</span>
            <button
              type="button"
              class="btn btn-ghost btn-xs"
              onclick={() => { lastReceipt = null; }}
            >
              Dismiss
            </button>
          </div>
          <div class="receipt-grid text-xs">
            <div>
              <span class="muted">Net Credited</span>
              <div class="mono tabular" style="font-weight: 700; font-size: 14px;">
                +{lastReceipt.net_xsl} XSL
              </div>
            </div>
            <div>
              <span class="muted">Gross / Fee</span>
              <div class="mono tabular" style="font-weight: 600;">
                {lastReceipt.gross_xsl} XSL ({lastReceipt.fee_grains} gr fee)
              </div>
            </div>
            <div>
              <span class="muted">Federation</span>
              <div class="mono" title={lastReceipt.federation_id}>
                {truncateMiddle(lastReceipt.federation_id, 10, 8)}
              </div>
            </div>
          </div>
          <div class="row" style="justify-content: space-between; margin-top: 10px; padding-top: 8px; border-top: 1px solid var(--success-border);">
            <span class="mono text-xs" title={lastReceipt.transaction_id}>
              tx: {truncateMiddle(lastReceipt.transaction_id, 12, 8)}
            </span>
            <CopyButton text={lastReceipt.transaction_id} label="Copy ID" size="xs" />
          </div>
        </div>
      {/if}

      <form class="stack" onsubmit={handleReceive}>
        {#if error}
          <div class="alert alert-danger text-xs">{error}</div>
        {/if}

        <div class="field">
          <label for="admin-receive-token">Ecash Bearer Token</label>
          <textarea
            id="admin-receive-token"
            class="textarea mono"
            rows={4}
            bind:value={tokenInput}
            placeholder="scashA..."
            spellcheck="false"
            disabled={receiving}
            required
          ></textarea>
          <span class="field-hint">
            Verified against your store's connected mint allowlist and immediately swapped via FRI STARK proof to fresh store-owned notes.
          </span>
        </div>

        <div class="row" style="justify-content: flex-end; margin-top: auto;">
          <button
            type="submit"
            class="btn btn-primary"
            disabled={receiving || !tokenInput.trim()}
          >
            {#if receiving}
              <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
              Swapping &amp; Redeeming…
            {:else}
              Redeem Ecash Token
            {/if}
          </button>
        </div>
      </form>
    {/if}
  </div>
</div>

<style>
  .receipt-card {
    padding: 14px;
    border-radius: var(--radius-sm);
    background: var(--success-bg);
    border: 1px solid var(--success-border);
    color: #065f46;
  }

  .receipt-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px;
  }

  @media (max-width: 520px) {
    .receipt-grid {
      grid-template-columns: 1fr;
    }
  }
</style>
