<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { SCRUPLE_SYMBOL } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';

  let name = $state('');
  let email = $state('');
  let password = $state('');
  let confirmPassword = $state('');
  let storeName = $state('');
  let submitting = $state(false);
  let error = $state<string | null>(null);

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
      });
      await auth.applySession(res.user, res.csrf_token, res.store);
      toast.success('Admin account and initial store created.');
      router.navigate('/admin/wallet', { replace: true });
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to complete setup.';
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
        <h1 style="font-size: 19px;">Initialize ScruplePay</h1>
        <p class="text-sm muted">Create the first administrator account and default store.</p>
      </div>
    </div>

    <div class="alert alert-info" style="margin-bottom: 18px;">
      <div>
        <strong>Non-custodial by design</strong>
        <p class="text-xs" style="margin-top: 2px;">
          ScruplePay never stores private keys. After setup, import watch-only addresses from your offline Scruple wallet.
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

      <button type="submit" class="btn btn-primary" style="width: 100%; height: 40px; margin-top: 4px;" disabled={submitting}>
        {#if submitting}
          <span class="spinner" style="border-top-color: #ffffff; border-color: rgba(255,255,255,0.35);"></span>
          Creating Account…
        {:else}
          Create Admin Account
        {/if}
      </button>
    </form>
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
