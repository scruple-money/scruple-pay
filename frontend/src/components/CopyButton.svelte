<script lang="ts">
  import { copyToClipboard } from '../lib/format';

  interface Props {
    text: string;
    label?: string;
    copiedLabel?: string;
    variant?: 'default' | 'primary' | 'ghost';
    size?: 'xs' | 'sm' | 'md';
    fullWidth?: boolean;
  }

  let {
    text,
    label = 'Copy',
    copiedLabel = 'Copied',
    variant = 'default',
    size = 'sm',
    fullWidth = false,
  }: Props = $props();

  let copied = $state(false);
  let timer: ReturnType<typeof setTimeout> | null = null;

  async function handleCopy() {
    const ok = await copyToClipboard(text);
    if (ok) {
      copied = true;
      if (timer) clearTimeout(timer);
      timer = setTimeout(() => {
        copied = false;
      }, 1800);
    }
  }
</script>

<button
  type="button"
  class="btn"
  class:btn-primary={variant === 'primary'}
  class:btn-ghost={variant === 'ghost'}
  class:btn-xs={size === 'xs'}
  class:btn-sm={size === 'sm'}
  class:copied
  style={fullWidth ? 'width: 100%;' : undefined}
  onclick={handleCopy}
>
  {#if copied}
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <polyline points="20 6 9 17 4 12"></polyline>
    </svg>
    <span>{copiedLabel}</span>
  {:else}
    <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect>
      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path>
    </svg>
    <span>{label}</span>
  {/if}
</button>

<style>
  .copied {
    border-color: var(--success-border);
    background: var(--success-bg);
    color: var(--success);
  }
</style>
