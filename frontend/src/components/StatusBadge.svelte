<script lang="ts">
  interface Props {
    status: string;
    label?: string;
    dot?: boolean;
  }

  let { status, label, dot = true }: Props = $props();

  const tone = $derived.by(() => {
    switch (status) {
      case 'settled':
      case 'succeeded':
      case 'available':
      case 'synced':
      case 'active':
      case 'enabled':
        return 'badge-success';
      case 'processing':
      case 'pending':
      case 'syncing':
      case 'assigned':
        return 'badge-warning';
      case 'invalid':
      case 'failed':
      case 'dead':
      case 'revoked':
      case 'offline':
      case 'disabled':
        return 'badge-danger';
      case 'new':
      case 'info':
      case 'owner':
      case 'admin':
        return 'badge-info';
      case 'expired':
      case 'retired':
      case 'viewer':
      case 'user':
      default:
        return 'badge-neutral';
    }
  });

  const displayLabel = $derived(
    label ??
      (status.length > 0 ? status.charAt(0).toUpperCase() + status.slice(1).replace(/_/g, ' ') : '')
  );
</script>

<span class={`badge ${tone}`}>
  {#if dot}
    <span class="badge-dot" aria-hidden="true"></span>
  {/if}
  {displayLabel}
</span>
