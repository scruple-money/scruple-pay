<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { SCRUPLE_SYMBOL } from '../lib/format';
  import { router } from '../lib/router.svelte';

  let email = $state('');
  let password = $state('');
  let submitting = $state(false);
  let error = $state<string | null>(null);

  async function handleSubmit(e: SubmitEvent) {
    e.preventDefault();
    error = null;
    submitting = true;
    try {
      const res = await api.login({ email: email.trim(), password });
      await auth.applySession(res.user, res.csrf_token);
      router.navigate('/admin', { replace: true });
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Sign in failed.';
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
        <p class="text-sm muted">Sign in to manage stores, invoices, and watch-only wallets.</p>
      </div>
    </div>

    {#if error}
      <div class="alert alert-danger" role="alert" style="margin-bottom: 16px;">
        <span>{error}</span>
      </div>
    {/if}

    <form class="stack" onsubmit={handleSubmit}>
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

      <button type="submit" class="btn btn-primary" style="width: 100%; height: 40px; margin-top: 4px;" disabled={submitting}>
        {#if submitting}
          <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
          Signing in…
        {:else}
          Sign In
        {/if}
      </button>
    </form>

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
    max-width: 410px;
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

  .auth-footer {
    margin-top: 20px;
    padding-top: 14px;
    border-top: 1px solid var(--border);
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
</style>
