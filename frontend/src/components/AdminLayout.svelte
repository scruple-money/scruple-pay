<script lang="ts">
  import type { Snippet } from 'svelte';
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { SCRUPLE_SYMBOL } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import Modal from './Modal.svelte';

  interface Props {
    children: Snippet;
  }

  let { children }: Props = $props();

  let mobileNavOpen = $state(false);
  let createStoreOpen = $state(false);
  let newStoreName = $state('');
  let newStoreSlug = $state('');
  let creatingStore = $state(false);
  let createStoreError = $state<string | null>(null);

  const navItems = $derived.by(() => {
    const base = [
      { path: '/admin', match: 'admin-overview', label: 'Overview' },
      { path: '/admin/invoices', match: 'admin-invoices', label: 'Invoices' },
      { path: '/admin/wallet', match: 'admin-wallet', label: 'Wallet' },
      { path: '/admin/api-keys', match: 'admin-api-keys', label: 'API Keys & MCP' },
      { path: '/admin/webhooks', match: 'admin-webhooks', label: 'Webhooks' },
      { path: '/admin/settings', match: 'admin-settings', label: 'Store Settings' },
    ];
    return base;
  });

  const systemNavItems = $derived.by(() => {
    const items = [{ path: '/admin/node', match: 'admin-node', label: 'Scruple Node' }];
    if (auth.isAdmin) {
      items.push({ path: '/admin/users', match: 'admin-users', label: 'Users' });
    }
    return items;
  });

  function isActive(match: string): boolean {
    const r = router.route.name;
    if (match === 'admin-invoices') {
      return r === 'admin-invoices' || r === 'admin-invoice-detail';
    }
    return r === match;
  }

  function go(path: string) {
    mobileNavOpen = false;
    router.navigate(path);
  }

  function handleStoreChange(e: Event) {
    const select = e.currentTarget as HTMLSelectElement;
    if (select.value === '__create__') {
      select.value = auth.activeStore?.id ?? '';
      openCreateStore();
      return;
    }
    auth.setActiveStore(select.value);
  }

  function openCreateStore() {
    newStoreName = '';
    newStoreSlug = '';
    createStoreError = null;
    createStoreOpen = true;
  }

  async function handleCreateStore(e: SubmitEvent) {
    e.preventDefault();
    createStoreError = null;
    if (!newStoreName.trim()) {
      createStoreError = 'Store name is required.';
      return;
    }
    creatingStore = true;
    try {
      const store = await api.createStore({
        name: newStoreName.trim(),
        slug: newStoreSlug.trim() || undefined,
      });
      await auth.refreshStores(store.id);
      createStoreOpen = false;
      toast.success(`Store "${store.name}" created.`);
      router.navigate('/admin/wallet');
    } catch (err) {
      createStoreError = err instanceof ApiError ? err.message : 'Failed to create store.';
    } finally {
      creatingStore = false;
    }
  }
</script>

