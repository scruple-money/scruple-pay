<script lang="ts">
  import { api, ApiError } from '../../lib/api';
  import { auth } from '../../lib/auth.svelte';
  import {
    DUST_FLOOR_GRAINS,
    formatGrainsAsXsl,
    parseXslToGrains,
    truncateMiddle,
  } from '../../lib/format';
  import { router } from '../../lib/router.svelte';
  import { toast } from '../../lib/toast.svelte';
  import type { EstimateFeeResponse, SendCoinsResponse, WalletBalance } from '../../lib/types';
  import CopyButton from '../CopyButton.svelte';

  interface Props {
    storeId: string;
    balance: WalletBalance | null;
    canManage: boolean;
    onsent: () => void;
  }

  let { storeId, balance, canManage, onsent }: Props = $props();

  let recipient = $state('');
  let amountXsl = $state('');
  let sendMaxActive = $state(false);
  let feeRate = $state(1);
  let feeRateInitialized = $state(false);
  let fastFluff = $state(false);
  let note = $state('');
  let totpCode = $state('');

  let estimating = $state(false);
  let estimate = $state<EstimateFeeResponse | null>(null);
  let estimateError = $state<string | null>(null);

  let sending = $state(false);
  let sendError = $state<string | null>(null);
  let lastBroadcast = $state<SendCoinsResponse | null>(null);

  // Sync suggested fee rate once balance loads (unless user already edited it)
  $effect(() => {
    if (balance && !feeRateInitialized) {
      feeRate = Math.max(1, balance.recommended_fee_per_byte || 1);
      feeRateInitialized = true;
    }
  });

  // Reset form state cleanly if store changes
  $effect(() => {
    const _id = storeId;
    void _id;
    recipient = '';
    amountXsl = '';
    sendMaxActive = false;
    feeRateInitialized = false;
    fastFluff = false;
    note = '';
    totpCode = '';
    estimate = null;
    estimateError = null;
    sendError = null;
    lastBroadcast = null;
  });

  async function runFeeEstimate(useMax = false) {
    estimateError = null;
    const addr = recipient.trim();
    if (!addr) {
      if (useMax) {
        estimateError = 'Enter a recipient address first to calculate the exact Send Max amount.';
      }
      return;
    }

    const rate = Math.max(1, Math.floor(Number(feeRate) || 1));
    feeRate = rate;

    if (useMax) {
      if (balance && balance.confirmed_spendable_grains < DUST_FLOOR_GRAINS) {
        estimateError = `Spendable balance is below the dust floor (${formatGrainsAsXsl(DUST_FLOOR_GRAINS)} XSL).`;
        return;
      }
      estimating = true;
      try {
        // First estimate with dust floor to get exact max_sendable_grains for this fee rate
        const probe = await api.estimateWalletFee(storeId, {
          recipient_address: addr,
          amount_grains: DUST_FLOOR_GRAINS,
          fee_rate_grains_per_byte: rate,
        });
        if (probe.max_sendable_grains < DUST_FLOOR_GRAINS) {
          estimate = null;
          sendMaxActive = false;
          estimateError = 'Spendable balance is insufficient to cover network fees and dust floor.';
          return;
        }
        amountXsl = probe.max_sendable_xsl;
        sendMaxActive = true;
        // Re-estimate with exact max sendable amount so tx_bytes / fee / input_count match full sweep
        try {
          estimate = await api.estimateWalletFee(storeId, {
            recipient_address: addr,
            amount_grains: probe.max_sendable_grains,
            fee_rate_grains_per_byte: rate,
          });
        } catch {
          estimate = probe;
        }
      } catch (err) {
        sendMaxActive = false;
        estimate = null;
        estimateError = err instanceof ApiError ? err.message : 'Failed to calculate Send Max.';
      } finally {
        estimating = false;
      }
      return;
    }

    const parsed = parseXslToGrains(amountXsl);
    if (!parsed.ok) {
      estimateError = parsed.error;
      return;
    }
    if (parsed.grains < DUST_FLOOR_GRAINS) {
      estimateError = `Amount must be at least ${formatGrainsAsXsl(DUST_FLOOR_GRAINS)} XSL (dust floor).`;
      return;
    }

    estimating = true;
    try {
      estimate = await api.estimateWalletFee(storeId, {
        recipient_address: addr,
        amount_grains: parsed.grains,
        fee_rate_grains_per_byte: rate,
      });
    } catch (err) {
      estimate = null;
      estimateError = err instanceof ApiError ? err.message : 'Fee estimation failed.';
    } finally {
      estimating = false;
    }
  }

  function handleAmountInput() {
    sendMaxActive = false;
    estimate = null;
    estimateError = null;
  }

  function handleFeeRateChange() {
    estimate = null;
    estimateError = null;
    if (sendMaxActive && recipient.trim()) {
      void runFeeEstimate(true);
    }
  }

  async function handleSend(e: SubmitEvent) {
    e.preventDefault();
    sendError = null;
    estimateError = null;

    const addr = recipient.trim();
    if (!addr) {
      sendError = 'Recipient Scruple address is required.';
      return;
    }

    const parsed = parseXslToGrains(amountXsl);
    if (!parsed.ok) {
      sendError = parsed.error;
      return;
    }
    if (parsed.grains < DUST_FLOOR_GRAINS) {
      sendError = `Minimum send amount is ${formatGrainsAsXsl(DUST_FLOOR_GRAINS)} XSL (${DUST_FLOOR_GRAINS} grains).`;
      return;
    }

    const cleanedTotp = totpCode.replace(/\s+/g, '');
    if (!/^\d{6}$/.test(cleanedTotp)) {
      sendError = 'Enter a valid 6-digit code from your authenticator app.';
      return;
    }

    const rate = Math.max(1, Math.floor(Number(feeRate) || 1));

    sending = true;
    try {
      const res = await api.sendWalletCoins(storeId, {
        recipient_address: addr,
        amount_xsl: parsed.normalized,
        fee_rate_grains_per_byte: rate,
        fast_fluff: fastFluff,
        note: note.trim() || undefined,
        totp_code: cleanedTotp,
      });
      lastBroadcast = res;
      amountXsl = '';
      sendMaxActive = false;
      totpCode = '';
      note = '';
      estimate = null;
      toast.success(`Broadcast ${res.amount_xsl} XSL (${truncateMiddle(res.txid, 10, 8)}).`);
      onsent();
    } catch (err) {
      if (err instanceof ApiError) {
        if (err.code === 'TOTP_SETUP_REQUIRED') {
          auth.setTotpEnabled(false);
          sendError = '2FA must be enabled on your account before sending coins.';
        } else if (err.code === 'TOTP_INVALID' || err.code === 'INVALID_TOTP') {
          sendError = 'Invalid or already-used 6-digit authenticator code. Wait for the next code and try again.';
        } else {
          sendError = err.message;
        }
      } else {
        sendError = 'Failed to broadcast transaction.';
      }
    } finally {
      sending = false;
    }
  }
