<script lang="ts">
  import { api, ApiError } from '../../lib/api';
  import { auth } from '../../lib/auth.svelte';
  import {
    DUST_FLOOR_GRAINS,
    formatGrainsAsXsl,
    formatUnixTimestamp,
    parseXslToGrains,
    truncateMiddle,
  } from '../../lib/format';
  import { router } from '../../lib/router.svelte';
  import { toast } from '../../lib/toast.svelte';
  import type {
    EcashMeltResponse,
    EcashMintClaimResponse,
    EcashMintQuoteResponse,
    EcashMintSummary,
    EcashSendResponse,
    MeltSpeed,
  } from '../../lib/types';
  import CopyButton from '../CopyButton.svelte';
  import QrCode from '../QrCode.svelte';
  import StatusBadge from '../StatusBadge.svelte';

  interface Props {
    storeId: string;
    mints: EcashMintSummary[];
    canManage: boolean;
    totpEnabled: boolean;
    onmutated: () => void;
  }

  let { storeId, mints, canManage, totpEnabled, onmutated }: Props = $props();

  type PanelMode = 'send' | 'melt' | 'mint';
  let mode = $state<PanelMode>('send');
  let selectedFedId = $state('');

  // Send token state
  let sendAmountXsl = $state('');
  let sendMemo = $state('');
  let sendTotp = $state('');
  let sending = $state(false);
  let sendError = $state<string | null>(null);
  let lastSend = $state<EcashSendResponse | null>(null);

  // Melt to on-chain state
  let meltAddress = $state('');
  let meltAmountXsl = $state('');
  let meltSpeed = $state<MeltSpeed>('batched');
  let meltTotp = $state('');
  let melting = $state(false);
  let meltError = $state<string | null>(null);
  let lastMelt = $state<EcashMeltResponse | null>(null);

  // Mint from on-chain state
  let mintAmountXsl = $state('');
  let quotingMint = $state(false);
  let mintQuoteError = $state<string | null>(null);
  let activeQuote = $state<EcashMintQuoteResponse | null>(null);
  let activeQuoteFedId = $state<string | null>(null);
  let claimingMint = $state(false);
  let claimError = $state<string | null>(null);
  let lastClaim = $state<EcashMintClaimResponse | null>(null);

  const effectiveTotpEnabled = $derived(auth.totpEnabled || totpEnabled);

  const selectedMint = $derived(
    mints.find((m) => m.federation_id === selectedFedId) ??
      mints.find((m) => m.is_primary) ??
      mints[0] ??
      null
  );

  // Keep selectedFedId valid whenever mints or store change
  $effect(() => {
    if (mints.length === 0) {
      selectedFedId = '';
    } else if (!mints.some((m) => m.federation_id === selectedFedId)) {
      const primary = mints.find((m) => m.is_primary) ?? mints[0];
      selectedFedId = primary.federation_id;
    }
  });

  // Clear active mint quote if user switches mint dropdown so Claim never targets the wrong federation
  $effect(() => {
    const fed = selectedFedId;
    if (activeQuoteFedId && fed !== activeQuoteFedId) {
      activeQuote = null;
      activeQuoteFedId = null;
      claimError = null;
    }
  });

  // Reset form state cleanly on store switch
  $effect(() => {
    const _id = storeId;
    void _id;
    sendAmountXsl = '';
    sendMemo = '';
    sendTotp = '';
    sendError = null;
    lastSend = null;
    meltAddress = '';
    meltAmountXsl = '';
    meltSpeed = 'batched';
    meltTotp = '';
    meltError = null;
    lastMelt = null;
    mintAmountXsl = '';
    mintQuoteError = null;
    activeQuote = null;
    activeQuoteFedId = null;
    claimError = null;
    lastClaim = null;
  });

  function mapTotpActionError(err: unknown, actionLabel: string, fallback: string): string {
    if (err instanceof ApiError) {
      if (err.code === 'TOTP_SETUP_REQUIRED') {
        auth.setTotpEnabled(false);
        return `2FA must be enabled on your account before ${actionLabel}.`;
      }
      if (err.code === 'TOTP_INVALID' || err.code === 'INVALID_TOTP') {
        return 'Invalid or already-used 6-digit authenticator code. Wait for the next code and try again.';
      }
      return err.message;
    }
    return fallback;
  }

  async function handleSendToken(e: SubmitEvent) {
    e.preventDefault();
    sendError = null;
    if (!selectedMint) {
      sendError = 'Select a connected mint first.';
      return;
    }

    const parsed = parseXslToGrains(sendAmountXsl);
    if (!parsed.ok) {
      sendError = parsed.error;
      return;
    }
    if (parsed.grains < 1) {
      sendError = 'Minimum ecash send is 0.00000001 XSL (1 grain).';
      return;
    }

    const cleanedTotp = sendTotp.replace(/\s+/g, '');
    if (!/^\d{6}$/.test(cleanedTotp)) {
      sendError = 'Enter a valid 6-digit code from your authenticator app.';
      return;
    }

    sending = true;
    try {
      const res = await api.sendEcash(storeId, {
        federation_id: selectedMint.federation_id,
        amount_grains: parsed.grains,
        memo: sendMemo.trim() || undefined,
        totp_code: cleanedTotp,
      });
      lastSend = res;
      sendAmountXsl = '';
      sendMemo = '';
      sendTotp = '';
      toast.success(`Created ${res.amount_xsl} XSL bearer token.`);
      onmutated();
    } catch (err) {
      sendError = mapTotpActionError(err, 'sending ecash', 'Failed to create ecash token.');
    } finally {
      sending = false;
    }
  }

  async function handleMelt(e: SubmitEvent) {
    e.preventDefault();
    meltError = null;
    if (!selectedMint) {
      meltError = 'Select a connected mint first.';
      return;
    }

    const addr = meltAddress.trim();
    if (!addr) {
      meltError = 'Destination Scruple address is required.';
      return;
    }

    const parsed = parseXslToGrains(meltAmountXsl);
    if (!parsed.ok) {
      meltError = parsed.error;
      return;
    }
    if (parsed.grains < DUST_FLOOR_GRAINS) {
      meltError = `Minimum L1 melt amount is ${formatGrainsAsXsl(DUST_FLOOR_GRAINS)} XSL (5,000 grains dust floor).`;
      return;
    }

    const cleanedTotp = meltTotp.replace(/\s+/g, '');
    if (!/^\d{6}$/.test(cleanedTotp)) {
      meltError = 'Enter a valid 6-digit code from your authenticator app.';
      return;
    }

    melting = true;
    try {
      const res = await api.meltEcash(storeId, {
        federation_id: selectedMint.federation_id,
        address: addr,
        amount_grains: parsed.grains,
        speed: meltSpeed,
        totp_code: cleanedTotp,
      });
      lastMelt = res;
      meltAmountXsl = '';
      meltTotp = '';
      toast.success(`Melt requested for ${res.amount_xsl} XSL (${res.status}).`);
      onmutated();
    } catch (err) {
      meltError = mapTotpActionError(err, 'melting ecash', 'Failed to melt ecash to on-chain XSL.');
    } finally {
      melting = false;
    }
  }

  async function handleMintQuote(e: SubmitEvent) {
    e.preventDefault();
    mintQuoteError = null;
    claimError = null;
    lastClaim = null;
    if (!selectedMint) {
      mintQuoteError = 'Select a connected mint first.';
      return;
    }

    const parsed = parseXslToGrains(mintAmountXsl);
    if (!parsed.ok) {
      mintQuoteError = parsed.error;
      return;
    }
    if (parsed.grains < DUST_FLOOR_GRAINS) {
      mintQuoteError = `Minimum L1 mint deposit is ${formatGrainsAsXsl(DUST_FLOOR_GRAINS)} XSL (5,000 grains dust floor).`;
      return;
    }

    const targetFedId = selectedMint.federation_id;
    quotingMint = true;
    try {
      activeQuote = await api.createEcashMintQuote(storeId, {
        federation_id: targetFedId,
        amount_grains: parsed.grains,
      });
      activeQuoteFedId = targetFedId;
      toast.success('On-chain mint deposit address generated.');
    } catch (err) {
      mintQuoteError = err instanceof ApiError ? err.message : 'Failed to create mint quote.';
    } finally {
      quotingMint = false;
    }
  }

  async function handleClaimMint() {
    const targetFedId = activeQuoteFedId ?? selectedMint?.federation_id;
    if (!targetFedId || !activeQuote) return;
    claimError = null;
    claimingMint = true;
    try {
      const res = await api.claimEcashMintQuote(storeId, {
        federation_id: targetFedId,
        quote_id: activeQuote.quote_id,
      });
      lastClaim = res;
      if (res.minted_grains > 0) {
        toast.success(`Minted ${res.minted_xsl} XSL in fresh ecash notes.`);
        activeQuote = null;
        activeQuoteFedId = null;
        mintAmountXsl = '';
        onmutated();
      } else {
        activeQuote = { ...activeQuote, state: res.state };
        toast.push(`Mint quote status: ${res.state}.`, 'info');
      }
    } catch (err) {
      claimError = err instanceof ApiError ? err.message : 'Failed to claim ecash from quote.';
    } finally {
      claimingMint = false;
    }
  }
