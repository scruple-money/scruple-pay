<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { SCRUPLE_SYMBOL } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';

  let step = $state<'credentials' | 'totp'>('credentials');
  let email = $state('');
  let password = $state('');
  let submitting = $state(false);
  let error = $state<string | null>(null);

  // 2FA challenge state
  let challengeToken = $state('');
  let challengeExpiresIn = $state(300);
  let totpCode = $state('');
  let useRecoveryCode = $state(false);
  let codeInputEl = $state<HTMLInputElement | null>(null);

  $effect(() => {
    if (step === 'totp' && codeInputEl) {
      codeInputEl.focus();
    }
  });

  function resetToCredentials() {
    step = 'credentials';
    challengeToken = '';
    totpCode = '';
    useRecoveryCode = false;
    error = null;
  }

  function toggleRecoveryMode() {
    useRecoveryCode = !useRecoveryCode;
    totpCode = '';
    error = null;
    queueMicrotask(() => codeInputEl?.focus());
  }

  async function handleCredentialsSubmit(e: SubmitEvent) {
    e.preventDefault();
    error = null;
    submitting = true;
    try {
      const res = await api.login({ email: email.trim(), password });
      if ('requires_2fa' in res && res.requires_2fa) {
        challengeToken = res.challenge_token;
        challengeExpiresIn = res.expires_in_secs ?? 300;
        totpCode = '';
        useRecoveryCode = false;
        step = 'totp';
        return;
      }
      await auth.applySession(res.user, res.csrf_token);
      router.navigate('/admin', { replace: true });
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Sign in failed.';
    } finally {
      submitting = false;
    }
  }

  async function handleTotpSubmit(e: SubmitEvent) {
    e.preventDefault();
    error = null;

    const cleaned = useRecoveryCode
      ? totpCode.trim().toUpperCase()
      : totpCode.replace(/\s+/g, '');

    if (!cleaned) {
      error = useRecoveryCode
        ? 'Enter one of your single-use recovery codes.'
        : 'Enter the 6-digit code from your authenticator app.';
      return;
    }

    if (!useRecoveryCode && !/^\d{6}$/.test(cleaned)) {
      error = 'Authenticator code must be 6 digits.';
      return;
    }

    submitting = true;
    try {
      const res = await api.login2fa({
        challenge_token: challengeToken,
        code: cleaned,
      });
      await auth.applySession(res.user, res.csrf_token);
      if (res.used_recovery_code) {
        toast.push(
          `Signed in with a recovery code (${res.remaining_recovery_codes} remaining).`,
          'info',
          5000
        );
      }
      router.navigate('/admin', { replace: true });
    } catch (err) {
      if (err instanceof ApiError) {
        if (err.code === 'AUTH_CHALLENGE_EXPIRED') {
          resetToCredentials();
          error = 'Your 2FA verification session expired. Please sign in again.';
          return;
        }
        error = err.message;
      } else {
        error = 'Verification failed.';
      }
      queueMicrotask(() => {
        codeInputEl?.focus();
        codeInputEl?.select();
      });
    } finally {
      submitting = false;
    }
  }
</script>

