<script lang="ts">
  interface Props {
    status: string;
    label?: string;
    dot?: boolean;
  }

  let { status, label, dot = true }: Props = $props();

  const tone = $derived.by(() => {
    switch (status.toLowerCase()) {
      case 'settled':
      case 'succeeded':
      case 'available':
      case 'synced':
      case 'active':
      case 'enabled':
      case 'online':
      case 'healthy':
      case 'confirmed':
      case 'completed':
      case 'paid':
        return 'badge-success';
      case 'ecash':
        return 'badge-accent';
      case 'processing':
      case 'pending':
      case 'syncing':
      case 'assigned':
      case 'broadcast':
      case 'awaiting_refill':
      case 'unpaid':
        return 'badge-warning';
      case 'invalid':
      case 'failed':
      case 'dead':
      case 'revoked':
      case 'offline':
      case 'disabled':
      case 'error':
      case 'unhealthy':
        return 'badge-danger';
      case 'new':
      case 'info':
      case 'owner':
      case 'admin':
      case 'onchain':
      case 'refunded':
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