<div class="admin-shell">
  {#if mobileNavOpen}
    <div
      class="sidebar-backdrop"
      role="presentation"
      onclick={() => { mobileNavOpen = false; }}
    ></div>
  {/if}

  <aside class="sidebar" class:sidebar-open={mobileNavOpen}>
    <div class="sidebar-brand">
      <a
        href="/admin"
        class="brand-link"
        onclick={(e) => {
          e.preventDefault();
          go('/admin');
        }}
      >
        <span class="brand-badge" aria-hidden="true">{SCRUPLE_SYMBOL}</span>
        <div>
          <div class="brand-name">ScruplePay</div>
          <div class="brand-sub text-xs muted">Ecash &amp; On-Chain</div>
        </div>
      </a>
      <span
        class="badge"
        class:badge-accent={auth.network === 'mainnet'}
        class:badge-warning={auth.network !== 'mainnet'}
      >
        {auth.network}
      </span>
    </div>

    <!-- Store Switcher -->
    <div class="store-switcher">
      <div class="row" style="justify-content: space-between; margin-bottom: 6px;">
        <span class="nav-section-label" style="margin: 0;">Active Store</span>
        <button type="button" class="btn btn-ghost btn-xs" onclick={openCreateStore}>
          + New
        </button>
      </div>
      {#if auth.stores.length > 0}
        <select
          class="select"
          aria-label="Select store"
          value={auth.activeStore?.id ?? ''}
          onchange={handleStoreChange}
        >
          {#each auth.stores as store (store.id)}
            <option value={store.id}>{store.name}</option>
          {/each}
          <option value="__create__">+ Create new store…</option>
        </select>
      {:else}
        <button type="button" class="btn btn-primary btn-sm" style="width: 100%;" onclick={openCreateStore}>
          Create First Store
        </button>
      {/if}
    </div>

    <!-- Navigation -->
    <nav class="sidebar-nav" aria-label="Main navigation">
      <div class="nav-section-label">Store</div>
      {#each navItems as item (item.path)}
        <a
          href={item.path}
          class="nav-link"
          class:nav-link-active={isActive(item.match)}
          onclick={(e) => {
            e.preventDefault();
            go(item.path);
          }}
        >
          <span>{item.label}</span>
          {#if item.match === 'admin-wallet' && auth.activeStore && (!auth.activeStore.ecash_ready && auth.activeStore.low_pool_warning)}
            <span class="nav-alert-dot" title="Wallet setup attention needed"></span>
          {/if}
        </a>
      {/each}

      <div class="nav-section-label" style="margin-top: 16px;">Infrastructure</div>
      {#each systemNavItems as item (item.path)}
        <a
          href={item.path}
          class="nav-link"
          class:nav-link-active={isActive(item.match)}
          onclick={(e) => {
            e.preventDefault();
            go(item.path);
          }}
        >
          <span>{item.label}</span>
        </a>
      {/each}

      <div class="nav-section-label" style="margin-top: 16px;">Account</div>
      <a
        href="/admin/security"
        class="nav-link"
        class:nav-link-active={isActive('admin-security')}
        onclick={(e) => {
          e.preventDefault();
          go('/admin/security');
        }}
      >
        <span>Security &amp; 2FA</span>
        {#if auth.totpEnabled}
          <span class="badge badge-success" style="height: 18px; font-size: 10px; padding: 0 6px;">2FA</span>
        {:else}
          <span class="badge badge-neutral" style="height: 18px; font-size: 10px; padding: 0 6px;">Off</span>
        {/if}
      </a>

      <div class="nav-section-label" style="margin-top: 16px;">Developer</div>
      <a href="/api/docs" target="_blank" rel="noreferrer" class="nav-link">
        <span>REST API Docs</span>
        <span class="text-xs muted">↗</span>
      </a>
      <a href="/api/v1/openapi.json" target="_blank" rel="noreferrer" class="nav-link">
        <span>OpenAPI Spec</span>
        <span class="text-xs muted">↗</span>
      </a>
    </nav>

    <!-- User Footer -->
    {#if auth.user}
      <div class="sidebar-user">
        <a
          href="/admin/security"
          class="user-info user-info-link"
          title="Account Security & 2FA"
          onclick={(e) => {
            e.preventDefault();
            go('/admin/security');
          }}
        >
          <div class="user-name">{auth.user.name}</div>
          <div class="user-email text-xs muted">{auth.user.email}</div>
        </a>
        <button type="button" class="btn btn-ghost btn-xs" onclick={() => auth.logout()}>
          Logout
        </button>
      </div>
    {/if}
  </aside>

  <div class="admin-main">
    <header class="mobile-topbar">
      <button
        type="button"
        class="btn btn-ghost btn-sm"
        aria-label="Toggle navigation"
        onclick={() => { mobileNavOpen = !mobileNavOpen; }}
      >
        <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
          <line x1="3" y1="6" x2="21" y2="6"></line>
          <line x1="3" y1="12" x2="21" y2="12"></line>
          <line x1="3" y1="18" x2="21" y2="18"></line>
        </svg>
      </button>
      <div class="row" style="gap: 8px;">
        <span class="brand-badge brand-badge-sm" aria-hidden="true">{SCRUPLE_SYMBOL}</span>
        <strong style="font-size: 14px;">{auth.activeStore?.name ?? 'ScruplePay'}</strong>
      </div>
      <span class="badge badge-neutral">{auth.network}</span>
    </header>

    <main class="content-area">
      {@render children()}
    </main>
  </div>
</div>

<Modal
  open={createStoreOpen}
  title="Create Store"
  subtitle="Each store has its own Ecash wallet, on-chain address pool, invoices, API keys, and webhooks."
  onclose={() => { createStoreOpen = false; }}
>
  <form class="stack" onsubmit={handleCreateStore}>
    {#if createStoreError}
      <div class="alert alert-danger">{createStoreError}</div>
    {/if}

    <div class="field">
      <label for="new-store-name">Store Name</label>
      <input
        id="new-store-name"
        class="input"
        type="text"
        bind:value={newStoreName}
        placeholder="Acme Hardware"
        required
      />
    </div>

    <div class="field">
      <label for="new-store-slug">Slug <span class="muted">(optional)</span></label>
      <input
        id="new-store-slug"
        class="input mono"
        type="text"
        bind:value={newStoreSlug}
        placeholder="acme-hardware"
      />
      <span class="field-hint">Lowercase letters, digits, and hyphens. Auto-generated if blank.</span>
    </div>

    <div class="row" style="justify-content: flex-end; margin-top: 6px;">
      <button type="button" class="btn" onclick={() => { createStoreOpen = false; }}>
        Cancel
      </button>
      <button type="submit" class="btn btn-primary" disabled={creatingStore}>
        {creatingStore ? 'Creating…' : 'Create Store'}
      </button>
    </div>
  </form>
</Modal>

<style>
  .admin-shell {
    display: flex;
    min-height: 100vh;
    background: var(--bg);
  }

  .sidebar {
    width: 252px;
    flex-shrink: 0;
    background: var(--surface);
    border-right: 1px solid var(--border);
    display: flex;
    flex-direction: column;
    position: sticky;
    top: 0;
    height: 100vh;
  }

  .sidebar-brand {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 16px;
    border-bottom: 1px solid var(--border);
  }

  .brand-link {
    display: flex;
    align-items: center;
    gap: 10px;
    color: var(--text);
    text-decoration: none;
  }

  .brand-link:hover {
    text-decoration: none;
  }

  .brand-badge {
    width: 32px;
    height: 32px;
    border-radius: 8px;
    background: var(--accent);
    color: #ffffff;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    font-size: 17px;
    font-weight: 700;
  }

  .brand-badge-sm {
    width: 26px;
    height: 26px;
    font-size: 14px;
  }

  .brand-name {
    font-weight: 700;
    font-size: 14.5px;
    line-height: 1.2;
  }

  .brand-sub {
    line-height: 1.2;
  }

  .store-switcher {
    padding: 14px 16px;
    border-bottom: 1px solid var(--border);
  }

  .nav-section-label {
    font-size: 11px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--muted);
    margin: 0 0 6px 10px;
  }

  .sidebar-nav {
    flex: 1;
    overflow-y: auto;
    padding: 14px 10px;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }

  .nav-link {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 8px 10px;
    border-radius: var(--radius-sm);
    color: var(--text-secondary);
    font-size: 13.5px;
    font-weight: 500;
    text-decoration: none;
    transition: background-color 0.1s ease, color 0.1s ease;
  }

  .nav-link:hover {
    background: var(--surface-subtle);
    color: var(--text);
    text-decoration: none;
  }

  .nav-link-active {
    background: var(--accent-soft);
    color: var(--accent);
    font-weight: 600;
  }

  .nav-link-active:hover {
    background: var(--accent-soft);
    color: var(--accent);
  }

  .nav-alert-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--warning);
  }

  .sidebar-user {
    padding: 12px 14px;
    border-top: 1px solid var(--border);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .user-info {
    min-width: 0;
  }

  .user-info-link {
    color: inherit;
    text-decoration: none;
    border-radius: var(--radius-sm);
    padding: 2px 4px;
    margin: -2px -4px;
  }

  .user-info-link:hover {
    background: var(--surface-subtle);
    text-decoration: none;
  }

  .user-name {
    font-size: 13px;
    font-weight: 600;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .user-email {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .admin-main {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
  }

  .mobile-topbar {
    display: none;
    align-items: center;
    justify-content: space-between;
    padding: 10px 14px;
    background: var(--surface);
    border-bottom: 1px solid var(--border);
    position: sticky;
    top: 0;
    z-index: 30;
  }

  .content-area {
    width: 100%;
    max-width: 1120px;
    margin: 0 auto;
    padding: 28px 28px 48px;
  }

  .sidebar-backdrop {
    display: none;
  }

  @media (max-width: 900px) {
    .mobile-topbar {
      display: flex;
    }

    .sidebar {
      position: fixed;
      left: 0;
      top: 0;
      bottom: 0;
      z-index: 50;
      transform: translateX(-100%);
      transition: transform 0.18s ease;
    }

    .sidebar-open {
      transform: translateX(0);
    }

    .sidebar-backdrop {
      display: block;
      position: fixed;
      inset: 0;
      z-index: 45;
      background: rgba(15, 23, 42, 0.45);
    }

    .content-area {
      padding: 18px 14px 40px;
    }
  }
</style>