</script>

<div class="card" style="display: flex; flex-direction: column;">
  <div class="card-header">
    <div>
      <h2 style="font-size: 15px;">Send Scruple</h2>
      <p class="text-xs muted">Sweep to cold storage or pay an external Scruple address.</p>
    </div>
    <span class="badge badge-accent">2FA Enforced</span>
  </div>

  <div class="card-body stack" style="flex: 1;">
    {#if !canManage}
      <div class="alert alert-info">
        <div>
          <strong>Owner permission required</strong>
          <p class="text-xs" style="margin-top: 3px;">
            Only store owners or global administrators can initiate outgoing transfers from this hot wallet.
          </p>
        </div>
      </div>
    {:else if !auth.totpEnabled}
      <div class="totp-gate">
        <div class="alert alert-warning" style="width: 100%;">
          <div>
            <strong>Two-Factor Authentication (2FA) is required to send funds</strong>
            <p class="text-xs" style="margin-top: 4px;">
              ScruplePay strictly blocks all outgoing hot-wallet transfers unless your account has TOTP 2FA enabled. Set up an authenticator app in Account Security first.
            </p>
          </div>
        </div>
        <button
          type="button"
          class="btn btn-primary"
          onclick={() => router.navigate('/admin/security')}
        >
          Enable 2FA in Account Security →
        </button>
      </div>
    {:else}
      {#if lastBroadcast}
        <div class="broadcast-card">
          <div class="row" style="justify-content: space-between; margin-bottom: 8px;">
            <span class="badge badge-success">Transaction Broadcast</span>
            <button
              type="button"
              class="btn btn-ghost btn-xs"
              onclick={() => { lastBroadcast = null; }}
            >
              Dismiss
            </button>
          </div>

          <div class="broadcast-grid text-xs">
            <div>
              <span class="muted">Amount Sent</span>
              <div class="mono tabular" style="font-weight: 700; font-size: 13.5px;">
                {lastBroadcast.amount_xsl} XSL
              </div>
            </div>
            <div>
              <span class="muted">Network Fee</span>
              <div class="mono tabular" style="font-weight: 600;">
                {lastBroadcast.fee_xsl} XSL ({lastBroadcast.tx_bytes} B)
              </div>
            </div>
            <div>
              <span class="muted">Change Returned</span>
              <div class="mono tabular" style="font-weight: 600;">
                {lastBroadcast.change_xsl} XSL
              </div>
            </div>
          </div>

          <div class="row" style="justify-content: space-between; margin-top: 10px; padding-top: 8px; border-top: 1px solid var(--success-border);">
            <span class="mono text-xs" title={lastBroadcast.txid}>
              txid: {truncateMiddle(lastBroadcast.txid, 14, 12)}
            </span>
            <CopyButton text={lastBroadcast.txid} label="Copy TXID" size="xs" />
          </div>
        </div>
      {/if}

      <form class="stack" onsubmit={handleSend}>
        {#if sendError}
          <div class="alert alert-danger">{sendError}</div>
        {/if}

        <div class="field">
          <label for="send-recipient">Recipient Address</label>
          <input
            id="send-recipient"
            class="input mono"
            type="text"
            bind:value={recipient}
            oninput={() => { estimate = null; estimateError = null; }}
            placeholder={auth.network === 'mainnet' ? 'xsl1p... or xsl1z...' : auth.network === 'testnet' ? 'txsl1p...' : 'dxsl1p...'}
            spellcheck="false"
            required
          />
          <span class="field-hint">
            Supports canonical Bech32m (v1 single-sig / v2 multisig) and legacy hex addresses.
          </span>
        </div>

        <div class="form-grid">
          <div class="field">
            <div class="row" style="justify-content: space-between;">
              <label for="send-amount">Amount (XSL)</label>
              <button
                type="button"
                class="max-btn"
                class:max-btn-active={sendMaxActive}
                disabled={estimating || sending}
                onclick={() => runFeeEstimate(true)}
              >
                {estimating && sendMaxActive ? 'Calculating…' : sendMaxActive ? 'Max Selected' : 'Send Max'}
              </button>
            </div>
            <input
              id="send-amount"
              class="input mono tabular"
              type="text"
              inputmode="decimal"
              bind:value={amountXsl}
              oninput={handleAmountInput}
              placeholder="0.00000000"
              required
            />
            {#if balance}
              <span class="field-hint tabular">
                Spendable: {balance.confirmed_spendable_xsl} XSL
              </span>
            {/if}
          </div>

          <div class="field">
            <div class="row" style="justify-content: space-between;">
              <label for="send-fee-rate">Fee Rate (gr/B)</label>
              {#if balance}
                <button
                  type="button"
                  class="max-btn"
                  onclick={() => {
                    feeRate = Math.max(1, balance.recommended_fee_per_byte || 1);
                    handleFeeRateChange();
                  }}
                >
                  Suggested: {balance.recommended_fee_per_byte}
                </button>
              {/if}
            </div>
            <input
              id="send-fee-rate"
              class="input mono tabular"
              type="number"
              min="1"
              step="1"
              bind:value={feeRate}
              onchange={handleFeeRateChange}
              required
            />
            <span class="field-hint">Minimum relay fee is 1 grain/byte.</span>
          </div>
        </div>

        {#if estimateError}
          <div class="alert alert-warning text-xs">{estimateError}</div>
        {/if}

        {#if estimate}
          <div class="estimate-strip text-xs tabular">
            <div>
              <span class="muted">Est. Fee:</span>
              <strong class="mono">{estimate.fee_xsl} XSL</strong>
              <span class="muted">({estimate.fee_grains} gr · {estimate.tx_bytes} B · {estimate.input_count} {estimate.input_count === 1 ? 'in' : 'ins'})</span>
            </div>
            <div>
              <span class="muted">Change:</span>
              <strong class="mono">{estimate.has_change ? `${estimate.change_xsl} XSL` : 'None (absorbed)'}</strong>
            </div>
          </div>
        {/if}

        <div class="form-grid">
          <div class="field">
            <label for="send-totp">6-Digit 2FA Code</label>
            <input
              id="send-totp"
              class="input mono tabular"
              style="letter-spacing: 0.16em; font-weight: 600;"
              type="text"
              inputmode="numeric"
              maxlength={8}
              bind:value={totpCode}
              placeholder="000000"
              autocomplete="one-time-code"
              required
            />
            <span class="field-hint">Live authenticator code only (recovery codes not accepted).</span>
          </div>

          <div class="field">
            <label for="send-note">Internal Note <span class="muted">(optional)</span></label>
            <input
              id="send-note"
              class="input"
              type="text"
              maxlength={160}
              bind:value={note}
              placeholder="Cold vault sweep"
            />
            <label class="row text-xs muted" style="margin-top: 4px; cursor: pointer;">
              <input type="checkbox" bind:checked={fastFluff} />
              <span>Fast fluff relay (skip Dandelion++ stem)</span>
            </label>
          </div>
        </div>

        <div class="row-wrap" style="justify-content: space-between; padding-top: 6px; border-top: 1px solid var(--border);">
          <button
            type="button"
            class="btn btn-sm"
            disabled={estimating || sending || !recipient.trim() || !amountXsl.trim()}
            onclick={() => runFeeEstimate(false)}
          >
            {estimating ? 'Estimating…' : 'Estimate Fee'}
          </button>

          <button type="submit" class="btn btn-primary" disabled={sending}>
            {#if sending}
              <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
              Signing &amp; Broadcasting…
            {:else}
              Sign &amp; Send XSL
            {/if}
          </button>
        </div>
      </form>
    {/if}
  </div>
</div>

<style>
  .totp-gate {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 14px;
    padding: 4px 0;
  }

  .broadcast-card {
    padding: 14px;
    border-radius: var(--radius-sm);
    background: var(--success-bg);
    border: 1px solid var(--success-border);
    color: #065f46;
  }

  .broadcast-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px;
  }

  @media (max-width: 520px) {
    .broadcast-grid {
      grid-template-columns: 1fr;
    }
  }

  .max-btn {
    border: 1px solid var(--border-strong);
    background: var(--surface-subtle);
    color: var(--text-secondary);
    font-family: inherit;
    font-size: 11px;
    font-weight: 600;
    padding: 1px 7px;
    border-radius: 4px;
    cursor: pointer;
  }

  .max-btn:hover:not(:disabled) {
    border-color: var(--accent);
    color: var(--accent);
    background: var(--accent-soft);
  }

  .max-btn-active {
    border-color: var(--accent);
    background: var(--accent-soft);
    color: var(--accent);
  }

  .estimate-strip {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 9px 12px;
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
    border: 1px solid var(--border);
  }
</style>
