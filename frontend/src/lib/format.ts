import type { Invoice } from './types';

/**
 * Exact integer/BigInt Scruple (XSL / ℈) currency formatting and parsing.
 * 1 XSL = 100,000,000 grains (8 decimal places).
 * Mirrors backend/src/types.rs without floating-point precision loss.
 */

export const GRAINS_PER_XSL = 100_000_000n;
export const DUST_FLOOR_GRAINS = 5_000;
export const ECASH_MIN_AMOUNT_GRAINS = 2;
export const SCRUPLE_SYMBOL = '℈';

export function formatGrainsAsXsl(grains: number | bigint | string): string {
  let g: bigint;
  try {
    if (typeof grains === 'bigint') {
      g = grains;
    } else if (typeof grains === 'string') {
      const trimmed = grains.trim();
      if (!trimmed) return '0';
      g = BigInt(trimmed);
    } else {
      g = BigInt(Math.trunc(grains));
    }
  } catch {
    return '0';
  }
  const negative = g < 0n;
  const abs = negative ? -g : g;
  const whole = abs / GRAINS_PER_XSL;
  const frac = abs % GRAINS_PER_XSL;
  const sign = negative ? '-' : '';
  if (frac === 0n) {
    return `${sign}${whole.toString()}`;
  }
  const fracStr = frac.toString().padStart(8, '0').replace(/0+$/, '');
  return `${sign}${whole.toString()}.${fracStr}`;
}

export function parseXslToGrains(
  input: string
): { ok: true; grains: number; normalized: string } | { ok: false; error: string } {
  const s = input.trim();
  if (!s) {
    return { ok: false, error: 'Amount is required' };
  }
  if (s.startsWith('-') || s.startsWith('+')) {
    return { ok: false, error: 'Amount must be a positive decimal' };
  }
  const parts = s.split('.');
  if (parts.length > 2) {
    return { ok: false, error: 'Invalid decimal format' };
  }
  const [wholeStr, fracStr] = parts;
  if (!wholeStr || !/^\d+$/.test(wholeStr)) {
    return { ok: false, error: 'Enter a valid number (e.g. 1.5)' };
  }
  let frac = 0n;
  if (fracStr !== undefined) {
    if (fracStr.length === 0) {
      return { ok: false, error: 'Trailing decimal point without digits' };
    }
    if (fracStr.length > 8) {
      return { ok: false, error: 'XSL supports at most 8 decimal places (grains)' };
    }
    if (!/^\d+$/.test(fracStr)) {
      return { ok: false, error: 'Invalid fractional digits' };
    }
    frac = BigInt(fracStr.padEnd(8, '0'));
  }

  try {
    const whole = BigInt(wholeStr);
    const total = whole * GRAINS_PER_XSL + frac;
    if (total > BigInt(Number.MAX_SAFE_INTEGER)) {
      return { ok: false, error: 'Amount exceeds supported range' };
    }
    return {
      ok: true,
      grains: Number(total),
      normalized: formatGrainsAsXsl(total),
    };
  } catch {
    return { ok: false, error: 'Invalid amount' };
  }
}

export function invoiceMethodBadge(
  inv: Pick<Invoice, 'paid_method' | 'ecash_enabled' | 'onchain_enabled'>
): { label: string; cls: string } {
  if (inv.paid_method === 'ecash') return { label: 'Paid · Ecash', cls: 'badge-accent' };
  if (inv.paid_method === 'onchain') return { label: 'Paid · On-Chain', cls: 'badge-info' };
  if (inv.ecash_enabled && inv.onchain_enabled) {
    return { label: 'Ecash + On-Chain', cls: 'badge-accent' };
  }
  if (inv.ecash_enabled) return { label: 'Ecash', cls: 'badge-accent' };
  return { label: 'On-Chain', cls: 'badge-info' };
}

export function truncateMiddle(value: string, head = 12, tail = 8): string {
  if (!value || value.length <= head + tail + 3) {
    return value;
  }
  return `${value.slice(0, head)}…${value.slice(-tail)}`;
}

export function formatCountdown(totalSeconds: number): string {
  const s = Math.max(0, Math.floor(totalSeconds));
  const hrs = Math.floor(s / 3600);
  const mins = Math.floor((s % 3600) / 60);
  const secs = s % 60;
  const pad = (n: number) => n.toString().padStart(2, '0');
  if (hrs > 0) {
    return `${hrs}:${pad(mins)}:${pad(secs)}`;
  }
  return `${pad(mins)}:${pad(secs)}`;
}

export function formatDateTime(iso: string | null | undefined): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleString(undefined, {
    year: 'numeric',
    month: 'short',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
  });
}

export function formatUnixTimestamp(unixSecs: number | null | undefined): string {
  if (unixSecs === null || unixSecs === undefined || !Number.isFinite(unixSecs) || unixSecs <= 0) {
    return 'Pending';
  }
  const d = new Date(unixSecs * 1000);
  if (Number.isNaN(d.getTime())) return '—';
  return d.toLocaleString(undefined, {
    year: 'numeric',
    month: 'short',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function formatRelativeTime(iso: string | null | undefined): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  const diffSec = Math.round((Date.now() - d.getTime()) / 1000);
  const abs = Math.abs(diffSec);
  if (abs < 5) return 'just now';
  if (abs < 60) return diffSec >= 0 ? `${abs}s ago` : `in ${abs}s`;
  const mins = Math.round(abs / 60);
  if (mins < 60) return diffSec >= 0 ? `${mins}m ago` : `in ${mins}m`;
  const hrs = Math.round(mins / 60);
  if (hrs < 48) return diffSec >= 0 ? `${hrs}h ago` : `in ${hrs}h`;
  const days = Math.round(hrs / 24);
  return diffSec >= 0 ? `${days}d ago` : `in ${days}d`;
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const units = ['B', 'KB', 'MB', 'GB'];
  let idx = 0;
  let val = bytes;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx++;
  }
  return `${val < 10 && idx > 0 ? val.toFixed(1) : Math.round(val)} ${units[idx]}`;
}

/**
 * Defense-in-depth URL sanitizer: only permits http:// and https:// URLs.
 */
export function safeHttpUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol === 'http:' || parsed.protocol === 'https:') {
      return parsed.toString();
    }
    return null;
  } catch {
    return null;
  }
}

/**
 * Defense-in-depth URL sanitizer: only permits scruple: payment URIs.
 */
export function safeScrupleUri(uri: string | null | undefined): string | null {
  if (!uri) return null;
  const trimmed = uri.trim();
  return trimmed.startsWith('scruple:') ? trimmed : null;
}

export function safeBrandColor(color: string | null | undefined): string {
  if (color && /^#[0-9a-fA-F]{6}$/.test(color.trim())) {
    return color.trim();
  }
  return '#0f766e';
}

export async function copyToClipboard(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // fall through to textarea fallback
  }
  try {
    const el = document.createElement('textarea');
    el.value = text;
    el.setAttribute('readonly', '');
    el.style.position = 'fixed';
    el.style.opacity = '0';
    document.body.appendChild(el);
    el.select();
    const ok = document.execCommand('copy');
    document.body.removeChild(el);
    return ok;
  } catch {
    return false;
  }
}
