<script lang="ts">
  import { toast } from '../lib/toast.svelte';
</script>

{#if toast.items.length > 0}
  <div class="toast-stack" role="status" aria-live="polite">
    {#each toast.items as item (item.id)}
      <div class={`toast toast-${item.kind}`}>
        <span>{item.message}</span>
        <button
          type="button"
          class="toast-close"
          aria-label="Dismiss"
          onclick={() => toast.dismiss(item.id)}
        >
          ×
        </button>
      </div>
    {/each}
  </div>
{/if}

<style>
  .toast-stack {
    position: fixed;
    right: 18px;
    bottom: 18px;
    z-index: 80;
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-width: 380px;
  }

  .toast {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding: 10px 14px;
    border-radius: var(--radius-sm);
    font-size: 13px;
    font-weight: 500;
    box-shadow: var(--shadow-md);
    border: 1px solid var(--border);
    background: var(--surface);
    color: var(--text);
  }

  .toast-success {
    background: var(--success-bg);
    border-color: var(--success-border);
    color: #065f46;
  }

  .toast-error {
    background: var(--danger-bg);
    border-color: var(--danger-border);
    color: #9f1239;
  }

  .toast-close {
    border: none;
    background: transparent;
    color: inherit;
    font-size: 16px;
    line-height: 1;
    cursor: pointer;
    padding: 2px 4px;
    opacity: 0.7;
  }

  .toast-close:hover {
    opacity: 1;
  }
</style>
