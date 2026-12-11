import type {
  AddressImportResult,
  ApiErrorEnvelope,
  ApiKey,
  AuthSessionResponse,
  BootstrapStatus,
  CheckoutInvoice,
  CreatedApiKey,
  CreateInvoiceRequest,
  CreateStoreRequest,
  EcashAddMintRequest,
  EcashAddMintResponse,
  EcashConsolidateResponse,
  EcashDeleteMintResponse,
  EcashInitRequest,
  EcashInitResponse,
  EcashMeltRequest,
  EcashMeltResponse,
  EcashMigrateResponse,
  EcashMintClaimRequest,
  EcashMintClaimResponse,
  EcashMintQuoteRequest,
  EcashMintQuoteResponse,
  EcashMintResponse,
  EcashReceiveRequest,
  EcashReceiveResponse,
  EcashSendRequest,
  EcashSendResponse,
  EcashTransactionResponse,
  EcashTransactionsListResponse,
  EcashUpdateMintRequest,
  EcashWalletOverview,
  EstimateFeeRequest,
  EstimateFeeResponse,
  GlobalRole,
  HotWalletConfirmBackupResponse,
  HotWalletCreateResponse,
  HotWalletImportResponse,
  Invoice,
  InvoiceStatus,
  ListResponse,
  Login2faResponse,
  LoginResponse,
  NodeMode,
  NodeSettings,
  NodeStatus,
  PaginatedInvoices,
  PayInvoiceWithEcashResponse,
  RegenerateRecoveryCodesResponse,
  ScrupleNetwork,
  SendCoinsRequest,
  SendCoinsResponse,
  SetupRequest,
  Store,
  StoreMember,
  StoreRole,
  StoreStats,
  TwoFactorDisableResponse,
  TwoFactorEnableResponse,
  TwoFactorSetupResponse,
  TwoFactorStatus,
  UpdateNodeSettingsResponse,
  UpdateStoreRequest,
  User,
  WalletBalance,
  WalletGenerateReceiveResponse,
  WalletMode,
  WalletReceiveResponse,
  WalletSummary,
  WalletTransaction,
  Webhook,
  WebhookDelivery,
} from './types';

export class ApiError extends Error {
  status: number;
  code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
    this.code = code;
  }
}

let csrfToken: string | null = null;
let onUnauthorized: (() => void) | null = null;

export function setCsrfToken(token: string | null) {
  csrfToken = token;
}

export function getCsrfToken(): string | null {
  return csrfToken;
}

export function setUnauthorizedHandler(handler: (() => void) | null) {
  onUnauthorized = handler;
}

async function request<T>(
  method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
  options?: { skipUnauthorizedHandler?: boolean; headers?: Record<string, string> }
): Promise<T> {
  const headers: Record<string, string> = {
    Accept: 'application/json',
    ...(options?.headers ?? {}),
  };

  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
  }

  if (method !== 'GET' && csrfToken) {
    headers['X-CSRF-Token'] = csrfToken;
  }

  const res = await fetch(path, {
    method,
    headers,
    credentials: 'same-origin',
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });

  if (res.status === 204) {
    return undefined as T;
  }

  const text = await res.text();
  let parsed: unknown = null;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
    }
  }

  if (!res.ok) {
    const env = parsed as ApiErrorEnvelope | null;
    const errorCode = env?.error?.code || 'HTTP_ERROR';
    const isInteractiveAuthError =
      errorCode === 'TOTP_INVALID' ||
      errorCode === 'INVALID_TOTP' ||
      errorCode === 'INVALID_CREDENTIALS' ||
      errorCode === 'AUTH_CHALLENGE_EXPIRED';

    if (res.status === 401 && !options?.skipUnauthorizedHandler && !isInteractiveAuthError && onUnauthorized) {
      onUnauthorized();
    }
    if (env?.error?.message) {
      throw new ApiError(res.status, errorCode, env.error.message);
    }
    throw new ApiError(
      res.status,
      'HTTP_ERROR',
      text && text.length < 240 ? text : `Request failed (${res.status})`
    );
  }

  return parsed as T;
}

