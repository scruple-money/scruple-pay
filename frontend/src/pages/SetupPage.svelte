<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { SCRUPLE_SYMBOL } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import type { AuthSessionResponse } from '../lib/types';
  import MnemonicBackupModal from '../components/MnemonicBackupModal.svelte';

  let name = $state('');
  let email = $state('');
  let password = $state('');
  let confirmPassword = $state('');
  let storeName = $state('');
  let ecashMintUrl = $state('');
  let submitting = $state(false);
  let error = $state<string | null>(null);

  // One-time 24-word ecash mnemonic backup gate when a mint is joined during setup
  let pendingMnemonicSession = $state<AuthSessionResponse | null>(null);
  // Visible warning state when store was created but initial ecash mint join failed
  let pendingWarningSession = $state<AuthSessionResponse | null>(null);
  let finishing = $state(false);

  async function finishSetupSession(session: AuthSessionResponse, hadEcashWarning = false) {
    finishing = true;
    try {
      await auth.applySession(session.user, session.csrf_token, session.store);
      pendingMnemonicSession = null;
      pendingWarningSession = null;
      if (hadEcashWarning) {
        toast.push(
          'Admin account and store created. Retry connecting your ecash mint in Ecash Wallet.',
          'info',
          6000
        );
      } else {
        toast.success('Admin account and initial store created.');
      }
      router.navigate('/admin/wallet', { replace: true });
    } finally {
      finishing = false;
    }
  }

  async function handleSubmit(e: SubmitEvent) {
    e.preventDefault();
    error = null;

    if (!name.trim()) {
      error = 'Name is required.';
      return;
    }
    if (!email.trim()) {
      error = 'Email address is required.';
      return;
    }
    if (password.length < 12) {
      error = 'Password must be at least 12 characters.';
      return;
    }
    if (password !== confirmPassword) {
      error = 'Passwords do not match.';
      return;
    }

    submitting = true;
    try {
      const res = await api.setup({
        name: name.trim(),
        email: email.trim(),
        password,
        store_name: storeName.trim() || undefined,
        ecash_mint_url: ecashMintUrl.trim() || undefined,
      });
      if (res.ecash_mnemonic) {
        // Hold session application until the admin confirms backing up the one-time 24-word seed
        // so App.svelte's route guard doesn't navigate away from /setup before backup.
        pendingMnemonicSession = res;
        return;
      }
      if (res.ecash_setup_error) {
        // Hold session application so the admin sees the mint connection warning before entering Wallet.
        pendingWarningSession = res;
        return;
      }
      await finishSetupSession(res);
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to complete setup.';
    } finally {
      submitting = false;
    }
  }

  async function handleConfirmMnemonic() {
    if (!pendingMnemonicSession || finishing) return;
    const session = pendingMnemonicSession;
    if (session.ecash_setup_error) {
      pendingMnemonicSession = null;
      pendingWarningSession = session;
      return;
    }
    await finishSetupSession(session);
  }

  async function handleContinueAfterEcashWarning() {
    if (!pendingWarningSession || finishing) return;
    await finishSetupSession(pendingWarningSession, true);
  }
</script>

