<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatDateTime, formatGrainsAsXsl, parseXslToGrains } from '../lib/format';
  import { router } from '../lib/router.svelte';
  import { toast } from '../lib/toast.svelte';
  import type { StoreMember, StoreRole } from '../lib/types';
  import StatusBadge from '../components/StatusBadge.svelte';

  const store = $derived(auth.activeStore);
  const storeId = $derived(auth.activeStore?.id ?? null);

  // Store settings form
  let name = $state('');
  let slug = $state('');
  let requiredConfirmations = $state(0);
  let defaultExpirySecs = $state(900);
  let underpaymentToleranceXsl = $state('0');
  let lowPoolThreshold = $state(20);
  let brandColor = $state('#0f766e');
  let logoUrl = $state('');
  let defaultRedirectUrl = $state('');
  let saving = $state(false);
  let saveError = $state<string | null>(null);
  let deletingStore = $state(false);

  // Members
  let members = $state<StoreMember[]>([]);
  let loadingMembers = $state(false);
  let memberEmail = $state('');
  let memberRole = $state<StoreRole>('manager');
  let addingMember = $state(false);
  let memberError = $state<string | null>(null);

  $effect(() => {
    const s = store;
    if (!s) return;
    name = s.name;
    slug = s.slug;
    requiredConfirmations = s.required_confirmations;
    defaultExpirySecs = s.default_expiry_secs;
    underpaymentToleranceXsl = formatGrainsAsXsl(s.underpayment_tolerance_grains);
    lowPoolThreshold = s.low_pool_threshold;
    brandColor = s.brand_color || '#0f766e';
    logoUrl = s.logo_url ?? '';
    defaultRedirectUrl = s.default_redirect_url ?? '';
    saveError = null;
  });

  $effect(() => {
    const id = storeId;
    if (id) {
      void loadMembers(id);
    }
  });

  async function loadMembers(storeId: string) {
    loadingMembers = true;
    try {
      members = await api.listStoreMembers(storeId);
    } catch {
      members = [];
    } finally {
      loadingMembers = false;
    }
  }

  async function handleSaveSettings(e: SubmitEvent) {
    e.preventDefault();
    if (!store) return;
    saveError = null;

    const tolParsed = parseXslToGrains(underpaymentToleranceXsl || '0');
    if (!tolParsed.ok) {
      saveError = `Underpayment tolerance: ${tolParsed.error}`;
      return;
    }

    saving = true;
    try {
      const updated = await api.updateStore(store.id, {
        name: name.trim(),
        slug: slug.trim() || undefined,
        required_confirmations: Number(requiredConfirmations),
        default_expiry_secs: Number(defaultExpirySecs),
        underpayment_tolerance_grains: tolParsed.grains,
        low_pool_threshold: Number(lowPoolThreshold),
        brand_color: brandColor,
        logo_url: logoUrl.trim() ? logoUrl.trim() : null,
        default_redirect_url: defaultRedirectUrl.trim() ? defaultRedirectUrl.trim() : null,
      });
      await auth.refreshStores(updated.id);
      toast.success('Store settings saved.');
    } catch (err) {
      saveError = err instanceof ApiError ? err.message : 'Failed to save store settings.';
    } finally {
      saving = false;
    }
  }

  async function handleAddMember(e: SubmitEvent) {
    e.preventDefault();
    if (!store) return;
    memberError = null;

    if (!memberEmail.trim()) {
      memberError = 'User email is required.';
      return;
    }

    addingMember = true;
    try {
      await api.addStoreMember(store.id, {
        email: memberEmail.trim(),
        role: memberRole,
      });
      memberEmail = '';
      toast.success('Store member added.');
      await loadMembers(store.id);
    } catch (err) {
      memberError = err instanceof ApiError ? err.message : 'Failed to add member.';
    } finally {
      addingMember = false;
    }
  }

  async function handleRemoveMember(m: StoreMember) {
    if (!store) return;
    if (!window.confirm(`Remove ${m.email} from ${store.name}?`)) return;
    try {
      await api.removeStoreMember(store.id, m.user_id);
      toast.success(`Removed ${m.email}.`);
      await loadMembers(store.id);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to remove member.');
    }
  }

  async function handleDeleteStore() {
    if (!store) return;
    const typed = window.prompt(`Type "${store.name}" to permanently delete this store and all its invoices, API keys, and webhooks:`);
    if (typed !== store.name) return;

    deletingStore = true;
    try {
      await api.deleteStore(store.id);
      toast.success(`Store "${store.name}" deleted.`);
      await auth.refreshStores();
      router.navigate('/admin');
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to delete store.');
    } finally {
      deletingStore = false;
    }
  }
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">Store Settings &amp; Members</h1>
      <p class="page-subtitle">Configure confirmation policy, checkout branding, and team access.</p>
    </div>
  </div>

  {#if !store}
    <div class="card card-body empty-state"><h3>No store selected</h3></div>
  {:else}
    <!-- Payment & Checkout Policy -->
    <div class="card">
      <div class="card-header">
        <div>
          <h2 style="font-size: 15px;">Payment &amp; Checkout Settings</h2>
          <p class="text-xs muted">Late-payment grace monitoring automatically runs for 15 minutes after invoice expiry.</p>
        </div>
      </div>
      <div class="card-body">
        <form class="stack" onsubmit={handleSaveSettings}>
          {#if saveError}
            <div class="alert alert-danger">{saveError}</div>
          {/if}

          <div class="form-grid">
            <div class="field">
              <label for="st-name">Store Name</label>
              <input id="st-name" class="input" type="text" bind:value={name} required />
            </div>

            <div class="field">
              <label for="st-slug">Store Slug</label>
              <input id="st-slug" class="input mono" type="text" bind:value={slug} required />
            </div>
          </div>

          <div class="form-grid">
            <div class="field">
              <label for="st-confs">Required Confirmations (0–12)</label>
              <input
                id="st-confs"
                class="input mono"
                type="number"
                min="0"
                max="12"
                bind:value={requiredConfirmations}
              />
              <span class="field-hint">
                Default 0 (instant 0-conf settlement using Scruple's FSS-RBF and double-spend proof protection). Raise to 1–6+ (~5 min/block) for high-value orders.
              </span>
            </div>

            <div class="field">
              <label for="st-expiry">Default Invoice Expiry (seconds)</label>
              <input
                id="st-expiry"
                class="input mono"
                type="number"
                min="60"
                max="86400"
                bind:value={defaultExpirySecs}
              />
              <span class="field-hint">Range 60s to 86,400s (default 900s = 15 minutes).</span>
            </div>
          </div>

          <div class="form-grid">
            <div class="field">
              <label for="st-tol">Underpayment Tolerance (XSL)</label>
              <input
                id="st-tol"
                class="input mono"
                type="text"
                inputmode="decimal"
                bind:value={underpaymentToleranceXsl}
                placeholder="0"
              />
              <span class="field-hint">Invoices paid within this tolerance settle normally (default 0 XSL).</span>
            </div>

            <div class="field">
              <label for="st-pool">Low-Pool Warning Threshold</label>
              <input
                id="st-pool"
                class="input mono"
                type="number"
                min="0"
                max="10000"
                bind:value={lowPoolThreshold}
              />
            </div>
          </div>

          <div class="form-grid">
            <div class="field">
              <label for="st-color">Checkout Brand Color</label>
              <div class="row">
                <input
                  id="st-color"
                  type="color"
                  bind:value={brandColor}
                  style="width: 44px; height: 36px; border: 1px solid var(--border-strong); border-radius: 6px; padding: 2px; background: var(--surface);"
                />
                <input class="input mono" type="text" bind:value={brandColor} maxlength={7} />
              </div>
            </div>

            <div class="field">
              <label for="st-logo">Logo URL <span class="muted">(optional)</span></label>
              <input id="st-logo" class="input" type="url" bind:value={logoUrl} placeholder="https://shop.example.com/logo.png" />
            </div>
          </div>

          <div class="field">
            <label for="st-redirect">Default Redirect URL <span class="muted">(optional)</span></label>
            <input
              id="st-redirect"
              class="input"
              type="url"
              bind:value={defaultRedirectUrl}
              placeholder="https://shop.example.com/checkout/complete"
            />
            <span class="field-hint">Shown on the settled checkout receipt unless overridden per invoice.</span>
          </div>

          <div class="row" style="justify-content: flex-end;">
            <button type="submit" class="btn btn-primary" disabled={saving}>
              {saving ? 'Saving…' : 'Save Store Settings'}
            </button>
          </div>
        </form>
      </div>
    </div>

    <!-- Store Members -->
    <div class="card">
      <div class="card-header">
        <div>
          <h2 style="font-size: 15px;">Store Members</h2>
          <p class="text-xs muted">Assign existing ScruplePay users as <span class="mono">owner</span>, <span class="mono">manager</span>, or <span class="mono">viewer</span>.</p>
        </div>
      </div>

      <div class="card-body stack">
        <form class="member-form" onsubmit={handleAddMember}>
          <input
            class="input"
            type="email"
            bind:value={memberEmail}
            placeholder="teammate@example.com"
            aria-label="Member email"
            required
          />
          <select class="select" bind:value={memberRole} aria-label="Member role" style="width: 140px;">
            <option value="owner">Owner</option>
            <option value="manager">Manager</option>
            <option value="viewer">Viewer</option>
          </select>
          <button type="submit" class="btn btn-primary" disabled={addingMember}>
            {addingMember ? 'Adding…' : 'Add Member'}
          </button>
        </form>

        {#if memberError}
          <div class="alert alert-danger">{memberError}</div>
        {/if}

        {#if loadingMembers && members.length === 0}
          <div class="row" style="padding: 12px 0;">
            <span class="spinner"></span>
            <span class="muted text-sm">Loading members…</span>
          </div>
        {:else if members.length === 0}
          <p class="text-sm muted">No store members listed.</p>
        {:else}
          <div class="table-wrap">
            <table class="data-table">
              <thead>
                <tr>
                  <th>User</th>
                  <th>Role</th>
                  <th>Added</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {#each members as m (m.user_id)}
                  <tr>
                    <td>
                      <div style="font-weight: 500;">{m.name}</div>
                      <div class="text-xs muted">{m.email}</div>
                    </td>
                    <td><StatusBadge status={m.role} dot={false} /></td>
                    <td class="text-xs muted">{formatDateTime(m.created_at)}</td>
                    <td style="text-align: right;">
                      <button
                        type="button"
                        class="btn btn-danger-outline btn-xs"
                        onclick={() => handleRemoveMember(m)}
                      >
                        Remove
                      </button>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </div>
    </div>

    <!-- Danger Zone -->
    <div class="card danger-card">
      <div class="card-body row-wrap" style="justify-content: space-between;">
        <div>
          <h3 style="font-size: 14.5px; color: var(--danger);">Delete Store</h3>
          <p class="text-xs muted" style="margin-top: 2px;">
            Permanently removes <strong>{store.name}</strong> and its invoices, address pool, API keys, and webhooks. On-chain Scruple funds remain untouched in your offline wallet.
          </p>
        </div>
        <button type="button" class="btn btn-danger-outline btn-sm" disabled={deletingStore} onclick={handleDeleteStore}>
          {deletingStore ? 'Deleting…' : 'Delete Store'}
        </button>
      </div>
    </div>
  {/if}
</div>

<style>
  .member-form {
    display: flex;
    flex-wrap: wrap;
    gap: 10px;
  }

  .member-form input {
    flex: 1;
    min-width: 220px;
  }

  .danger-card {
    border-color: var(--danger-border);
  }
</style>
