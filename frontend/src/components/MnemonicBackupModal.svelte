<script lang="ts">
  import CopyButton from './CopyButton.svelte';
  import Modal from './Modal.svelte';

  interface Props {
    open: boolean;
    mnemonic: string | null;
    title: string;
    subtitle: string;
    warningLabel?: string;
    warningText: string;
    metaLabel?: string;
    metaMonoValue?: string;
    copyLabel?: string;
    ackStrong: string;
    ackSuffix?: string;
    confirmLabel: string;
    confirmBusyLabel?: string;
    busy?: boolean;
    error?: string | null;
    onconfirm: () => void | Promise<void>;
  }

  let {
    open,
    mnemonic,
    title,
    subtitle,
    warningLabel = 'Critical:',
    warningText,
    metaLabel,
    metaMonoValue,
    copyLabel = 'Copy 24 Words',
    ackStrong,
    ackSuffix = 'I understand it will not be shown again.',
    confirmLabel,
    confirmBusyLabel = 'Confirming…',
    busy = false,
    error = null,
    onconfirm,
  }: Props = $props();

  let acknowledged = $state(false);

  const words = $derived(
    mnemonic ? mnemonic.trim().split(/\s+/).filter(Boolean) : []
  );

  // Reset acknowledgment whenever modal opens/closes or displays a new mnemonic
  $effect(() => {
    const _open = open;
    const _mnemonic = mnemonic;
    void _open;
    void _mnemonic;
    acknowledged = false;
  });

  async function handleConfirm() {
    if (!acknowledged || busy) return;
    await onconfirm();
  }
</script>

<Modal
  open={open && Boolean(mnemonic)}
  {title}
  {subtitle}
  width="600px"
  dismissible={false}
  onclose={() => {}}
>
  {#if mnemonic}
    <div class="stack">
      <div class="alert alert-danger text-xs">
        <div>
          <strong>{warningLabel}</strong> {warningText}
        </div>
      </div>

      {#if error}
        <div class="alert alert-danger text-xs" role="alert">{error}</div>
      {/if}

      <div class="mnemonic-grid">
        {#each words as word, idx (idx)}
          <div class="mnemonic-word mono">
            <span class="mnemonic-idx tabular">{idx + 1}.</span>
            <span>{word}</span>
          </div>
        {/each}
      </div>

      <div class="mnemonic-copy-bar">
        <div class="row-wrap" style="justify-content: space-between; gap: 8px;">
          <div class="text-xs" style="min-width: 0;">
            {#if metaMonoValue}
              <span class="muted">{metaLabel ?? 'Address:'}</span>
              <span class="mono" style="margin-left: 6px;">{metaMonoValue}</span>
            {:else}
              <span class="muted">{metaLabel ?? `BIP-39 Recovery Seed (${words.length} words)`}</span>
            {/if}
          </div>
          <CopyButton text={mnemonic} label={copyLabel} size="sm" />
        </div>
        <p class="clipboard-note text-xs muted">
          Clipboard security: Clear your clipboard after pasting into your password manager.
        </p>
      </div>

      <label class="ack-box">
        <input type="checkbox" bind:checked={acknowledged} />
        <span class="text-xs">
          <strong>{ackStrong}</strong>{#if ackSuffix}{' '}{ackSuffix}{/if}
        </span>
      </label>

      <div class="row" style="justify-content: flex-end;">
        <button
          type="button"
          class="btn btn-primary"
          disabled={!acknowledged || busy}
          onclick={handleConfirm}
        >
          {busy ? confirmBusyLabel : confirmLabel}
        </button>
      </div>
    </div>
  {/if}
</Modal>

<style>
  .mnemonic-grid {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 8px;
  }

  @media (max-width: 560px) {
    .mnemonic-grid {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }

  .mnemonic-word {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 7px 10px;
    background: var(--surface-subtle);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    font-size: 12.5px;
    font-weight: 600;
  }

  .mnemonic-idx {
    color: var(--muted);
    font-size: 11px;
    font-weight: 500;
    min-width: 20px;
  }

  .mnemonic-copy-bar {
    display: flex;
    flex-direction: column;
    gap: 6px;
    padding: 8px 10px;
    background: var(--surface-subtle);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
  }

  .clipboard-note {
    margin: 0;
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
