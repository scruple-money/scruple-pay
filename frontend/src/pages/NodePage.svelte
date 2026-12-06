<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import { auth } from '../lib/auth.svelte';
  import { formatBytes, formatGrainsAsXsl, truncateMiddle } from '../lib/format';
  import { toast } from '../lib/toast.svelte';
  import type { NodeMode, NodeSettings, NodeStatus, ScrupleNetwork } from '../lib/types';
  import CopyButton from '../components/CopyButton.svelte';
  import StatusBadge from '../components/StatusBadge.svelte';

  let status = $state<NodeStatus | null>(null);
  let settings = $state<NodeSettings | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

  // Settings form (global admin)
  let mode = $state<NodeMode>('embedded');
  let rpcUrl = $state('');
  let cookiePath = $state('');
  let rpcToken = $state('');
  let clearRpcToken = $state(false);
  let network = $state<ScrupleNetwork>('mainnet');
  let saving = $state(false);
  let saveError = $state<string | null>(null);

  const syncPct = $derived.by(() => {
    if (!status || !status.connected) return 0;
    if (status.synced) return 100;
    if (status.header_height <= 0) return 0;
    return Math.min(99, Math.round((status.height / status.header_height) * 100));
  });

  async function loadAll() {
    loading = true;
    error = null;
    try {
      const s = await api.getNodeStatus();
      status = s;
      if (auth.isAdmin) {
        const cfg = await api.getNodeSettings();
        settings = cfg;
        mode = cfg.mode;
        rpcUrl = cfg.rpc_url;
        cookiePath = cfg.cookie_path ?? '';
        network = cfg.network;
        rpcToken = '';
        clearRpcToken = false;
      }
    } catch (err) {
      error = err instanceof ApiError ? err.message : 'Failed to load node status.';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    void loadAll();
  });

  async function handleSave(e: SubmitEvent) {
    e.preventDefault();
    saveError = null;
    if (!rpcUrl.trim()) {
      saveError = 'RPC URL is required.';
      return;
    }

    saving = true;
    try {
      const res = await api.updateNodeSettings({
        mode,
        rpc_url: rpcUrl.trim(),
        cookie_path: mode === 'embedded' || cookiePath.trim() ? cookiePath.trim() || null : null,
        rpc_token: rpcToken.trim() ? rpcToken.trim() : undefined,
        clear_rpc_token: clearRpcToken || undefined,
        network,
      });
      settings = res.settings;
      status = res.status;
      rpcToken = '';
      clearRpcToken = false;
      auth.network = res.settings.network;
      if (res.status.connected) {
        toast.success(`Connected to Scruple ${res.status.network} node at height ${res.status.height}.`);
      } else {
        toast.error(`Settings saved, but node connection failed: ${res.status.last_error ?? 'unreachable'}`);
      }
    } catch (err) {
      saveError = err instanceof ApiError ? err.message : 'Failed to update node settings.';
    } finally {
      saving = false;
    }
  }
</script>

