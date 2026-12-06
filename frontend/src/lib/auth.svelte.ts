import { api, setCsrfToken, setUnauthorizedHandler } from './api';
import { router } from './router.svelte';
import type { ScrupleNetwork, Store, User } from './types';

const ACTIVE_STORE_KEY = 'scruplepay_active_store_id';

class AuthStore {
  initialized = $state(false);
  loading = $state(false);
  needsSetup = $state(false);
  network = $state<ScrupleNetwork>('mainnet');
  user = $state<User | null>(null);
  stores = $state<Store[]>([]);
  activeStoreId = $state<string | null>(
    typeof localStorage !== 'undefined' ? localStorage.getItem(ACTIVE_STORE_KEY) : null
  );

  activeStore = $derived(
    this.stores.find((s) => s.id === this.activeStoreId) ?? this.stores[0] ?? null
  );

  isAdmin = $derived(this.user?.role === 'admin');
  totpEnabled = $derived(Boolean(this.user?.totp_enabled));

  constructor() {
    setUnauthorizedHandler(() => {
      if (this.user) {
        this.user = null;
        this.stores = [];
        setCsrfToken(null);
        if (router.route.name !== 'checkout' && router.route.name !== 'login' && router.route.name !== 'setup') {
          router.navigate('/login', { replace: true });
        }
      }
    });
  }

  async init(force = false) {
    if (this.initialized && !force) return;
    this.loading = true;
    try {
      const status = await api.getBootstrapStatus();
      this.needsSetup = status.needs_setup;
      this.network = status.network;

      if (status.needs_setup) {
        this.user = null;
        this.stores = [];
        setCsrfToken(null);
        return;
      }

      try {
        const session = await api.me();
        this.user = session.user;
        setCsrfToken(session.csrf_token);
        await this.refreshStores();
      } catch {
        this.user = null;
        this.stores = [];
        setCsrfToken(null);
      }
    } finally {
      this.loading = false;
      this.initialized = true;
    }
  }

  async refreshStores(selectId?: string) {
    if (!this.user) {
      this.stores = [];
      return;
    }
    const list = await api.listStores();
    this.stores = list;
    if (selectId && list.some((s) => s.id === selectId)) {
      this.setActiveStore(selectId);
    } else if (!this.activeStoreId || !list.some((s) => s.id === this.activeStoreId)) {
      this.setActiveStore(list[0]?.id ?? null);
    }
  }

  setActiveStore(storeId: string | null) {
    this.activeStoreId = storeId;
    if (typeof localStorage !== 'undefined') {
      if (storeId) {
        localStorage.setItem(ACTIVE_STORE_KEY, storeId);
      } else {
        localStorage.removeItem(ACTIVE_STORE_KEY);
      }
    }
  }

  async applySession(user: User, csrfToken: string, initialStore?: Store) {
    this.user = user;
    this.needsSetup = false;
    setCsrfToken(csrfToken);
    await this.refreshStores(initialStore?.id);
  }

  setTotpEnabled(enabled: boolean) {
    if (this.user) {
      this.user = { ...this.user, totp_enabled: enabled };
    }
  }

  async logout() {
    try {
      await api.logout();
    } catch {
      // Ignore network/401 on logout
    }
    this.user = null;
    this.stores = [];
    setCsrfToken(null);
    router.navigate('/login', { replace: true });
  }
}

export const auth = new AuthStore();
