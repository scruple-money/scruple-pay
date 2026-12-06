<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatDateTime, formatRelativeTime } from '../lib/format';
  import { toast } from '../lib/toast.svelte';
  import { ALL_WEBHOOK_EVENTS, type Webhook, type WebhookDelivery } from '../lib/types';
  import CopyButton from '../components/CopyButton.svelte';
  import Modal from '../components/Modal.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';

  let webhooks = $state<Webhook[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);

  // Selected webhook for deliveries drawer/panel
  let selectedWebhookId = $state<string | null>(null);
  let deliveries = $state<WebhookDelivery[]>([]);
  let loadingDeliveries = $state(false);
  let testingId = $state<string | null>(null);
  let redeliveringId = $state<string | null>(null);
  let rotatingId = $state<string | null>(null);

  // Show-once signing secret banner (after create or rotate)
  let revealedSecret = $state<{ url: string; secret: string } | null>(null);

  // Create/Edit modal
  let editorOpen = $state(false);
  let editingWebhook = $state<Webhook | null>(null);
  let formUrl = $state('');
  let formEvents = $state<string[]>(['invoice.processing', 'invoice.settled', 'invoice.expired', 'invoice.invalid']);
  let formEnabled = $state(true);
  let saving = $state(false);
  let formError = $state<string | null>(null);

  const store = $derived(auth.activeStore);
  const storeId = $derived(auth.activeStore?.id ?? null);
  const selectedWebhook = $derived(webhooks.find((w) => w.id === selectedWebhookId) ?? null);

  const verifySnippet = $derived.by(() => {
    const sec = revealedSecret?.secret ?? 'whsec_your_signing_secret';
    return `// Node.js / Express HMAC-SHA256 verification
import crypto from 'node:crypto';

function verifyScruplePayWebhook(rawBody, headers, secret = '${sec}') {
  const ts = headers['x-scruplepay-timestamp'];
  const sig = headers['x-scruplepay-sig'] || '';
  if (!ts || Math.abs(Math.floor(Date.now() / 1000) - Number(ts)) > 300) return false;
  const expected = 'sha256=' + crypto.createHmac('sha256', secret).update(\`\${ts}.\${rawBody}\`).digest('hex');
  return sig.length === expected.length && crypto.timingSafeEqual(Buffer.from(sig), Buffer.from(expected));
}`;
  });

  async function loadWebhooks(storeId: string) {
    loading = true;
    error = null;
    try {
      const list = await api.listWebhooks(storeId);
      webhooks = list;
      if (selectedWebhookId && !list.some((w) => w.id === selectedWebhookId)) {
        selectedWebhookId = list[0]?.id ?? null;
      } else if (!selectedWebhookId && list.length > 0) {
        selectedWebhookId = list[0].id;
      }
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to load webhooks.';
    } finally {
      loading = false;
    }
  }

  async function loadDeliveries(storeId: string, webhookId: string) {
    loadingDeliveries = true;
    try {
      deliveries = await api.listWebhookDeliveries(storeId, webhookId);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to load delivery log.');
      deliveries = [];
    } finally {
      loadingDeliveries = false;
    }
  }

  $effect(() => {
    const id = storeId;
    if (id) {
      selectedWebhookId = null;
      deliveries = [];
      revealedSecret = null;
      void loadWebhooks(id);
    }
  });

  $effect(() => {
    const sid = storeId;
    const whId = selectedWebhookId;
    if (sid && whId) {
      void loadDeliveries(sid, whId);
    }
  });

  function openCreate() {
    editingWebhook = null;
    formUrl = '';
    formEvents = ['invoice.processing', 'invoice.settled', 'invoice.expired', 'invoice.invalid'];
    formEnabled = true;
    formError = null;
    editorOpen = true;
  }

  function openEdit(wh: Webhook) {
    editingWebhook = wh;
    formUrl = wh.url;
    formEvents = [...wh.events];
    formEnabled = wh.enabled;
    formError = null;
    editorOpen = true;
  }

  function toggleEvent(ev: string) {
    if (formEvents.includes(ev)) {
      formEvents = formEvents.filter((e) => e !== ev);
    } else {
      formEvents = [...formEvents, ev];
    }
  }

  async function handleSave(e: SubmitEvent) {
    e.preventDefault();
    if (!store) return;
    formError = null;

    if (!formUrl.trim()) {
      formError = 'Endpoint URL is required.';
      return;
    }
    if (formEvents.length === 0) {
      formError = 'Select at least one event.';
      return;
    }

    saving = true;
    try {
      if (editingWebhook) {
        await api.updateWebhook(store.id, editingWebhook.id, {
          url: formUrl.trim(),
          events: formEvents,
          enabled: formEnabled,
        });
        toast.success('Webhook endpoint updated.');
      } else {
        const created = await api.createWebhook(store.id, {
          url: formUrl.trim(),
          events: formEvents,
          enabled: formEnabled,
        });
        if (created.secret) {
          revealedSecret = { url: created.url, secret: created.secret };
        }
        selectedWebhookId = created.id;
        toast.success('Webhook created. Copy the signing secret below.');
      }
      editorOpen = false;
      await loadWebhooks(store.id);
    } catch (err) {
      formError = err instanceof ApiError ? err.message : 'Failed to save webhook.';
    } finally {
      saving = false;
    }
  }

  async function handleDelete(wh: Webhook) {
    if (!store) return;
    if (!window.confirm(`Delete webhook endpoint ${wh.url}?`)) return;
    try {
      await api.deleteWebhook(store.id, wh.id);
      toast.success('Webhook deleted.');
      await loadWebhooks(store.id);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to delete webhook.');
    }
  }

  async function handleRotateSecret(wh: Webhook) {
    if (!store) return;
    if (!window.confirm(`Rotate HMAC signing secret for ${wh.url}? Existing verification using the old secret will immediately fail.`)) {
      return;
    }
    rotatingId = wh.id;
    try {
      const updated = await api.rotateWebhookSecret(store.id, wh.id);
      if (updated.secret) {
        revealedSecret = { url: updated.url, secret: updated.secret };
      }
      toast.success('Signing secret rotated. Copy the new secret now.');
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to rotate secret.');
    } finally {
      rotatingId = null;
    }
  }

  async function handleSendTest(wh: Webhook) {
    if (!store) return;
    testingId = wh.id;
    try {
      const delivery = await api.testWebhook(store.id, wh.id);
      selectedWebhookId = wh.id;
      await loadDeliveries(store.id, wh.id);
      if (delivery.status === 'succeeded') {
        toast.success(`Test event delivered (HTTP ${delivery.http_status ?? 200}).`);
      } else {
        toast.error(`Test delivery failed: ${delivery.error_message ?? `HTTP ${delivery.http_status ?? 'error'}`}`);
      }
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to dispatch test webhook.');
    } finally {
      testingId = null;
    }
  }

  async function handleRedeliver(deliveryId: string) {
    if (!store || !selectedWebhookId) return;
    redeliveringId = deliveryId;
    try {
      await api.redeliverWebhook(store.id, deliveryId);
      toast.success('Redelivery queued.');
      await loadDeliveries(store.id, selectedWebhookId);
    } catch (err) {
      toast.error(err instanceof ApiError ? err.message : 'Failed to redeliver event.');
    } finally {
      redeliveringId = null;
    }
  }
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">Webhooks</h1>
      <p class="page-subtitle">HMAC-SHA256 signed event notifications with automatic exponential-backoff retries.</p>
    </div>
    {#if store}
      <button type="button" class="btn btn-primary" onclick={openCreate}>
        + Add Webhook
      </button>
    {/if}
  </div>

  {#if !store}
    <div class="card card-body empty-state"><h3>No store selected</h3></div>
  {:else}
    {#if revealedSecret}
      <div class="card secret-banner">
        <div class="row" style="justify-content: space-between; margin-bottom: 10px;">
          <div>
            <strong style="color: var(--success);">Webhook Signing Secret — Copy Now</strong>
            <p class="text-xs muted">
              Endpoint: <span class="mono">{revealedSecret.url}</span>. Stored AES-256-GCM encrypted at rest; rotate anytime to issue a new secret.
            </p>
          </div>
          <button type="button" class="btn btn-ghost btn-xs" onclick={() => { revealedSecret = null; }}>
            Dismiss
          </button>
        </div>
        <div class="secret-box">
          <code class="mono text-sm" style="word-break: break-all;">{revealedSecret.secret}</code>
          <CopyButton text={revealedSecret.secret} label="Copy Secret" copiedLabel="Secret Copied" variant="primary" />
        </div>
      </div>
    {/if}

    {#if error}
      <div class="alert alert-danger">{error}</div>
    {/if}

    <!-- Endpoints List -->
    <div class="card">
      <div class="card-header">
        <h2 style="font-size: 15px;">Configured Endpoints</h2>
        <span class="text-xs muted">{webhooks.length} total</span>
      </div>

      {#if loading && webhooks.length === 0}
        <div class="card-body row" style="justify-content: center; padding: 40px;">
          <span class="spinner"></span>
          <span class="muted">Loading webhooks…</span>
        </div>
      {:else if webhooks.length === 0}
        <div class="empty-state">
          <h3>No webhooks configured</h3>
          <p class="text-sm" style="margin-bottom: 14px;">
            Register an HTTPS endpoint to receive real-time <span class="code-inline">invoice.settled</span> and status updates.
          </p>
          <button type="button" class="btn btn-primary btn-sm" onclick={openCreate}>
            Add Webhook
          </button>
        </div>
      {:else}
        <div class="table-wrap">
          <table class="data-table">
            <thead>
              <tr>
                <th>Endpoint URL</th>
                <th>Subscribed Events</th>
                <th>Status</th>
                <th>Actions</th>
              </tr>
            </thead>
            <tbody>
              {#each webhooks as wh (wh.id)}
                <tr
                  class="clickable"
                  class:selected-row={selectedWebhookId === wh.id}
                  onclick={() => { selectedWebhookId = wh.id; }}
                >
                  <td class="mono text-xs" style="word-break: break-all; max-width: 300px;">{wh.url}</td>
                  <td>
                    <div class="row-wrap" style="gap: 4px;">
                      {#each wh.events as ev (ev)}
                        <span class="badge badge-neutral">{ev}</span>
                      {/each}
                    </div>
                  </td>
                  <td>
                    <StatusBadge status={wh.enabled ? 'enabled' : 'disabled'} />
                  </td>
                  <td style="text-align: right;" onclick={(e) => e.stopPropagation()}>
                    <div class="row" style="justify-content: flex-end; gap: 6px;">
                      <button
                        type="button"
                        class="btn btn-xs"
                        disabled={testingId === wh.id}
                        onclick={() => handleSendTest(wh)}
                      >
                        {testingId === wh.id ? 'Sending…' : 'Send Test'}
                      </button>
                      <button
                        type="button"
                        class="btn btn-xs"
                        disabled={rotatingId === wh.id}
                        onclick={() => handleRotateSecret(wh)}
                      >
                        Rotate Secret
                      </button>
                      <button type="button" class="btn btn-xs" onclick={() => openEdit(wh)}>
                        Edit
                      </button>
                      <button type="button" class="btn btn-danger-outline btn-xs" onclick={() => handleDelete(wh)}>
                        Delete
                      </button>
                    </div>
                  </td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {/if}
    </div>

    <!-- Delivery History for Selected Endpoint -->
    {#if selectedWebhook}
      <div class="card">
        <div class="card-header">
          <div>
            <h2 style="font-size: 15px;">Delivery History</h2>
            <p class="text-xs muted mono">{selectedWebhook.url}</p>
          </div>
          <button
            type="button"
            class="btn btn-sm"
            onclick={() => store && selectedWebhook && loadDeliveries(store.id, selectedWebhook.id)}
            disabled={loadingDeliveries}
          >
            Refresh Log
          </button>
        </div>

        {#if loadingDeliveries && deliveries.length === 0}
          <div class="card-body row" style="justify-content: center; padding: 32px;">
            <span class="spinner"></span>
            <span class="muted">Loading deliveries…</span>
          </div>
        {:else if deliveries.length === 0}
          <div class="empty-state">
            <p class="text-sm">No deliveries recorded yet. Click <strong>Send Test</strong> above to verify your receiver.</p>
          </div>
        {:else}
          <div class="table-wrap">
            <table class="data-table">
              <thead>
                <tr>
                  <th>Event</th>
                  <th>Status</th>
                  <th>HTTP</th>
                  <th>Attempts</th>
                  <th>Response / Error</th>
                  <th>Time</th>
                  <th></th>
                </tr>
              </thead>
              <tbody>
                {#each deliveries as del (del.id)}
                  <tr>
                    <td>
                      <div class="mono text-xs" style="font-weight: 600;">{del.event_type}</div>
                      <div class="mono text-xs muted">{del.id}</div>
                    </td>
                    <td><StatusBadge status={del.status} /></td>
                    <td class="mono tabular text-xs">{del.http_status ?? '—'}</td>
                    <td class="mono tabular text-xs">{del.attempt} / {del.max_attempts}</td>
                    <td class="text-xs" style="max-width: 280px;">
                      {#if del.error_message}
                        <div style="color: var(--danger); word-break: break-word;">{del.error_message}</div>
                      {/if}
                      {#if del.response_body_snippet}
                        <div class="mono muted" style="word-break: break-word; max-height: 44px; overflow: hidden;">
                          {del.response_body_snippet}
                        </div>
                      {/if}
                      {#if !del.error_message && !del.response_body_snippet}
                        <span class="muted">—</span>
                      {/if}
                    </td>
                    <td class="text-xs muted" title={formatDateTime(del.created_at)}>
                      {formatRelativeTime(del.created_at)}
                    </td>
                    <td style="text-align: right;">
                      <button
                        type="button"
                        class="btn btn-xs"
                        disabled={redeliveringId === del.id}
                        onclick={() => handleRedeliver(del.id)}
                      >
                        {redeliveringId === del.id ? 'Queuing…' : 'Redeliver'}
                      </button>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </div>
    {/if}

    <!-- Signature Verification Reference -->
    <div class="card">
      <div class="card-header">
        <div>
          <h2 style="font-size: 15px;">Signature Verification Reference</h2>
          <p class="text-xs muted">
            Verify <span class="code-inline">X-ScruplePay-Sig</span> using <span class="code-inline">HMAC-SHA256(secret, "&#123;timestamp&#125;.&#123;raw_body&#125;")</span>.
          </p>
        </div>
        <CopyButton text={verifySnippet} label="Copy Snippet" size="xs" />
      </div>
      <div class="card-body">
        <pre class="code-block">{verifySnippet}</pre>
      </div>
    </div>
  {/if}
</div>

<Modal
  open={editorOpen}
  title={editingWebhook ? 'Edit Webhook Endpoint' : 'Add Webhook Endpoint'}
  subtitle="Payloads are signed with HMAC-SHA256 and retried up to 8 times on failure."
  onclose={() => { editorOpen = false; }}
>
  <form class="stack" onsubmit={handleSave}>
    {#if formError}
      <div class="alert alert-danger">{formError}</div>
    {/if}

    <div class="field">
      <label for="wh-url">Endpoint URL</label>
      <input
        id="wh-url"
        class="input mono"
        type="url"
        bind:value={formUrl}
        placeholder="https://shop.example.com/webhooks/scruplepay"
        required
      />
      <span class="field-hint">Private/loopback URLs are blocked by SSRF protection unless enabled in dev config.</span>
    </div>

    <div class="field">
      <span class="field-label">Events</span>
      <div class="event-list">
        {#each ALL_WEBHOOK_EVENTS as ev (ev.id)}
          <label class="event-item">
            <input
              type="checkbox"
              checked={formEvents.includes(ev.id)}
              onchange={() => toggleEvent(ev.id)}
            />
            <div>
              <div class="mono text-xs" style="font-weight: 600;">{ev.label}</div>
              <div class="text-xs muted">{ev.description}</div>
            </div>
          </label>
        {/each}
      </div>
    </div>

    <label class="row text-sm" style="cursor: pointer;">
      <input type="checkbox" bind:checked={formEnabled} />
      <span>Endpoint enabled</span>
    </label>

    <div class="row" style="justify-content: flex-end; margin-top: 4px;">
      <button type="button" class="btn" onclick={() => { editorOpen = false; }}>
        Cancel
      </button>
      <button type="submit" class="btn btn-primary" disabled={saving}>
        {saving ? 'Saving…' : editingWebhook ? 'Save Changes' : 'Create Webhook'}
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

  .selected-row {
    background: var(--accent-soft);
  }

  .event-list {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }

  .event-item {
    display: flex;
    align-items: flex-start;
    gap: 10px;
    padding: 9px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface-hover);
    cursor: pointer;
  }

  .event-item input {
    margin-top: 2px;
  }
</style>
