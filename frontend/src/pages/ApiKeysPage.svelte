<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatDateTime, formatRelativeTime } from '../lib/format';
  import { toast } from '../lib/toast.svelte';
  import { ALL_API_SCOPES, type ApiKey, type CreatedApiKey } from '../lib/types';
  import CopyButton from '../components/CopyButton.svelte';
  import Modal from '../components/Modal.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';

  let keys = $state<ApiKey[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);

  // Create key modal
  let createOpen = $state(false);
  let label = $state('');
  let selectedScopes = $state<string[]>(['store:read', 'invoices:read', 'invoices:write']);
  let creating = $state(false);
  let createError = $state<string | null>(null);

  // Show-once newly created plaintext token
  let revealedKey = $state<CreatedApiKey | null>(null);

  const store = $derived(auth.activeStore);
  const storeId = $derived(auth.activeStore?.id ?? null);
  const origin = $derived(typeof window !== 'undefined' ? window.location.origin : 'https://pay.example.com');
  const mcpEndpoint = $derived(`${origin}/mcp`);

  const mcpConfigSnippet = $derived.by(() => {
    const tokenPlaceholder = revealedKey?.scopes.includes('mcp:access')
      ? revealedKey.token
      : 'sp_your_api_key_here';
    return JSON.stringify(
      {
        mcpServers: {
          scruplepay: {
            url: mcpEndpoint,
            headers: {
              Authorization: `Bearer ${tokenPlaceholder}`,
            },
          },
        },
      },
      null,
      2
    );
  });

  async function loadKeys(storeId: string) {
    loading = true;
    error = null;
    try {
      keys = await api.listApiKeys(storeId);
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to load API keys.';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    const id = storeId;
    if (id) {
      revealedKey = null;
      void loadKeys(id);
    }
  });

  function toggleScope(scopeId: string) {
    if (selectedScopes.includes(scopeId)) {
      selectedScopes = selectedScopes.filter((s) => s !== scopeId);
    } else {
      selectedScopes = [...selectedScopes, scopeId];
    }
  }

  function openCreate() {
    label = '';
    selectedScopes = ['store:read', 'invoices:read', 'invoices:write'];
    createError = null;
    createOpen = true;
  }

  async function handleCreate(e: SubmitEvent) {
    e.preventDefault();
    if (!store) return;
    createError = null;

    if (!label.trim()) {
      createError = 'Key label is required.';
      return;
    }
    if (selectedScopes.length === 0) {
      createError = 'Select at least one scope.';
      return;
    }

    creating = true;
    try {
      const created = await api.createApiKey(store.id, {
        label: label.trim(),
        scopes: selectedScopes,
      });
      revealedKey = created;
      createOpen = false;
      toast.success('API key created. Copy it now — it will not be shown again.');
      await loadKeys(store.id);
    } catch (err) {
      createError = err instanceof ApiError ? err.message : 'Failed to create API key.';
    } finally {
      creating = false;
    }
  }

  async function handleRevoke(key: ApiKey) {
    if (!store) return;
    if (!window.confirm(`Revoke API key "${key.label}" (${key.key_prefix}…)? Integrations using it will immediately fail.`)) {
      return;
    }
    try {
      await api.revokeApiKey(store.id, key.id);
      toast.success(`API key "${key.label}" revoked.`);
      await loadKeys(store.id);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to revoke API key.');
    }
  }
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">API Keys &amp; MCP</h1>
      <p class="page-subtitle">Scoped Bearer tokens for the Merchant REST API and Streamable HTTP MCP server.</p>
    </div>
    {#if store}
      <button type="button" class="btn btn-primary" onclick={openCreate}>
        + Create API Key
      </button>
    {/if}
  </div>

  {#if !store}
    <div class="card card-body empty-state"><h3>No store selected</h3></div>
  {:else}
    <!-- Show-once Plaintext Token Banner -->
    {#if revealedKey}
      <div class="card secret-banner">
        <div class="row" style="justify-content: space-between; margin-bottom: 10px;">
          <div>
            <strong style="color: var(--success);">API Key Created — Copy Now</strong>
            <p class="text-xs muted">
              This plaintext token for <strong>{revealedKey.label}</strong> is stored only as a SHA-256 hash and will never be shown again.
            </p>
          </div>
          <button type="button" class="btn btn-ghost btn-xs" onclick={() => { revealedKey = null; }}>
            Dismiss
          </button>
        </div>

        <div class="secret-box">
          <code class="mono text-sm" style="word-break: break-all;">{revealedKey.token}</code>
          <CopyButton text={revealedKey.token} label="Copy Token" copiedLabel="Token Copied" variant="primary" />
        </div>
      </div>
    {/if}

    {#if error}
      <div class="alert alert-danger">{error}</div>
    {/if}

    <!-- API Keys Table -->
    <div class="card">
      <div class="card-header">
        <div>
          <h2 style="font-size: 15px;">Store API Keys</h2>
          <p class="text-xs muted">Store ID: <span class="mono">{store.id}</span></p>
        </div>
        <CopyButton text={store.id} label="Copy Store ID" size="xs" />
      </div>

      {#if loading && keys.length === 0}
        <div class="card-body row" style="justify-content: center; padding: 40px;">
          <span class="spinner"></span>
          <span class="muted">Loading API keys…</span>
        </div>
      {:else if keys.length === 0}
        <div class="empty-state">
          <h3>No API keys yet</h3>
          <p class="text-sm" style="margin-bottom: 14px;">
            Create a scoped API key to integrate your storefront or connect an MCP AI client.
          </p>
          <button type="button" class="btn btn-primary btn-sm" onclick={openCreate}>
            Create API Key
          </button>
        </div>
      {:else}
        <div class="table-wrap">
          <table class="data-table">
            <thead>
              <tr>
                <th>Label</th>
                <th>Prefix</th>
                <th>Scopes</th>
                <th>Status</th>
                <th>Last Used</th>
                <th>Created</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {#each keys as key (key.id)}
                <tr>
                  <td style="font-weight: 500;">{key.label}</td>
                  <td class="mono text-xs">{key.key_prefix}…</td>
                  <td>
                    <div class="row-wrap" style="gap: 4px;">
                      {#each key.scopes as scope (scope)}
                        <span class="badge" class:badge-accent={scope === 'mcp:access'} class:badge-neutral={scope !== 'mcp:access'}>
                          {scope}
                        </span>
                      {/each}
                    </div>
                  </td>
                  <td>
                    <StatusBadge status={key.revoked_at ? 'revoked' : 'active'} />
                  </td>
                  <td class="text-xs muted" title={formatDateTime(key.last_used_at)}>
                    {key.last_used_at ? formatRelativeTime(key.last_used_at) : 'Never'}
                  </td>
                  <td class="text-xs muted">{formatDateTime(key.created_at)}</td>
                  <td style="text-align: right;">
                    {#if !key.revoked_at}
                      <button type="button" class="btn btn-danger-outline btn-xs" onclick={() => handleRevoke(key)}>
                        Revoke
                      </button>
                    {/if}
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>

    <!-- MCP Quickstart Card -->
    <div class="card">
      <div class="card-header">
        <div>
          <h2 style="font-size: 15px;">Model Context Protocol (MCP) Endpoint</h2>
          <p class="text-xs muted">
            Connect AI agents over Streamable HTTP using an API key with <span class="code-inline">mcp:access</span> plus required domain scopes.
          </p>
        </div>
        <CopyButton text={mcpEndpoint} label="Copy /mcp URL" size="xs" />
      </div>
      <div class="card-body stack">
        <div class="row-wrap" style="justify-content: space-between;">
          <div class="text-xs">
            Endpoint: <code class="code-inline">POST {mcpEndpoint}</code>
          </div>
          <CopyButton text={mcpConfigSnippet} label="Copy MCP Config" size="xs" />
        </div>
        <pre class="code-block">{mcpConfigSnippet}</pre>
      </div>
    </div>
  {/if}
</div>

<Modal
  open={createOpen}
  title="Create Scoped API Key"
  subtitle={store ? `Scoped exclusively to ${store.name}` : undefined}
  onclose={() => { createOpen = false; }}
>
  <form class="stack" onsubmit={handleCreate}>
    {#if createError}
      <div class="alert alert-danger">{createError}</div>
    {/if}

    <div class="field">
      <label for="key-label">Label</label>
      <input
        id="key-label"
        class="input"
        type="text"
        bind:value={label}
        placeholder="Shopify Storefront / Claude MCP"
        required
      />
    </div>

    <div class="field">
      <span class="field-label">Scopes</span>
      <div class="scope-list">
        {#each ALL_API_SCOPES as sc (sc.id)}
          <label class="scope-item">
            <input
              type="checkbox"
              checked={selectedScopes.includes(sc.id)}
              onchange={() => toggleScope(sc.id)}
            />
            <div>
              <div class="mono text-xs" style="font-weight: 600;">{sc.label}</div>
              <div class="text-xs muted">{sc.description}</div>
            </div>
          </label>
        {/each}
      </div>
    </div>

    <div class="row" style="justify-content: flex-end; margin-top: 4px;">
      <button type="button" class="btn" onclick={() => { createOpen = false; }}>
        Cancel
      </button>
      <button type="submit" class="btn btn-primary" disabled={creating}>
        {creating ? 'Creating…' : 'Create Key'}
      </button>
    </div>
  </form>
</Modal>

<style>
  .secret-banner {
    padding: 16px 20px;
    border-color: var(--success-border);
    background: var(--success-bg);
  }

  .secret-box {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    background: var(--surface);
    border: 1px solid var(--success-border);
    border-radius: var(--radius-sm);
    padding: 10px 12px;
  }

  .scope-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .scope-item {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    cursor: pointer;
    background: var(--surface-hover);
  }

  .scope-item input {
    margin-top: 2px;
  }
</style>