export const api = {
  // Public checkout
  getCheckout(invoiceId: string): Promise<CheckoutInvoice> {
    return request<CheckoutInvoice>('GET', `/api/v1/checkout/${encodeURIComponent(invoiceId)}`, undefined, {
      skipUnauthorizedHandler: true,
    });
  },

  payInvoiceWithEcash(invoiceId: string, token: string): Promise<PayInvoiceWithEcashResponse> {
    return request<PayInvoiceWithEcashResponse>(
      'POST',
      `/api/v1/checkout/${encodeURIComponent(invoiceId)}/ecash`,
      { token },
      { skipUnauthorizedHandler: true }
    );
  },

  // Bootstrap & Auth
  getBootstrapStatus(): Promise<BootstrapStatus> {
    return request<BootstrapStatus>('GET', '/api/admin/bootstrap-status', undefined, {
      skipUnauthorizedHandler: true,
    });
  },

  setup(payload: SetupRequest): Promise<AuthSessionResponse> {
    return request<AuthSessionResponse>('POST', '/api/admin/setup', payload, {
      skipUnauthorizedHandler: true,
    });
  },

  login(payload: { email: string; password: string }): Promise<LoginResponse> {
    return request<LoginResponse>('POST', '/api/admin/auth/login', payload, {
      skipUnauthorizedHandler: true,
    });
  },

  login2fa(payload: { challenge_token: string; code: string }): Promise<Login2faResponse> {
    return request<Login2faResponse>('POST', '/api/admin/auth/login/2fa', payload, {
      skipUnauthorizedHandler: true,
    });
  },

  logout(): Promise<void> {
    return request<void>('POST', '/api/admin/auth/logout', {}, { skipUnauthorizedHandler: true });
  },

  me(): Promise<AuthSessionResponse> {
    return request<AuthSessionResponse>('GET', '/api/admin/auth/me', undefined, {
      skipUnauthorizedHandler: true,
    });
  },

  // Account Security / TOTP 2FA
  getTwoFactorStatus(): Promise<TwoFactorStatus> {
    return request<TwoFactorStatus>('GET', '/api/admin/account/2fa');
  },

  setupTwoFactor(): Promise<TwoFactorSetupResponse> {
    return request<TwoFactorSetupResponse>('POST', '/api/admin/account/2fa/setup', {});
  },

  enableTwoFactor(payload: { code: string }): Promise<TwoFactorEnableResponse> {
    return request<TwoFactorEnableResponse>('POST', '/api/admin/account/2fa/enable', payload);
  },

  disableTwoFactor(payload: { password: string; code: string }): Promise<TwoFactorDisableResponse> {
    return request<TwoFactorDisableResponse>('POST', '/api/admin/account/2fa/disable', payload);
  },

  regenerateRecoveryCodes(payload: {
    password: string;
    code: string;
  }): Promise<RegenerateRecoveryCodesResponse> {
    return request<RegenerateRecoveryCodesResponse>(
      'POST',
      '/api/admin/account/2fa/recovery-codes/regenerate',
      payload
    );
  },

  // Stores
  async listStores(): Promise<Store[]> {
    const res = await request<ListResponse<Store>>('GET', '/api/admin/stores');
    return res.items;
  },

  createStore(payload: CreateStoreRequest): Promise<Store> {
    return request<Store>('POST', '/api/admin/stores', payload);
  },

  updateStore(storeId: string, payload: UpdateStoreRequest): Promise<Store> {
    return request<Store>('PATCH', `/api/admin/stores/${encodeURIComponent(storeId)}`, payload);
  },

  deleteStore(storeId: string): Promise<void> {
    return request<void>('DELETE', `/api/admin/stores/${encodeURIComponent(storeId)}`);
  },

  getStoreStats(storeId: string): Promise<StoreStats> {
    return request<StoreStats>('GET', `/api/admin/stores/${encodeURIComponent(storeId)}/stats`);
  },

  // Store members
  async listStoreMembers(storeId: string): Promise<StoreMember[]> {
    const res = await request<ListResponse<StoreMember>>(
      'GET',
      `/api/admin/stores/${encodeURIComponent(storeId)}/members`
    );
    return res.items;
  },

  addStoreMember(storeId: string, payload: { email: string; role: StoreRole }): Promise<StoreMember> {
    return request<StoreMember>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/members`,
      payload
    );
  },

  removeStoreMember(storeId: string, userId: string): Promise<void> {
    return request<void>(
      'DELETE',
      `/api/admin/stores/${encodeURIComponent(storeId)}/members/${encodeURIComponent(userId)}`
    );
  },

  // Invoices (Merchant v1 + Admin invalidate)
  listInvoices(
    storeId: string,
    params?: { status?: InvoiceStatus | ''; order_id?: string; limit?: number; offset?: number }
  ): Promise<PaginatedInvoices> {
    const qs = new URLSearchParams();
    if (params?.status) qs.set('status', params.status);
    if (params?.order_id) qs.set('order_id', params.order_id);
    if (params?.limit !== undefined) qs.set('limit', String(params.limit));
    if (params?.offset !== undefined) qs.set('offset', String(params.offset));
    const query = qs.toString();
    return request<PaginatedInvoices>(
      'GET',
      `/api/v1/stores/${encodeURIComponent(storeId)}/invoices${query ? `?${query}` : ''}`
    );
  },

  getInvoice(storeId: string, invoiceId: string): Promise<Invoice> {
    return request<Invoice>(
      'GET',
      `/api/v1/stores/${encodeURIComponent(storeId)}/invoices/${encodeURIComponent(invoiceId)}`
    );
  },

  createInvoice(storeId: string, payload: CreateInvoiceRequest): Promise<Invoice> {
    return request<Invoice>(
      'POST',
      `/api/v1/stores/${encodeURIComponent(storeId)}/invoices`,
      payload
    );
  },

  invalidateInvoice(storeId: string, invoiceId: string, reason?: string): Promise<Invoice> {
    return request<Invoice>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/invoices/${encodeURIComponent(invoiceId)}/invalidate`,
      reason ? { reason } : {}
    );
  },

  // Wallet (Watch-only)
  getWallet(storeId: string): Promise<WalletSummary> {
    return request<WalletSummary>('GET', `/api/admin/stores/${encodeURIComponent(storeId)}/wallet`);
  },

  updateWallet(
    storeId: string,
    payload: {
      wallet_mode: WalletMode;
      static_address?: string | null;
      low_pool_threshold?: number;
    }
  ): Promise<WalletSummary> {
    return request<WalletSummary>(
      'PUT',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet`,
      payload
    );
  },

  importAddresses(
    storeId: string,
    payload: {
      addresses: string[];
      label?: string;
      skip_seen_check?: boolean;
    }
  ): Promise<AddressImportResult> {
    return request<AddressImportResult>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/addresses`,
      payload
    );
  },

  retireAddress(storeId: string, addressId: string): Promise<void> {
    return request<void>(
      'DELETE',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/addresses/${encodeURIComponent(addressId)}`
    );
  },

  // Hot Wallet & Send/Receive
  createHotWallet(
    storeId: string,
    payload?: { activate?: boolean }
  ): Promise<HotWalletCreateResponse> {
    return request<HotWalletCreateResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/hot/create`,
      payload ?? { activate: true }
    );
  },

  importHotWallet(
    storeId: string,
    payload: { mnemonic: string; activate?: boolean; gap_limit?: number }
  ): Promise<HotWalletImportResponse> {
    return request<HotWalletImportResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/hot/import`,
      payload
    );
  },

  confirmHotWalletBackup(storeId: string): Promise<HotWalletConfirmBackupResponse> {
    return request<HotWalletConfirmBackupResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/hot/confirm-backup`,
      {}
    );
  },

  getWalletBalance(storeId: string): Promise<WalletBalance> {
    return request<WalletBalance>(
      'GET',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/balance`
    );
  },

  getWalletReceive(storeId: string): Promise<WalletReceiveResponse> {
    return request<WalletReceiveResponse>(
      'GET',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/receive`
    );
  },

  generateWalletReceiveAddress(
    storeId: string,
    payload?: { label?: string | null }
  ): Promise<WalletGenerateReceiveResponse> {
    return request<WalletGenerateReceiveResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/receive`,
      payload ?? {}
    );
  },

  async listWalletTransactions(storeId: string): Promise<WalletTransaction[]> {
    const res = await request<ListResponse<WalletTransaction>>(
      'GET',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/transactions`
    );
    return res.items;
  },

  estimateWalletFee(
    storeId: string,
    payload: EstimateFeeRequest
  ): Promise<EstimateFeeResponse> {
    return request<EstimateFeeResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/estimate-fee`,
      payload
    );
  },

  sendWalletCoins(
    storeId: string,
    payload: SendCoinsRequest
  ): Promise<SendCoinsResponse> {
    return request<SendCoinsResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/wallet/send`,
      payload
    );
  },

  // Ecash Wallet & Mint Management
  getEcashOverview(storeId: string): Promise<EcashWalletOverview> {
    return request<EcashWalletOverview>(
      'GET',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash`
    );
  },

  initEcashWallet(storeId: string, payload?: EcashInitRequest): Promise<EcashInitResponse> {
    return request<EcashInitResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/init`,
      payload ?? {}
    );
  },

  addEcashMint(storeId: string, payload: EcashAddMintRequest): Promise<EcashAddMintResponse> {
    return request<EcashAddMintResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/mints`,
      payload
    );
  },

  updateEcashMint(
    storeId: string,
    federationId: string,
    payload: EcashUpdateMintRequest
  ): Promise<EcashMintResponse> {
    return request<EcashMintResponse>(
      'PATCH',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/mints/${encodeURIComponent(federationId)}`,
      payload
    );
  },

  deleteEcashMint(
    storeId: string,
    federationId: string,
    totpCode?: string
  ): Promise<EcashDeleteMintResponse> {
    return request<EcashDeleteMintResponse>(
      'DELETE',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/mints/${encodeURIComponent(federationId)}`,
      undefined,
      totpCode ? { headers: { 'X-TOTP-Code': totpCode } } : undefined
    );
  },

  syncEcashMint(storeId: string, federationId: string): Promise<EcashMintResponse> {
    return request<EcashMintResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/mints/${encodeURIComponent(federationId)}/sync`,
      {}
    );
  },

  receiveEcash(storeId: string, payload: EcashReceiveRequest): Promise<EcashReceiveResponse> {
    return request<EcashReceiveResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/receive`,
      payload
    );
  },

  sendEcash(storeId: string, payload: EcashSendRequest): Promise<EcashSendResponse> {
    return request<EcashSendResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/send`,
      payload
    );
  },

  meltEcash(storeId: string, payload: EcashMeltRequest): Promise<EcashMeltResponse> {
    return request<EcashMeltResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/melt`,
      payload
    );
  },

  createEcashMintQuote(
    storeId: string,
    payload: EcashMintQuoteRequest
  ): Promise<EcashMintQuoteResponse> {
    return request<EcashMintQuoteResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/mint-quote`,
      payload
    );
  },

  claimEcashMintQuote(
    storeId: string,
    payload: EcashMintClaimRequest
  ): Promise<EcashMintClaimResponse> {
    return request<EcashMintClaimResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/mint-claim`,
      payload
    );
  },

  consolidateEcashNotes(
    storeId: string,
    federationId: string
  ): Promise<EcashConsolidateResponse> {
    return request<EcashConsolidateResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/consolidate`,
      { federation_id: federationId }
    );
  },

  migrateEcashNotes(storeId: string, federationId: string): Promise<EcashMigrateResponse> {
    return request<EcashMigrateResponse>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/migrate`,
      { federation_id: federationId }
    );
  },

  async listEcashTransactions(storeId: string): Promise<EcashTransactionResponse[]> {
    const res = await request<EcashTransactionsListResponse>(
      'GET',
      `/api/admin/stores/${encodeURIComponent(storeId)}/ecash/transactions`
    );
    return res.transactions;
  },

  // Node status & settings
  getNodeStatus(): Promise<NodeStatus> {
    return request<NodeStatus>('GET', '/api/admin/node/status');
  },

  getNodeSettings(): Promise<NodeSettings> {
    return request<NodeSettings>('GET', '/api/admin/node/settings');
  },

  updateNodeSettings(payload: {
    mode: NodeMode;
    rpc_url: string;
    cookie_path?: string | null;
    rpc_token?: string | null;
    clear_rpc_token?: boolean;
    network: ScrupleNetwork;
  }): Promise<UpdateNodeSettingsResponse> {
    return request<UpdateNodeSettingsResponse>('PUT', '/api/admin/node/settings', payload);
  },

  // API Keys
  async listApiKeys(storeId: string): Promise<ApiKey[]> {
    const res = await request<ListResponse<ApiKey>>(
      'GET',
      `/api/admin/stores/${encodeURIComponent(storeId)}/api-keys`
    );
    return res.items;
  },

  createApiKey(
    storeId: string,
    payload: { label: string; scopes: string[] }
  ): Promise<CreatedApiKey> {
    return request<CreatedApiKey>(
      'POST',
      `/api/admin/stores/${encodeURIComponent(storeId)}/api-keys`,
      payload
    );
  },

  revokeApiKey(storeId: string, keyId: string): Promise<void> {
    return request<void>(
      'DELETE',
      `/api/admin/stores/${encodeURIComponent(storeId)}/api-keys/${encodeURIComponent(keyId)}`
    );
  },

  // Webhooks
  async listWebhooks(storeId: string): Promise<Webhook[]> {
    const res = await request<ListResponse<Webhook>>(
      'GET',
      `/api/v1/stores/${encodeURIComponent(storeId)}/webhooks`
    );
    return res.items;
  },

  createWebhook(
    storeId: string,
    payload: { url: string; events: string[]; enabled?: boolean }
  ): Promise<Webhook> {
    return request<Webhook>(
      'POST',
      `/api/v1/stores/${encodeURIComponent(storeId)}/webhooks`,
      payload
    );
  },

  updateWebhook(
    storeId: string,
    webhookId: string,
    payload: { url?: string; events?: string[]; enabled?: boolean }
  ): Promise<Webhook> {
    return request<Webhook>(
      'PATCH',
      `/api/v1/stores/${encodeURIComponent(storeId)}/webhooks/${encodeURIComponent(webhookId)}`,
      payload
    );
  },

  deleteWebhook(storeId: string, webhookId: string): Promise<void> {
    return request<void>(
      'DELETE',
      `/api/v1/stores/${encodeURIComponent(storeId)}/webhooks/${encodeURIComponent(webhookId)}`
    );
  },

  rotateWebhookSecret(storeId: string, webhookId: string): Promise<Webhook> {
    return request<Webhook>(
      'POST',
      `/api/v1/stores/${encodeURIComponent(storeId)}/webhooks/${encodeURIComponent(webhookId)}/rotate-secret`,
      {}
    );
  },

  async listWebhookDeliveries(storeId: string, webhookId: string): Promise<WebhookDelivery[]> {
    const res = await request<ListResponse<WebhookDelivery>>(
      'GET',
      `/api/v1/stores/${encodeURIComponent(storeId)}/webhooks/${encodeURIComponent(webhookId)}/deliveries`
    );
    return res.items;
  },

  testWebhook(storeId: string, webhookId: string): Promise<WebhookDelivery> {
    return request<WebhookDelivery>(
      'POST',
      `/api/v1/stores/${encodeURIComponent(storeId)}/webhooks/${encodeURIComponent(webhookId)}/test`,
      {}
    );
  },

  redeliverWebhook(storeId: string, deliveryId: string): Promise<WebhookDelivery> {
    return request<WebhookDelivery>(
      'POST',
      `/api/v1/stores/${encodeURIComponent(storeId)}/webhooks/deliveries/${encodeURIComponent(deliveryId)}/redeliver`,
      {}
    );
  },

  // Users (global admin)
  async listUsers(): Promise<User[]> {
    const res = await request<ListResponse<User>>('GET', '/api/admin/users');
    return res.items;
  },

  createUser(payload: {
    email: string;
    name: string;
    password: string;
    role: GlobalRole;
  }): Promise<User> {
    return request<User>('POST', '/api/admin/users', payload);
  },

  updateUser(
    userId: string,
    payload: {
      name?: string;
      role?: GlobalRole;
      is_active?: boolean;
      password?: string;
    }
  ): Promise<User> {
    return request<User>('PATCH', `/api/admin/users/${encodeURIComponent(userId)}`, payload);
  },

  deleteUser(userId: string): Promise<void> {
    return request<void>('DELETE', `/api/admin/users/${encodeURIComponent(userId)}`);
  },
};
