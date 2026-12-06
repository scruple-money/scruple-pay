<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatDateTime } from '../lib/format';
  import { toast } from '../lib/toast.svelte';
  import type { TwoFactorSetupResponse, TwoFactorStatus } from '../lib/types';
  import CopyButton from '../components/CopyButton.svelte';
  import Modal from '../components/Modal.svelte';
  import QrCode from '../components/QrCode.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';

  let status = $state<TwoFactorStatus | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

  // Setup / Enable flow
  let setupData = $state<TwoFactorSetupResponse | null>(null);
  let startingSetup = $state(false);
  let setupError = $state<string | null>(null);
  let verifyCode = $state('');
  let enabling = $state(false);
  let enableError = $state<string | null>(null);

  // One-time recovery codes modal
  let revealedCodes = $state<string[] | null>(null);
  let revealedCodesTitle = $state('Save Your Recovery Codes');
  let codesSavedAck = $state(false);

  // Regenerate recovery codes modal
  let regenOpen = $state(false);
  let regenPassword = $state('');
  let regenCode = $state('');
  let regenSubmitting = $state(false);
  let regenError = $state<string | null>(null);

  // Disable 2FA modal
  let disableOpen = $state(false);
  let disablePassword = $state('');
  let disableCode = $state('');
  let disableSubmitting = $state(false);
  let disableError = $state<string | null>(null);

  // Derive primitive userId so auth.setTotpEnabled() updates never wipe modals or revealed codes
  const userId = $derived(auth.user?.id ?? null);

  async function loadStatus() {
    loading = true;
    error = null;
    try {
      const s = await api.getTwoFactorStatus();
      status = s;
      auth.setTotpEnabled(s.totp_enabled);
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to load 2FA security status.';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    if (userId) {
      void loadStatus();
    }
  });

  function formatBase32Groups(secret: string): string {
    return secret.replace(/(.{4})/g, '$1 ').trim();
  }

  async function handleStartSetup() {
    setupError = null;
    enableError = null;
    startingSetup = true;
    try {
      setupData = await api.setupTwoFactor();
      verifyCode = '';
    } catch (err) {
      setupError = err instanceof ApiError ? err.message : 'Could not initialize 2FA setup.';
    } finally {
      startingSetup = false;
    }
  }

  function cancelSetup() {
    setupData = null;
    verifyCode = '';
    enableError = null;
  }

  async function handleEnable(e: SubmitEvent) {
    e.preventDefault();
    enableError = null;
    const cleaned = verifyCode.replace(/\s+/g, '');
    if (!/^\d{6}$/.test(cleaned)) {
      enableError = 'Enter the 6-digit code shown in your authenticator app.';
      return;
    }
    enabling = true;
    try {
      const res = await api.enableTwoFactor({ code: cleaned });
      setupData = null;
      verifyCode = '';
      auth.setTotpEnabled(true);
      revealedCodesTitle = 'Two-Factor Authentication Enabled';
      revealedCodes = res.recovery_codes;
      codesSavedAck = false;
      toast.success('Two-factor authentication is now enabled.');
      await loadStatus();
    } catch (err) {
      enableError = err instanceof ApiError ? err.message : 'Invalid verification code.';
    } finally {
      enabling = false;
    }
  }

  function openRegenModal() {
    regenPassword = '';
    regenCode = '';
    regenError = null;
    regenOpen = true;
  }

  async function handleRegenerate(e: SubmitEvent) {
    e.preventDefault();
    regenError = null;
    const cleaned = regenCode.replace(/\s+/g, '');
    if (!/^\d{6}$/.test(cleaned)) {
      regenError = 'Enter a valid 6-digit code from your authenticator app.';
      return;
    }
    regenSubmitting = true;
    try {
      const res = await api.regenerateRecoveryCodes({
        password: regenPassword,
        code: cleaned,
      });
      regenOpen = false;
      revealedCodesTitle = 'New Recovery Codes Generated';
      revealedCodes = res.recovery_codes;
      codesSavedAck = false;
      toast.success('Old recovery codes invalidated. Save your new codes.');
      await loadStatus();
    } catch (err) {
      regenError = err instanceof ApiError ? err.message : 'Failed to regenerate recovery codes.';
    } finally {
      regenSubmitting = false;
    }
  }

  function openDisableModal() {
    disablePassword = '';
    disableCode = '';
    disableError = null;
    disableOpen = true;
  }

  async function handleDisable(e: SubmitEvent) {
    e.preventDefault();
    disableError = null;
    const cleaned = disableCode.trim();
    if (!cleaned) {
      disableError = 'Enter a 6-digit authenticator code or unused recovery code.';
      return;
    }
    disableSubmitting = true;
    try {
      await api.disableTwoFactor({
        password: disablePassword,
        code: cleaned,
      });
      disableOpen = false;
      auth.setTotpEnabled(false);
      toast.success('Two-factor authentication disabled.');
      await loadStatus();
    } catch (err) {
      disableError = err instanceof ApiError ? err.message : 'Failed to disable 2FA.';
    } finally {
      disableSubmitting = false;
    }
  }

  function downloadRecoveryCodes() {
    if (!revealedCodes) return;
    const account = auth.user?.email ?? 'account';
    const content = [
      `ScruplePay 2FA Recovery Codes (${account})`,
      `Generated: ${new Date().toISOString()}`,
      '',
      'Each code can be used ONCE to sign in or disable 2FA if you lose your authenticator device.',
      'Note: Recovery codes cannot be used to authorize hot-wallet coin sends.',
      '',
      ...revealedCodes.map((c, idx) => `${String(idx + 1).padStart(2, ' ')}. ${c}`),
      '',
    ].join('\n');
    const blob = new Blob([content], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = 'scruplepay-recovery-codes.txt';
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    URL.revokeObjectURL(url);
  }

  function dismissRecoveryCodes() {
    if (!codesSavedAck) return;
    revealedCodes = null;
    codesSavedAck = false;
  }

  const recoveryCodesText = $derived(revealedCodes ? revealedCodes.join('\n') : '');
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">Account Security</h1>
      <p class="page-subtitle">Protect console sign-in and authorize outgoing hot-wallet transactions with TOTP 2FA.</p>
    </div>
  </div>

  {#if error}
    <div class="alert alert-danger">{error}</div>
  {:else if loading && !status}
    <div class="card card-body row" style="justify-content: center; padding: 48px;">
      <span class="spinner"></span>
      <span class="muted">Loading security settings…</span>
    </div>
  {:else if status}
    <!-- Status Summary Card -->
    <div class="card">
      <div class="card-header">
        <div>
          <div class="row" style="gap: 10px;">
            <h2 style="font-size: 15px;">Two-Factor Authentication (TOTP)</h2>
            {#if status.totp_enabled}
              <StatusBadge status="enabled" label="Enabled" />
            {:else}
              <StatusBadge status="pending" label="Not Enabled" />
            {/if}
          </div>
          <p class="text-xs muted" style="margin-top: 3px;">
            Standard RFC 6238 6-digit authenticator app (Aegis, Ente Auth, 1Password, Authy, Google Authenticator).
          </p>
        </div>

        {#if !status.totp_enabled && !setupData}
          <button type="button" class="btn btn-primary" onclick={handleStartSetup} disabled={startingSetup}>
            {startingSetup ? 'Preparing…' : 'Enable 2FA'}
          </button>
        {/if}
      </div>

      <div class="card-body stack">
        {#if setupError}
          <div class="alert alert-danger">{setupError}</div>
        {/if}

        {#if status.totp_enabled}
          <div class="status-meta-grid">
            <div class="meta-tile">
              <div class="meta-label">Protection Scope</div>
              <div class="meta-value">Login + Hot-Wallet Sends</div>
              <div class="text-xs muted">Every outgoing hot-wallet spend requires a fresh 6-digit TOTP code.</div>
            </div>

            <div class="meta-tile">
              <div class="meta-label">Remaining Recovery Codes</div>
              <div class="meta-value tabular">
                <span style={status.remaining_recovery_codes <= 2 ? 'color: var(--warning);' : ''}>
                  {status.remaining_recovery_codes}
                </span>
                <span class="text-xs muted" style="font-weight: 500;">single-use codes</span>
              </div>
              <div class="text-xs muted">
                {#if status.totp_enabled_at}
                  Enabled {formatDateTime(status.totp_enabled_at)}
                {:else}
                  Active on {auth.user?.email}
                {/if}
              </div>
            </div>
          </div>

          {#if status.remaining_recovery_codes <= 2}
            <div class="alert alert-warning">
              <div class="spacer">
                <strong>Running low on recovery codes ({status.remaining_recovery_codes} left).</strong>
                <p class="text-xs" style="margin-top: 2px;">
                  Regenerate a fresh set of backup codes so you are never locked out if you lose your authenticator device.
                </p>
              </div>
              <button type="button" class="btn btn-sm" onclick={openRegenModal}>
                Regenerate Now
              </button>
            </div>
          {/if}

          <div class="row-wrap" style="justify-content: space-between; padding-top: 6px; border-top: 1px solid var(--border);">
            <p class="text-xs muted">
              Recovery codes can be used for sign-in or disabling 2FA, never for sending coins.
            </p>
            <div class="row">
              <button type="button" class="btn btn-sm" onclick={openRegenModal}>
                Regenerate Recovery Codes
              </button>
              <button type="button" class="btn btn-danger-outline btn-sm" onclick={openDisableModal}>
                Disable 2FA
              </button>
            </div>
          </div>
        {:else if !setupData}
          <div class="alert alert-info">
            <div>
              <strong>Recommended for all accounts — mandatory to send from a Hot Wallet.</strong>
              <p class="text-xs" style="margin-top: 3px;">
                Enabling 2FA requires a 6-digit time-based authenticator code at sign-in and strictly enforces live TOTP confirmation on every outgoing hot-wallet transfer. Recovery codes are issued once during setup.
              </p>
            </div>
          </div>
        {:else}
          <!-- Active 2FA Setup Wizard -->
          <div class="setup-panel">
            <div class="setup-qr-col">
              <QrCode value={setupData.otpauth_uri} size={196} label="TOTP Authenticator QR code" />
              <span class="text-xs muted" style="text-align: center;">
                {setupData.issuer} · {setupData.digits} digits · {setupData.period_secs}s
              </span>
            </div>

            <div class="setup-steps-col stack">
              <div>
                <div class="step-badge">Step 1</div>
                <h3 style="font-size: 14.5px; margin-top: 4px;">Scan QR code or enter key manually</h3>
                <p class="text-xs muted" style="margin-top: 3px;">
                  Scan with your authenticator app for <span class="mono">{setupData.account}</span>, or copy the Base32 secret below.
                </p>
              </div>

              <div class="secret-box">
                <div class="mono secret-value" title={setupData.secret_base32}>
                  {formatBase32Groups(setupData.secret_base32)}
                </div>
                <CopyButton text={setupData.secret_base32} label="Copy Secret" size="xs" />
              </div>

              <form class="stack" onsubmit={handleEnable} style="padding-top: 8px; border-top: 1px solid var(--border);">
                <div>
                  <div class="step-badge">Step 2</div>
                  <h3 style="font-size: 14.5px; margin-top: 4px;">Verify 6-digit code</h3>
                </div>

                {#if enableError}
                  <div class="alert alert-danger">{enableError}</div>
                {/if}

                <div class="row-wrap" style="align-items: flex-end;">
                  <div class="field" style="flex: 1; min-width: 180px;">
                    <label for="setup-verify-code">Authenticator Code</label>
                    <input
                      id="setup-verify-code"
                      class="input mono tabular"
                      style="letter-spacing: 0.16em; font-weight: 600;"
                      type="text"
                      inputmode="numeric"
                      maxlength={8}
                      bind:value={verifyCode}
                      placeholder="000000"
                      autocomplete="one-time-code"
                      required
                    />
                  </div>

                  <div class="row">
                    <button type="button" class="btn" onclick={cancelSetup} disabled={enabling}>
                      Cancel
                    </button>
                    <button type="submit" class="btn btn-primary" disabled={enabling}>
                      {enabling ? 'Verifying…' : 'Verify & Enable 2FA'}
                    </button>
                  </div>
                </div>
              </form>
            </div>
          </div>
        {/if}
      </div>
    </div>

    <!-- Account Summary Card -->
    {#if auth.user}
      <div class="card">
        <div class="card-header">
          <div>
            <h2 style="font-size: 15px;">Signed-In Account</h2>
            <p class="text-xs muted">Current session identity and global role.</p>
          </div>
          <StatusBadge status={auth.user.role} />
        </div>
        <div class="card-body">
          <div class="account-grid">
            <div>
              <div class="text-xs muted">Name</div>
              <div style="font-weight: 600; margin-top: 2px;">{auth.user.name}</div>
            </div>
            <div>
              <div class="text-xs muted">Email</div>
              <div class="mono text-sm" style="margin-top: 2px;">{auth.user.email}</div>
            </div>
            <div>
              <div class="text-xs muted">Member Since</div>
              <div class="text-sm" style="margin-top: 2px;">{formatDateTime(auth.user.created_at)}</div>
            </div>
          </div>
        </div>
      </div>
    {/if}
  {/if}
</div>

<!-- One-Time Recovery Codes Modal (non-dismissible until user confirms saved) -->
<Modal
  open={revealedCodes !== null}
  title={revealedCodesTitle}
  subtitle="Shown ONCE. Store these single-use recovery codes offline in a password manager or safe."
  width="500px"
  dismissible={false}
  onclose={dismissRecoveryCodes}
>
  {#if revealedCodes}
    <div class="stack">
      <div class="alert alert-warning text-xs">
        <div>
          <strong>These {revealedCodes.length} codes will never be displayed again.</strong>
          Each code works once to recover console login if you lose access to your authenticator app.
        </div>
      </div>

      <div class="recovery-grid">
        {#each revealedCodes as code, idx (code)}
          <div class="recovery-code-item mono tabular">
            <span class="recovery-idx">{idx + 1}.</span>
            <span>{code}</span>
          </div>
        {/each}
      </div>

      <div class="row-wrap" style="justify-content: space-between;">
        <div class="row">
          <CopyButton text={recoveryCodesText} label="Copy All Codes" size="sm" />
          <button type="button" class="btn btn-sm" onclick={downloadRecoveryCodes}>
            Download .txt
          </button>
        </div>
      </div>

      <label class="ack-box">
        <input type="checkbox" bind:checked={codesSavedAck} />
        <span class="text-xs">
          <strong>I have saved these recovery codes in a secure location.</strong> I understand I cannot view them again after closing this dialog.
        </span>
      </label>

      <div class="row" style="justify-content: flex-end;">
        <button
          type="button"
          class="btn btn-primary"
          disabled={!codesSavedAck}
          onclick={dismissRecoveryCodes}
        >
          Done
        </button>
      </div>
    </div>
  {/if}
</Modal>

<!-- Regenerate Recovery Codes Modal -->
<Modal
  open={regenOpen}
  title="Regenerate Recovery Codes"
  subtitle="Generates a new batch of single-use codes and immediately invalidates all unused previous codes."
  width="460px"
  onclose={() => { regenOpen = false; }}
>
  <form class="stack" onsubmit={handleRegenerate}>
    {#if regenError}
      <div class="alert alert-danger">{regenError}</div>
    {/if}

    <div class="field">
      <label for="regen-password">Current Password</label>
      <input
        id="regen-password"
        class="input"
        type="password"
        bind:value={regenPassword}
        autocomplete="current-password"
        required
      />
    </div>

    <div class="field">
      <label for="regen-totp">6-Digit Authenticator Code</label>
      <input
        id="regen-totp"
        class="input mono tabular"
        style="letter-spacing: 0.16em; font-weight: 600;"
        type="text"
        inputmode="numeric"
        maxlength={8}
        bind:value={regenCode}
        placeholder="000000"
        autocomplete="one-time-code"
        required
      />
      <span class="field-hint">Must be a live code from your authenticator app (not a recovery code).</span>
    </div>

    <div class="row" style="justify-content: flex-end; margin-top: 4px;">
      <button type="button" class="btn" onclick={() => { regenOpen = false; }} disabled={regenSubmitting}>
        Cancel
      </button>
      <button type="submit" class="btn btn-primary" disabled={regenSubmitting}>
        {regenSubmitting ? 'Regenerating…' : 'Generate New Codes'}
      </button>
    </div>
  </form>
</Modal>

<!-- Disable 2FA Modal -->
<Modal
  open={disableOpen}
  title="Disable Two-Factor Authentication"
  subtitle="Confirm your identity with your password and a valid 2FA or recovery code."
  width="460px"
  onclose={() => { disableOpen = false; }}
>
  <form class="stack" onsubmit={handleDisable}>
    <div class="alert alert-danger text-xs">
      <div>
        <strong>Warning:</strong> Disabling 2FA removes authenticator protection on sign-in and immediately blocks you from sending coins from any Hot Wallet until 2FA is re-enabled.
      </div>
    </div>

    {#if disableError}
      <div class="alert alert-danger">{disableError}</div>
    {/if}

    <div class="field">
      <label for="disable-password">Current Password</label>
      <input
        id="disable-password"
        class="input"
        type="password"
        bind:value={disablePassword}
        autocomplete="current-password"
        required
      />
    </div>

    <div class="field">
      <label for="disable-code">Authenticator Code or Recovery Code</label>
      <input
        id="disable-code"
        class="input mono"
        type="text"
        bind:value={disableCode}
        placeholder="000000 or XXXXX-XXXXX"
        autocomplete="one-time-code"
        required
      />
    </div>

    <div class="row" style="justify-content: flex-end; margin-top: 4px;">
      <button type="button" class="btn" onclick={() => { disableOpen = false; }} disabled={disableSubmitting}>
        Cancel
      </button>
      <button type="submit" class="btn btn-danger" disabled={disableSubmitting}>
        {disableSubmitting ? 'Disabling…' : 'Disable 2FA'}
      </button>
    </div>
  </form>
</Modal>

<style>
  .status-meta-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 14px;
  }

  @media (max-width: 680px) {
    .status-meta-grid {
      grid-template-columns: 1fr;
    }
  }

  .meta-tile {
    padding: 14px 16px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .meta-label {
    font-size: 11.5px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--muted);
  }

  .meta-value {
    font-size: 17px;
    font-weight: 700;
    color: var(--text);
    display: flex;
    align-items: baseline;
    gap: 6px;
  }

  .setup-panel {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: 24px;
    align-items: start;
  }

  @media (max-width: 720px) {
    .setup-panel {
      grid-template-columns: 1fr;
    }
  }

  .setup-qr-col {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
  }

  .step-badge {
    display: inline-block;
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.05em;
    color: var(--accent);
    background: var(--accent-soft);
    border: 1px solid var(--accent-border);
    border-radius: 999px;
    padding: 1px 8px;
  }

  .secret-box {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 10px 12px;
    background: var(--surface-subtle);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .secret-value {
    font-size: 13px;
    font-weight: 600;
    letter-spacing: 0.06em;
    word-break: break-all;
  }

  .account-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 16px;
  }

  @media (max-width: 680px) {
    .account-grid {
      grid-template-columns: 1fr;
    }
  }

  .recovery-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 8px;
  }

  @media (max-width: 440px) {
    .recovery-grid {
      grid-template-columns: 1fr;
    }
  }

  .recovery-code-item {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 12px;
    background: var(--surface-subtle);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    font-size: 13px;
    font-weight: 600;
    letter-spacing: 0.05em;
  }

  .recovery-idx {
    color: var(--muted);
    font-size: 11.5px;
    font-weight: 500;
    min-width: 18px;
  }

  .ack-box {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 12px;
    border: 1px solid var(--border-strong);
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
    cursor: pointer;
  }

  .ack-box input {
    margin-top: 2px;
    flex-shrink: 0;
  }
</style>
