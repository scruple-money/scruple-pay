<script lang="ts">
  import QRCode from 'qrcode';

  interface Props {
    value: string;
    size?: number;
    label?: string;
  }

  let { value, size = 220, label = 'Scruple payment QR code' }: Props = $props();
  let canvasEl = $state<HTMLCanvasElement | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const el = canvasEl;
    const text = value;
    const dim = size;
    if (!el || !text) return;

    let cancelled = false;
    error = null;

    QRCode.toCanvas(el, text, {
      width: dim,
      margin: 2,
      errorCorrectionLevel: 'M',
      color: {
        dark: '#0f172a',
        light: '#ffffff',
      },
    }).catch((err: unknown) => {
      if (!cancelled) {
        error = err instanceof Error ? err.message : 'Failed to render QR code';
      }
    });

    return () => {
      cancelled = true;
    };
  });
</script>

<div class="qr-frame" style={`width: ${size + 16}px; height: ${size + 16}px;`}>
  {#if error}
    <div class="qr-error text-xs">{error}</div>
  {:else}
    <canvas bind:this={canvasEl} width={size} height={size} aria-label={label}></canvas>
  {/if}
</div>

<style>
  .qr-frame {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    padding: 8px;
    background: #ffffff;
    border: 1px solid var(--border);
    border-radius: var(--radius);
    box-shadow: var(--shadow-xs);
  }

  canvas {
    display: block;
    max-width: 100%;
    height: auto;
  }

  .qr-error {
    color: var(--danger);
    text-align: center;
    padding: 12px;
  }
</style>