<div class="auth-page">
  <div class="auth-card card">
    <div class="auth-header">
      <div class="brand-mark" aria-hidden="true">{SCRUPLE_SYMBOL}</div>
      <div>
        <h1 style="font-size: 19px;">Initialize ScruplePay</h1>
        <p class="text-sm muted">Create the first administrator account and default store.</p>
      </div>
    </div>

    {#if pendingWarningSession?.ecash_setup_error}
      <div class="stack">
        <div class="alert alert-success text-sm">
          <div>
            <strong>Admin account and store created</strong>
            <p class="text-xs" style="margin-top: 3px;">
              Your store{pendingWarningSession.store ? ` "${pendingWarningSession.store.name}"` : ''} is ready, and you are signed in.
            </p>
          </div>
        </div>

        <div class="alert alert-warning" role="alert">
          <div>
            <strong>Ecash mint could not be connected yet</strong>
            <p class="text-xs" style="margin-top: 4px;">
              Initial setup could not connect to the mint URL you provided. No partial ecash seed was saved, so you can safely retry from Ecash Wallet.
            </p>
            <p class="text-xs mono" style="margin-top: 6px; word-break: break-word;">
              {pendingWarningSession.ecash_setup_error}
            </p>
          </div>
        </div>

        <button
          type="button"
          class="btn btn-primary"
          style="width: 100%; height: 40px;"
          disabled={finishing}
          onclick={handleContinueAfterEcashWarning}
        >
          {finishing ? 'Opening Ecash Wallet…' : 'Go to Ecash Wallet to Retry →'}
        </button>
      </div>
    {:else}
      <div class="alert alert-info" style="margin-bottom: 18px;">
        <div>
          <strong>Instant Ecash &amp; Non-Custodial On-Chain XSL</strong>
          <p class="text-xs" style="margin-top: 2px;">
            ScruplePay defaults to instant post-quantum Ecash (<span class="mono">scruple-mint</span>) alongside watch-only or 2FA-protected on-chain Scruple wallets.
          </p>
        </div>
      </div>

      {#if error}
        <div class="alert alert-danger" role="alert" style="margin-bottom: 16px;">
          <span>{error}</span>
        </div>
      {/if}

      <form class="stack" onsubmit={handleSubmit}>
        <div class="field">
          <label for="setup-name">Admin Name</label>
          <input
            id="setup-name"
            class="input"
            type="text"
            bind:value={name}
            placeholder="Ada Lovelace"
            autocomplete="name"
            required
          />
        </div>

        <div class="field">
          <label for="setup-email">Admin Email</label>
          <input
            id="setup-email"
            class="input"
            type="email"
            bind:value={email}
            placeholder="admin@example.com"
            autocomplete="email"
            required
          />
        </div>

        <div class="form-grid">
          <div class="field">
            <label for="setup-password">Password</label>
            <input
              id="setup-password"
              class="input"
              type="password"
              bind:value={password}
              placeholder="Minimum 12 characters"
              autocomplete="new-password"
              minlength={12}
              required
            />
          </div>

          <div class="field">
            <label for="setup-confirm">Confirm Password</label>
            <input
              id="setup-confirm"
              class="input"
              type="password"
              bind:value={confirmPassword}
              placeholder="Repeat password"
              autocomplete="new-password"
              minlength={12}
              required
            />
          </div>
        </div>

        <div class="field">
          <label for="setup-store">Initial Store Name <span class="muted">(optional)</span></label>
          <input
            id="setup-store"
            class="input"
            type="text"
            bind:value={storeName}
            placeholder="Default Store"
          />
          <span class="field-hint">
            Active Scruple network: <strong class="mono">{auth.network}</strong>
          </span>
        </div>

        <div class="field">
          <label for="setup-mint">Default Ecash Mint URL(s) <span class="muted">(optional)</span></label>
          <input
            id="setup-mint"
            class="input mono"
            type="text"
            bind:value={ecashMintUrl}
            placeholder="https://mint.example.com or http://127.0.0.1:3338"
            spellcheck="false"
          />
          <span class="field-hint">
            Connect a single guardian or comma-separated <span class="mono">scruple-mint</span> URLs right away, or leave blank and configure mints in Wallet later.
          </span>
        </div>

        <button type="submit" class="btn btn-primary" style="width: 100%; height: 40px; margin-top: 4px;" disabled={submitting || pendingMnemonicSession !== null}>
          {#if submitting}
            <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
            Creating Account…
          {:else}
            Create Admin Account
          {/if}
        </button>
      </form>
    {/if}
  </div>
</div>

<!-- Mandatory One-Time 24-Word Ecash Recovery Phrase Backup Modal -->
<MnemonicBackupModal
  open={Boolean(pendingMnemonicSession?.ecash_mnemonic)}
  mnemonic={pendingMnemonicSession?.ecash_mnemonic ?? null}
  title="Back Up Your Ecash Wallet Recovery Phrase"
  subtitle="Shown ONCE when your initial store's ecash wallet is created. Write all 24 words down offline before continuing."
  warningLabel="Critical:"
  warningText="This 24-word recovery phrase deterministically derives all ecash note secrets for your store. ScruplePay will never display it again after you continue."
  copyLabel="Copy 24 Words"
  ackStrong="I have saved my 24-word ecash recovery phrase offline."
  ackSuffix="I understand it will not be shown again."
  confirmLabel="I Saved It — Continue to Wallet"
  confirmBusyLabel="Opening Dashboard…"
  busy={finishing}
  onconfirm={handleConfirmMnemonic}
/>

<style>
  .auth-page {
    min-height: 100vh;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 24px 16px;
    background: var(--bg);
  }

  .auth-card {
    width: 100%;
    max-width: 480px;
    padding: 28px;
    box-shadow: var(--shadow-md);
    border-radius: var(--radius-lg);
  }

  .auth-header {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 20px;
  }

  .brand-mark {
    width: 40px;
    height: 40px;
    border-radius: 10px;
    background: var(--accent);
    color: #ffffff;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 21px;
    font-weight: 700;
    flex-shrink: 0;
  }
</style>
