export type RouteMatch =
  | { name: 'checkout'; invoiceId: string }
  | { name: 'setup' }
  | { name: 'login' }
  | { name: 'admin-overview' }
  | { name: 'admin-invoices' }
  | { name: 'admin-invoice-detail'; invoiceId: string }
  | { name: 'admin-wallet' }
  | { name: 'admin-node' }
  | { name: 'admin-api-keys' }
  | { name: 'admin-webhooks' }
  | { name: 'admin-settings' }
  | { name: 'admin-security' }
  | { name: 'admin-users' }
  | { name: 'root' }
  | { name: 'not-found'; path: string };

function normalizePath(raw: string): string {
  const withoutTrailing = raw.length > 1 ? raw.replace(/\/+$/, '') : raw;
  return withoutTrailing || '/';
}

export function matchRoute(pathname: string): RouteMatch {
  const path = normalizePath(pathname);

  if (path === '/') return { name: 'root' };
  if (path === '/setup') return { name: 'setup' };
  if (path === '/login') return { name: 'login' };

  const checkoutMatch = path.match(/^\/i\/([^/]+)$/);
  if (checkoutMatch) {
    return { name: 'checkout', invoiceId: decodeURIComponent(checkoutMatch[1]) };
  }

  if (path === '/admin' || path === '/admin/overview') {
    return { name: 'admin-overview' };
  }
  if (path === '/admin/invoices') {
    return { name: 'admin-invoices' };
  }
  const invoiceDetailMatch = path.match(/^\/admin\/invoices\/([^/]+)$/);
  if (invoiceDetailMatch) {
    return { name: 'admin-invoice-detail', invoiceId: decodeURIComponent(invoiceDetailMatch[1]) };
  }
  if (path === '/admin/wallet') return { name: 'admin-wallet' };
  if (path === '/admin/node') return { name: 'admin-node' };
  if (path === '/admin/api-keys') return { name: 'admin-api-keys' };
  if (path === '/admin/webhooks') return { name: 'admin-webhooks' };
  if (path === '/admin/settings') return { name: 'admin-settings' };
  if (path === '/admin/security') return { name: 'admin-security' };
  if (path === '/admin/users') return { name: 'admin-users' };

  return { name: 'not-found', path };
}

class RouterState {
  pathname = $state(typeof window !== 'undefined' ? window.location.pathname : '/');
  search = $state(typeof window !== 'undefined' ? window.location.search : '');

  route = $derived(matchRoute(this.pathname));

  constructor() {
    if (typeof window !== 'undefined') {
      window.addEventListener('popstate', () => {
        this.pathname = window.location.pathname;
        this.search = window.location.search;
      });
    }
  }

  navigate(to: string, options?: { replace?: boolean }) {
    if (typeof window === 'undefined') return;
    const url = new URL(to, window.location.origin);
    if (url.pathname === this.pathname && url.search === this.search) {
      return;
    }
    if (options?.replace) {
      window.history.replaceState({}, '', url.pathname + url.search);
    } else {
      window.history.pushState({}, '', url.pathname + url.search);
    }
    this.pathname = url.pathname;
    this.search = url.search;
    window.scrollTo({ top: 0 });
  }
}

export const router = new RouterState();