<div class="auth-page">
  <div class="auth-card card">
    <div class="auth-header">
      <div class="brand-mark" aria-hidden="true">{SCRUPLE_SYMBOL}</div>
      <div>
        <h1 style="font-size: 19px;">ScruplePay Console</h1>
        <p class="text-sm muted">
          {#if step === 'totp'}
            Two-factor authentication required to complete sign in.
          {:else}
            Sign in to manage stores, invoices, and Scruple wallets.
          {/if}
        </p>
      </div>
    </div>

    {#if error}
      <div class="alert alert-danger" role="alert" style="margin-bottom: 16px;">
        <span>{error}</span>
      </div>
    {/if}

    {#if step === 'credentials'}
      <form class="stack" onsubmit={handleCredentialsSubmit}>
        <div class="field">
          <label for="login-email">Email</label>
          <input
            id="login-email"
            class="input"
            type="email"
            bind:value={email}
            placeholder="you@example.com"
            autocomplete="email"
            required
          />
        </div>

        <div class="field">
          <label for="login-password">Password</label>
          <input
            id="login-password"
            class="input"
            type="password"
            bind:value={password}
            autocomplete="current-password"
            required
          />
        </div>

        <button
          type="submit"
          class="btn btn-primary"
          style="width: 100%; height: 40px; margin-top: 4px;"
          disabled={submitting}
        >
          {#if submitting}
            <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
            Signing in…
          {:else}
            Sign In
          {/if}
        </button>
      </form>
    {:else}
      <div class="challenge-pill">
        <span class="text-xs muted">Account</span>
        <span class="mono text-xs" style="font-weight: 600;">{email.trim()}</span>
      </div>

      <form class="stack" onsubmit={handleTotpSubmit}>
        <div class="field">
          <label for="login-2fa-code">
            {useRecoveryCode ? 'Single-Use Recovery Code' : '6-Digit Authenticator Code'}
          </label>
          {#if useRecoveryCode}
            <input
              bind:this={codeInputEl}
              id="login-2fa-code"
              class="input mono code-entry"
              type="text"
              bind:value={totpCode}
              placeholder="XXXXX-XXXXX"
              autocomplete="one-time-code"
              spellcheck="false"
              required
            />
            <span class="field-hint">
              Enter one of your unused backup recovery codes. Each code can only be used once.
            </span>
          {:else}
            <input
              bind:this={codeInputEl}
              id="login-2fa-code"
              class="input mono code-entry tabular"
              type="text"
              inputmode="numeric"
              maxlength={8}
              bind:value={totpCode}
              placeholder="000000"
              autocomplete="one-time-code"
              required
            />
            <span class="field-hint">
              Open your TOTP authenticator app and enter the current 6-digit code. Expires in {Math.max(1, Math.round(challengeExpiresIn / 60))} min.
            </span>
          {/if}
        </div>

        <button
          type="submit"
          class="btn btn-primary"
          style="width: 100%; height: 40px; margin-top: 2px;"
          disabled={submitting}
        >
          {#if submitting}
            <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
            Verifying…
          {:else}
            Verify &amp; Sign In
          {/if}
        </button>

        <div class="totp-actions">
          <button type="button" class="link-btn text-xs" onclick={toggleRecoveryMode} disabled={submitting}>
            {useRecoveryCode ? 'Use authenticator app code' : 'Use a recovery code instead'}
          </button>
          <button type="button" class="link-btn text-xs muted" onclick={resetToCredentials} disabled={submitting}>
            ← Back to sign in
          </button>
        </div>
      </form>
    {/if}

    <div class="auth-footer text-xs muted">
      <span>Network: <strong class="mono">{auth.network}</strong></span>
      <a href="/api/docs" target="_blank" rel="noreferrer">API Docs</a>
    </div>
  </div>
</div>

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
    max-width: 416px;
    padding: 28px;
    box-shadow: var(--shadow-md);
    border-radius: var(--radius-lg);
  }

  .auth-header {
    display: flex;
    align-items: center;
    gap: 12px;
    margin-bottom: 22px;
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

  .challenge-pill {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 12px;
    border-radius: var(--radius-sm);
    background: var(--surface-subtle);
    border: 1px solid var(--border);
    margin-bottom: 14px;
  }

  .code-entry {
    height: 44px;
    font-size: 18px;
    letter-spacing: 0.18em;
    text-align: center;
    font-weight: 600;
  }

  .totp-actions {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    margin-top: 2px;
  }

  .link-btn {
    background: none;
    border: none;
    padding: 4px 0;
    color: var(--accent);
    font-family: inherit;
    font-weight: 500;
    cursor: pointer;
  }

  .link-btn:hover:not(:disabled) {
    text-decoration: underline;
  }

  .link-btn.muted {
    color: var(--muted);
  }

  .auth-footer {
    margin-top: 20px;
    padding-top: 14px;
    border-top: 1px solid var(--border);
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
</style>
