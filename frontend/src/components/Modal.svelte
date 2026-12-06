<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    open: boolean;
    title: string;
    subtitle?: string;
    width?: string;
    dismissible?: boolean;
    onclose: () => void;
    children: Snippet;
  }

  let { open, title, subtitle, width = '520px', dismissible = true, onclose, children }: Props = $props();

  function handleKeydown(e: KeyboardEvent) {
    if (open && dismissible && e.key === 'Escape') {
      onclose();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if open}
  <div
    class="modal-backdrop"
    role="presentation"
    onclick={(e) => {
      if (dismissible && e.target === e.currentTarget) onclose();
    }}
  >
    <div
      class="modal-panel"
      role="dialog"
      aria-modal="true"
      aria-label={title}
      style={`max-width: ${width};`}
    >
      <div class="modal-header">
        <div>
          <h2 class="modal-title">{title}</h2>
          {#if subtitle}
            <p class="text-sm muted" style="margin-top: 2px;">{subtitle}</p>
          {/if}
        </div>
        {#if dismissible}
          <button type="button" class="btn btn-ghost btn-sm" aria-label="Close" onclick={onclose}>
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
              <line x1="18" y1="6" x2="6" y2="18"></line>
              <line x1="6" y1="6" x2="18" y2="18"></line>
            </svg>
          </button>
        {/if}
      </div>
      <div class="modal-body">
        {@render children()}
      </div>
    </div>
  </div>
{/if}

<style>
  .modal-backdrop {
    position: fixed;
    inset: 0;
    z-index: 60;
    background: rgba(15, 23, 42, 0.48);
    backdrop-filter: blur(2px);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 16px;
    overflow-y: auto;
  }

  .modal-panel {
    width: 100%;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius-lg);
    box-shadow: var(--shadow-md);
    max-height: calc(100vh - 32px);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }

  .modal-header {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
    padding: 16px 20px;
    border-bottom: 1px solid var(--border);
  }

  .modal-title {
    font-size: 16px;
    font-weight: 600;
  }

  .modal-body {
    padding: 20px;
    overflow-y: auto;
  }
</style>