</script>

<div class="card" style="display: flex; flex-direction: column;">
  <div class="card-header">
    <div>
      <h2 style="font-size: 15px;">Withdraw, Melt &amp; Mint</h2>
      <p class="text-xs muted">Create bearer tokens, melt ecash to L1 Scruple, or deposit on-chain XSL.</p>
    </div>
    <span class="badge badge-accent">2FA on Send / Melt</span>
  </div>

  <div class="card-body stack" style="flex: 1;">
    <!-- Sub-mode Tabs -->
    <div class="sub-tabs" role="tablist" aria-label="Ecash actions">
      <button
        type="button"
        role="tab"
        aria-selected={mode === 'send'}
        class="sub-tab"
        class:sub-tab-active={mode === 'send'}
        onclick={() => { mode = 'send'; }}
      >
        Send Token
      </button>
      <button
        type="button"
        role="tab"
        aria-selected={mode === 'melt'}
        class="sub-tab"
        class:sub-tab-active={mode === 'melt'}
        onclick={() => { mode = 'melt'; }}
      >
        Melt to On-Chain
      </button>
      <button
        type="button"
        role="tab"
        aria-selected={mode === 'mint'}
        class="sub-tab"
        class:sub-tab-active={mode === 'mint'}
        onclick={() => { mode = 'mint'; }}
      >
        Mint from L1
      </button>
    </div>

    {#if !canManage}
      <div class="alert alert-info text-xs">
        <div>
          <strong>Owner permission required</strong>
          <p style="margin-top: 3px;">
            Only store owners or global administrators can send tokens, melt to on-chain XSL, or mint ecash.
          </p>
        </div>
      </div>
    {:else if mints.length === 0}
      <div class="alert alert-warning text-xs">
        <div>
          <strong>No connected mints</strong>
          <p style="margin-top: 3px;">Connect a <span class="mono">scruple-mint</span> federation above first.</p>
        </div>
      </div>
    {:else if (mode === 'send' || mode === 'melt') && !effectiveTotpEnabled}
      <div class="totp-gate">
        <div class="alert alert-warning" style="width: 100%;">
          <div>
            <strong>Two-Factor Authentication (2FA) is required to withdraw ecash</strong>
            <p class="text-xs" style="margin-top: 4px;">
              ScruplePay strictly blocks outgoing ecash token sends and L1 melts unless your account has TOTP 2FA enabled. Set up an authenticator app in Account Security first.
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
      <!-- Shared Mint Selector -->
      <div class="field">
        <label for="ecash-action-mint">Mint Federation</label>
        <select id="ecash-action-mint" class="select" bind:value={selectedFedId}>
          {#each mints as m (m.federation_id)}
            <option value={m.federation_id}>
              {m.name} — {m.balance_xsl} XSL ({m.unspent_note_count} notes)
            </option>
          {/each}
        </select>
        {#if selectedMint && mode !== 'mint'}
          <span class="field-hint tabular">
            Balance: <strong>{selectedMint.balance_xsl} XSL</strong> · Max single spend (4 notes): <strong>{selectedMint.max_single_send_xsl} XSL</strong>
          </span>
        {/if}
      </div>

      <!-- SUB-MODE 1: SEND ECASH TOKEN -->
      {#if mode === 'send'}
        {#if lastSend}
          <div class="result-card stack" style="gap: 10px;">
            <div class="row" style="justify-content: space-between;">
              <span class="badge badge-success">Ecash Token Created ({lastSend.amount_xsl} XSL)</span>
              <button type="button" class="btn btn-ghost btn-xs" onclick={() => { lastSend = null; }}>
                Dismiss
              </button>
            </div>

            <div class="qr-center">
              <QrCode value={lastSend.token} size={172} label="Generated ecash bearer token QR" />
            </div>

            <div class="token-box mono">{lastSend.token}</div>

            <div class="row-wrap" style="justify-content: space-between;">
              <span class="text-xs tabular">
                Fee: <strong class="mono">{lastSend.fee_grains} gr</strong> · Change: <strong class="mono">{formatGrainsAsXsl(lastSend.change_grains)} XSL</strong>
              </span>
              <CopyButton text={lastSend.token} label="Copy scashA Token" copiedLabel="Token Copied" variant="primary" size="sm" />
            </div>
          </div>
        {/if}

        <form class="stack" onsubmit={handleSendToken}>
          {#if sendError}
            <div class="alert alert-danger text-xs">{sendError}</div>
          {/if}

          <div class="form-grid">
            <div class="field">
              <div class="row" style="justify-content: space-between;">
                <label for="ecash-send-amount">Amount (XSL)</label>
                {#if selectedMint && selectedMint.max_single_send_grains >= 1}
                  <button
                    type="button"
                    class="max-btn"
                    onclick={() => {
                      sendAmountXsl = formatGrainsAsXsl(selectedMint.max_single_send_grains);
                    }}
                  >
                    Max ({selectedMint.max_single_send_xsl})
                  </button>
                {/if}
              </div>
              <input
                id="ecash-send-amount"
                class="input mono tabular"
                type="text"
                inputmode="decimal"
                bind:value={sendAmountXsl}
                placeholder="0.50000000"
                required
              />
            </div>

            <div class="field">
              <label for="ecash-send-totp">6-Digit 2FA Code</label>
              <input
                id="ecash-send-totp"
                class="input mono tabular"
                style="letter-spacing: 0.16em; font-weight: 600;"
                type="text"
                inputmode="numeric"
                maxlength={8}
                bind:value={sendTotp}
                placeholder="000000"
                autocomplete="one-time-code"
                required
              />
            </div>
          </div>

          <div class="field">
            <label for="ecash-send-memo">Token Memo <span class="muted">(optional)</span></label>
            <input
              id="ecash-send-memo"
              class="input"
              type="text"
              maxlength={200}
              bind:value={sendMemo}
              placeholder="Merchant withdrawal"
            />
          </div>

          <div class="row" style="justify-content: flex-end; padding-top: 6px; border-top: 1px solid var(--border);">
            <button type="submit" class="btn btn-primary" disabled={sending}>
              {#if sending}
                <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
                Proving &amp; Generating Token…
              {:else}
                Generate Ecash Token
              {/if}
            </button>
          </div>
        </form>

      <!-- SUB-MODE 2: MELT TO ON-CHAIN XSL -->
      {:else if mode === 'melt'}
        {#if lastMelt}
          <div class="result-card stack" style="gap: 8px;">
            <div class="row" style="justify-content: space-between;">
              <div class="row" style="gap: 6px;">
                <span class="badge badge-success">Melt Submitted</span>
                <StatusBadge status={lastMelt.status} />
              </div>
              <button type="button" class="btn btn-ghost btn-xs" onclick={() => { lastMelt = null; }}>
                Dismiss
              </button>
            </div>

            <div class="melt-grid text-xs">
              <div>
                <span class="muted">Amount</span>
                <div class="mono tabular" style="font-weight: 700;">{lastMelt.amount_xsl} XSL</div>
              </div>
              <div>
                <span class="muted">Fee Reserve</span>
                <div class="mono tabular" style="font-weight: 600;">{lastMelt.fee_reserve_grains.toLocaleString()} gr</div>
              </div>
              <div>
                <span class="muted">Quote ID</span>
                <div class="mono" title={lastMelt.quote_id}>{truncateMiddle(lastMelt.quote_id, 10, 6)}</div>
              </div>
            </div>

            {#if lastMelt.l1_txid}
              <div class="row" style="justify-content: space-between; padding-top: 8px; border-top: 1px solid var(--success-border);">
                <span class="mono text-xs" title={lastMelt.l1_txid}>
                  L1 TXID: {truncateMiddle(lastMelt.l1_txid, 12, 10)}
                </span>
                <CopyButton text={lastMelt.l1_txid} label="Copy TXID" size="xs" />
              </div>
            {:else}
              <p class="text-xs">
                Melt status is tracked automatically in the background; L1 TXID will appear in Ecash Transactions once broadcast.
              </p>
            {/if}
          </div>
        {/if}

        <form class="stack" onsubmit={handleMelt}>
          {#if meltError}
            <div class="alert alert-danger text-xs">{meltError}</div>
          {/if}

          <div class="field">
            <label for="melt-addr">Destination Scruple Address</label>
            <input
              id="melt-addr"
              class="input mono"
              type="text"
              bind:value={meltAddress}
              placeholder={auth.network === 'mainnet' ? 'xsl1p... or xsl1z...' : auth.network === 'testnet' ? 'txsl1p...' : 'dxsl1p...'}
              spellcheck="false"
              required
            />
            <span class="field-hint">Sweep ecash directly to your cold storage address or external wallet.</span>
          </div>

          <div class="form-grid">
            <div class="field">
              <label for="melt-amount">Amount (XSL)</label>
              <input
                id="melt-amount"
                class="input mono tabular"
                type="text"
                inputmode="decimal"
                bind:value={meltAmountXsl}
                placeholder="1.00000000"
                required
              />
              <span class="field-hint">Minimum 0.00005 XSL (5,000 grains L1 dust floor).</span>
            </div>

            <div class="field">
              <label for="melt-speed">L1 Broadcast Speed</label>
              <select id="melt-speed" class="select" bind:value={meltSpeed}>
                <option value="batched">Batched (lower fee)</option>
                <option value="immediate">Immediate (faster L1 broadcast)</option>
              </select>
              {#if selectedMint}
                <span class="field-hint">
                  Min fee reserve: {selectedMint.min_melt_fee_reserve_grains.toLocaleString()} grains.
                </span>
              {/if}
            </div>
          </div>

          <div class="field" style="max-width: 240px;">
            <label for="melt-totp">6-Digit 2FA Code</label>
            <input
              id="melt-totp"
              class="input mono tabular"
              style="letter-spacing: 0.16em; font-weight: 600;"
              type="text"
              inputmode="numeric"
              maxlength={8}
              bind:value={meltTotp}
              placeholder="000000"
              autocomplete="one-time-code"
              required
            />
          </div>

          <div class="row" style="justify-content: flex-end; padding-top: 6px; border-top: 1px solid var(--border);">
            <button type="submit" class="btn btn-primary" disabled={melting}>
              {#if melting}
                <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
                Proving &amp; Melting…
              {:else}
                Melt to On-Chain XSL
              {/if}
            </button>
          </div>
        </form>

      <!-- SUB-MODE 3: MINT FROM ON-CHAIN -->
      {:else}
        {#if lastClaim && lastClaim.minted_grains > 0}
          <div class="alert alert-success text-xs">
            <div class="spacer">
              <strong>Minted {lastClaim.minted_xsl} XSL</strong> into your ecash wallet.
            </div>
            <button type="button" class="btn btn-ghost btn-xs" onclick={() => { lastClaim = null; }}>
              Dismiss
            </button>
          </div>
        {/if}

        {#if activeQuote}
          <div class="quote-box stack" style="gap: 10px;">
            <div class="row-wrap" style="justify-content: space-between;">
              <div class="row" style="gap: 6px;">
                <strong class="text-sm">Deposit {activeQuote.amount_xsl} XSL</strong>
                <StatusBadge status={activeQuote.state} />
              </div>
              <button
                type="button"
                class="btn btn-ghost btn-xs"
                onclick={() => { activeQuote = null; activeQuoteFedId = null; claimError = null; }}
              >
                New Quote
              </button>
            </div>

            <div class="qr-center">
              <QrCode value={activeQuote.address} size={172} label="Mint L1 deposit address QR" />
            </div>

            <div class="detail-line">
              <div class="row" style="justify-content: space-between; margin-bottom: 4px;">
                <span class="text-xs muted">L1 Deposit Address</span>
                <CopyButton text={activeQuote.address} label="Copy Address" size="xs" />
              </div>
              <div class="mono text-xs" style="word-break: break-all;">{activeQuote.address}</div>
            </div>

            <div class="row-wrap text-xs muted" style="justify-content: space-between;">
              <span>Required confs: <strong>{activeQuote.required_confirmations}</strong></span>
              <span>Expires: <strong>{formatUnixTimestamp(activeQuote.expiry_unix)}</strong></span>
            </div>

            {#if claimError}
              <div class="alert alert-danger text-xs">{claimError}</div>
            {/if}

            <button
              type="button"
              class="btn btn-primary"
              style="width: 100%;"
              disabled={claimingMint}
              onclick={handleClaimMint}
            >
              {#if claimingMint}
                <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
                Checking &amp; Claiming Ecash…
              {:else}
                Claim Ecash
              {/if}
            </button>
          </div>
        {:else}
          <form class="stack" onsubmit={handleMintQuote}>
            {#if mintQuoteError}
              <div class="alert alert-danger text-xs">{mintQuoteError}</div>
            {/if}

            <div class="field">
              <label for="mint-quote-amount">Deposit Amount (XSL)</label>
              <input
                id="mint-quote-amount"
                class="input mono tabular"
                type="text"
                inputmode="decimal"
                bind:value={mintAmountXsl}
                placeholder="1.00000000"
                required
              />
              <span class="field-hint">
                Request an L1 deposit address from the mint to convert on-chain XSL into ecash notes (min 0.00005 XSL).
              </span>
            </div>

            <div class="row" style="justify-content: flex-end; padding-top: 6px; border-top: 1px solid var(--border);">
              <button type="submit" class="btn btn-primary" disabled={quotingMint}>
                {quotingMint ? 'Requesting Quote…' : 'Get L1 Deposit Address'}
              </button>
            </div>
          </form>
        {/if}
      {/if}
    {/if}
  </div>
</div>

<style>
  .sub-tabs {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 4px;
    padding: 3px;
    border-radius: var(--radius-sm);
    background: var(--surface-subtle);
    border: 1px solid var(--border);
  }

  .sub-tab {
    height: 30px;
    border: 1px solid transparent;
    border-radius: 5px;
    background: transparent;
    color: var(--text-secondary);
    font-family: inherit;
    font-size: 12.5px;
    font-weight: 600;
    cursor: pointer;
    transition: all 0.12s ease;
  }

  .sub-tab:hover:not(.sub-tab-active) {
    color: var(--text);
  }

  .sub-tab-active {
    background: var(--surface);
    color: var(--text);
    border-color: var(--border);
    box-shadow: var(--shadow-xs);
  }

  .totp-gate {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 14px;
    padding: 4px 0;
  }

  .result-card {
    padding: 14px;
    border-radius: var(--radius-sm);
    background: var(--success-bg);
    border: 1px solid var(--success-border);
    color: #065f46;
  }

  .qr-center {
    display: flex;
    justify-content: center;
  }

  .token-box {
    font-size: 11.5px;
    line-height: 1.45;
    word-break: break-all;
    padding: 10px;
    border-radius: 5px;
    background: var(--surface);
    border: 1px solid var(--success-border);
    color: var(--text);
    max-height: 110px;
    overflow-y: auto;
    user-select: all;
  }

  .melt-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 10px;
  }

  @media (max-width: 520px) {
    .melt-grid {
      grid-template-columns: 1fr;
    }
  }

  .quote-box {
    padding: 14px;
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
    border: 1px solid var(--border);
  }

  .detail-line {
    padding: 8px 10px;
    border-radius: 5px;
    background: var(--surface);
    border: 1px solid var(--border);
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
</style>