<div class="stack">
  <div class="page-header">
    <div>
      <h1 class="page-title">Scruple Node</h1>
      <p class="page-subtitle">Live validating node telemetry and embedded/external RPC connection settings.</p>
    </div>
    <button type="button" class="btn" onclick={loadAll} disabled={loading}>
      {loading ? 'Checking…' : 'Test & Refresh'}
    </button>
  </div>

  {#if error}
    <div class="alert alert-danger">{error}</div>
  {:else if loading && !status}
    <div class="card card-body row" style="justify-content: center; padding: 48px;">
      <span class="spinner"></span>
      <span class="muted">Querying Scruple node…</span>
    </div>
  {:else if status}
    {#if !status.connected}
      <div class="alert alert-danger">
        <div>
          <strong>Scruple node is unreachable</strong>
          {#if status.last_error}
            <p class="text-xs mono" style="margin-top: 3px;">{status.last_error}</p>
          {/if}
        </div>
      </div>
    {:else if !status.txindex}
      <div class="alert alert-warning">
        <div>
          <strong>Transaction index (<span class="mono">--txindex</span>) is disabled on this node.</strong>
          <p class="text-xs" style="margin-top: 2px;">
            Confirmed transaction lookups via <span class="mono">get_tx</span> require starting <span class="mono">scruple node</span> with <span class="mono">--txindex</span>.
          </p>
        </div>
      </div>
    {/if}

    {#if status.clock_skew_warnings > 0}
      <div class="alert alert-warning">
        <strong>Clock skew warnings ({status.clock_skew_warnings}):</strong> Check NTP synchronization on the node host.
      </div>
    {/if}

    <!-- Live Node Telemetry -->
    <div class="card">
      <div class="card-header">
        <div class="row" style="gap: 10px;">
          <h2 style="font-size: 15px;">Live Node Status</h2>
          <StatusBadge
            status={status.connected ? (status.synced ? 'synced' : 'syncing') : 'offline'}
            label={status.connected ? (status.synced ? 'Synced' : `Syncing ${syncPct}%`) : 'Disconnected'}
          />
        </div>
        <span class="badge badge-neutral mono">{status.network}</span>
      </div>

      <div class="card-body stack">
        {#if status.connected}
          <div>
            <div class="row" style="justify-content: space-between; margin-bottom: 6px;">
              <span class="text-xs muted">Chain Sync Progress</span>
              <span class="mono text-xs tabular">
                Block {status.height.toLocaleString()} / {status.header_height.toLocaleString()} ({syncPct}%)
              </span>
            </div>
            <div class="progress-track">
              <div class="progress-fill" style={`width: ${syncPct}%;`}></div>
            </div>
          </div>
        {/if}

        <div class="telemetry-grid">
          <div class="tele-item">
            <span class="tele-label">Block Height</span>
            <span class="tele-val mono tabular">{status.height.toLocaleString()}</span>
          </div>
          <div class="tele-item">
            <span class="tele-label">Header Height</span>
            <span class="tele-val mono tabular">{status.header_height.toLocaleString()}</span>
          </div>
          <div class="tele-item">
            <span class="tele-label">Connected Peers</span>
            <span class="tele-val mono tabular">{status.connected_peers}</span>
          </div>
          <div class="tele-item">
            <span class="tele-label">Mempool</span>
            <span class="tele-val mono tabular">{status.mempool_len} txs ({formatBytes(status.mempool_bytes)})</span>
          </div>
          <div class="tele-item">
            <span class="tele-label">TX Index</span>
            <span class="tele-val">
              <StatusBadge status={status.txindex ? 'enabled' : 'disabled'} label={status.txindex ? 'Enabled' : 'Disabled'} />
            </span>
          </div>
          <div class="tele-item">
            <span class="tele-label">Active DS-Proofs</span>
            <span class="tele-val mono tabular">{status.dsproof_count}</span>
          </div>
          <div class="tele-item">
            <span class="tele-label">UTXO Set</span>
            <span class="tele-val mono tabular">{status.utxo_count.toLocaleString()}</span>
          </div>
          <div class="tele-item">
            <span class="tele-label">Dust Floor</span>
            <span class="tele-val mono tabular">{formatGrainsAsXsl(status.dust_floor)} XSL</span>
          </div>
        </div>

        {#if status.tip_hash}
          <div class="tip-bar">
            <span class="text-xs muted">Tip Hash</span>
            <span class="mono text-xs" title={status.tip_hash}>{truncateMiddle(status.tip_hash, 18, 18)}</span>
            <CopyButton text={status.tip_hash} label="Copy" size="xs" />
          </div>
        {/if}
      </div>
    </div>

    <!-- Node Connection Settings (Admin Only) -->
    {#if auth.isAdmin && settings}
      <div class="card">
        <div class="card-header">
          <div>
            <h2 style="font-size: 15px;">Node Connection Configuration</h2>
            <p class="text-xs muted">Use the embedded Docker cookie file or connect to an external Scruple node.</p>
          </div>
        </div>

        <div class="card-body">
          <form class="stack" onsubmit={handleSave}>
            {#if saveError}
              <div class="alert alert-danger">{saveError}</div>
            {/if}

            <div class="form-grid">
              <div class="field">
                <label for="node-mode">Connection Mode</label>
                <select id="node-mode" class="select" bind:value={mode}>
                  <option value="embedded">Embedded (Cookie File Auto-Reload)</option>
                  <option value="external">External Scruple Node</option>
                </select>
              </div>

              <div class="field">
                <label for="node-network">Network</label>
                <select id="node-network" class="select" bind:value={network}>
                  <option value="mainnet">Mainnet (xsl1…)</option>
                  <option value="testnet">Testnet (txsl1…)</option>
                  <option value="devnet">Devnet (dxsl1…)</option>
                </select>
              </div>
            </div>

            <div class="field">
              <label for="node-rpc-url">RPC Endpoint URL</label>
              <input
                id="node-rpc-url"
                class="input mono"
                type="url"
                bind:value={rpcUrl}
                placeholder="http://scruple-node:18332"
                required
              />
              <span class="field-hint">Plaintext internal HTTP/1.1 JSON-RPC endpoint of <span class="mono">scruple node</span>.</span>
            </div>

            <div class="field">
              <label for="node-cookie">
                Cookie File Path
                {#if mode === 'external'}<span class="muted">(optional if using static token below)</span>{/if}
              </label>
              <input
                id="node-cookie"
                class="input mono"
                type="text"
                bind:value={cookiePath}
                placeholder="/cookie/.cookie"
              />
              <span class="field-hint">
                Recommended: ScruplePay automatically reloads this <span class="mono">.cookie</span> file on HTTP 401 when the node restarts.
              </span>
            </div>

            {#if mode === 'external'}
              <div class="field">
                <label for="node-token">
                  External RPC Cookie / Token
                  {#if settings.has_manual_token}
                    <span class="badge badge-success" style="margin-left: 6px;">Stored Encrypted</span>
                  {/if}
                </label>
                <input
                  id="node-token"
                  class="input mono"
                  type="password"
                  bind:value={rpcToken}
                  placeholder={settings.has_manual_token ? 'Leave blank to keep stored token' : '64-hex cookie token'}
                  autocomplete="off"
                />
                {#if settings.has_manual_token}
                  <label class="row text-xs muted" style="margin-top: 4px; cursor: pointer;">
                    <input type="checkbox" bind:checked={clearRpcToken} />
                    <span>Clear stored manual token</span>
                  </label>
                {/if}
              </div>
            {/if}

            <div class="row" style="justify-content: flex-end;">
              <button type="submit" class="btn btn-primary" disabled={saving}>
                {saving ? 'Saving & Testing Connection…' : 'Save & Test Connection'}
              </button>
            </div>
          </form>
        </div>
      </div>
    {/if}
  {/if}
</div>

<style>
  .progress-track {
    width: 100%;
    height: 8px;
    background: var(--border);
    border-radius: 999px;
    overflow: hidden;
  }

  .progress-fill {
    height: 100%;
    background: var(--accent);
    border-radius: 999px;
    transition: width 0.25s ease;
  }

  .telemetry-grid {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 12px;
  }

  @media (max-width: 900px) {
    .telemetry-grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }

  .tele-item {
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    padding: 12px;
    background: var(--surface-hover);
    display: flex;
    flex-direction: column;
    gap: 4px;
  }

  .tele-label {
    font-size: 11.5px;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--muted);
  }

  .tele-val {
    font-size: 15px;
    font-weight: 600;
    color: var(--text);
  }

  .tip-bar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: var(--surface-subtle);
  }
</style>
