<script lang="ts">
  import { auth } from './lib/auth.svelte';
  import { router } from './lib/router.svelte';
  import AdminLayout from './components/AdminLayout.svelte';
  import ToastHost from './components/ToastHost.svelte';
  import ApiKeysPage from './pages/ApiKeysPage.svelte';
  import CheckoutPage from './pages/CheckoutPage.svelte';
  import InvoiceDetailPage from './pages/InvoiceDetailPage.svelte';
  import InvoicesPage from './pages/InvoicesPage.svelte';
  import LoginPage from './pages/LoginPage.svelte';
  import NodePage from './pages/NodePage.svelte';
  import OverviewPage from './pages/OverviewPage.svelte';
  import SecurityPage from './pages/SecurityPage.svelte';
  import SetupPage from './pages/SetupPage.svelte';
  import StoreSettingsPage from './pages/StoreSettingsPage.svelte';
  import UsersPage from './pages/UsersPage.svelte';
  import WalletPage from './pages/WalletPage.svelte';
  import WebhooksPage from './pages/WebhooksPage.svelte';

  const isCheckout = $derived(router.route.name === 'checkout');

  // Initialize auth/bootstrap state for non-checkout routes
  $effect(() => {
    if (!isCheckout && !auth.initialized && !auth.loading) {
      void auth.init();
    }
  });

  // Route guard & redirects once initialized
  $effect(() => {
    if (isCheckout || !auth.initialized) return;

    const r = router.route.name;

    if (auth.needsSetup) {
      if (r !== 'setup') {
        router.navigate('/setup', { replace: true });
      }
      return;
    }

    if (r === 'setup') {
      router.navigate(auth.user ? '/admin' : '/login', { replace: true });
      return;
    }

    if (!auth.user) {
      if (r !== 'login') {
        router.navigate('/login', { replace: true });
      }
      return;
    }

    if (r === 'login' || r === 'root') {
      router.navigate('/admin', { replace: true });
    }
  });
</script>

{#if router.route.name === 'checkout'}
  <CheckoutPage invoiceId={router.route.invoiceId} />
{:else if !auth.initialized}
  <div class="boot-screen">
    <span class="spinner" style="width: 22px; height: 22px;"></span>
    <span class="muted text-sm">Loading ScruplePay…</span>
  </div>
{:else if router.route.name === 'setup'}
  <SetupPage />
{:else if router.route.name === 'login'}
  <LoginPage />
{:else if auth.user}
  <AdminLayout>
    {#if router.route.name === 'admin-overview'}
      <OverviewPage />
    {:else if router.route.name === 'admin-invoices'}
      <InvoicesPage />
    {:else if router.route.name === 'admin-invoice-detail'}
      <InvoiceDetailPage invoiceId={router.route.invoiceId} />
    {:else if router.route.name === 'admin-wallet'}
      <WalletPage />
    {:else if router.route.name === 'admin-node'}
      <NodePage />
    {:else if router.route.name === 'admin-api-keys'}
      <ApiKeysPage />
    {:else if router.route.name === 'admin-webhooks'}
      <WebhooksPage />
    {:else if router.route.name === 'admin-settings'}
      <StoreSettingsPage />
    {:else if router.route.name === 'admin-security'}
      <SecurityPage />
    {:else if router.route.name === 'admin-users'}
      <UsersPage />
    {:else}
      <div class="card card-body empty-state">
        <h3>Page not found</h3>
        <p class="text-sm" style="margin-bottom: 14px;">The requested route does not exist.</p>
        <button type="button" class="btn btn-primary btn-sm" onclick={() => router.navigate('/admin')}>
          Go to Overview
        </button>
      </div>
    {/if}
  </AdminLayout>
{/if}

<ToastHost />

<style>
  .boot-screen {
    min-height: 100vh;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: 10px;
  }
</style>
