export type ScrupleNetwork = 'mainnet' | 'testnet' | 'devnet';
export type NodeMode = 'embedded' | 'external';
export type WalletMode = 'address_pool' | 'static_address' | 'hot_wallet';
export type PaymentMethod = 'ecash' | 'onchain';
export type MeltSpeed = 'batched' | 'immediate';
export type InvoiceStatus = 'new' | 'processing' | 'settled' | 'expired' | 'invalid';
export type GlobalRole = 'admin' | 'user';
export type StoreRole = 'owner' | 'manager' | 'viewer';
export type AddressStatus = 'available' | 'assigned' | 'retired';
export type DeliveryStatus = 'pending' | 'succeeded' | 'failed' | 'dead';

export interface SetupRequest {
  email: string;
  name: string;
  password: string;
  store_name?: string;
  ecash_mint_url?: string;
}

export interface CreateStoreRequest {
  name: string;
  slug?: string;
  brand_color?: string;
  default_expiry_secs?: number;
  required_confirmations?: number;
  underpayment_tolerance_grains?: number;
  logo_url?: string | null;
  default_redirect_url?: string | null;
  default_payment_method?: PaymentMethod;
  ecash_enabled?: boolean;
  onchain_enabled?: boolean;
}

export interface UpdateStoreRequest {
  name?: string;
  slug?: string;
  low_pool_threshold?: number;
  default_expiry_secs?: number;
  required_confirmations?: number;
  underpayment_tolerance_grains?: number;
  brand_color?: string;
  logo_url?: string | null;
  default_redirect_url?: string | null;
  default_payment_method?: PaymentMethod;
  ecash_enabled?: boolean;
  onchain_enabled?: boolean;
}

export interface CreateInvoiceRequest {
  amount_xsl: string;
  order_id?: string;
  description?: string;
  expiry_secs?: number;
  redirect_url?: string;
  payment_methods?: PaymentMethod[];
  default_payment_method?: PaymentMethod;
}

export const ALL_API_SCOPES = [
  { id: 'store:read', label: 'store:read', description: 'Read store metadata, node health, and wallet pool status' },
  { id: 'invoices:read', label: 'invoices:read', description: 'Fetch and list store invoices' },
  { id: 'invoices:write', label: 'invoices:write', description: 'Create new invoices' },
  { id: 'webhooks:manage', label: 'webhooks:manage', description: 'Create, edit, test, redeliver, and inspect webhooks' },
  { id: 'mcp:access', label: 'mcp:access', description: 'Authenticate to the /mcp Streamable HTTP endpoint' },
] as const;

export const ALL_WEBHOOK_EVENTS = [
  { id: 'invoice.created', label: 'invoice.created', description: 'Invoice created' },
  { id: 'invoice.processing', label: 'invoice.processing', description: 'Payment seen in mempool or confirming' },
  { id: 'invoice.settled', label: 'invoice.settled', description: 'Payment reached required confirmations' },
  { id: 'invoice.expired', label: 'invoice.expired', description: 'Invoice expired unpaid' },
  { id: 'invoice.invalid', label: 'invoice.invalid', description: 'Underpaid, late payment, dropped, or marked invalid' },
] as const;

export interface ApiErrorEnvelope {
  error: {
    code: string;
    message: string;
  };
}

export interface ListResponse<T> {
  items: T[];
}

export interface BootstrapStatus {
  needs_setup: boolean;
  network: ScrupleNetwork;
}

export interface User {
  id: string;
  email: string;
  name: string;
  role: GlobalRole;
  is_active: boolean;
  totp_enabled?: boolean;
  created_at: string;
  updated_at?: string;
}

export interface AuthSessionResponse {
  user: User;
  csrf_token: string;
  store?: Store;
  ecash_mnemonic?: string | null;
  ecash_setup_error?: string | null;
}

export interface LoginChallengeResponse {
  requires_2fa: true;
  challenge_token: string;
  expires_in_secs: number;
}

export interface LoginDirectResponse {
  requires_2fa?: false;
  user: User;
  csrf_token: string;
  store?: Store;
}

export type LoginResponse = LoginChallengeResponse | LoginDirectResponse;

export interface Login2faResponse {
  user: User;
  csrf_token: string;
  used_recovery_code: boolean;
  remaining_recovery_codes: number;
}

export interface TwoFactorStatus {
  totp_enabled: boolean;
  totp_enabled_at: string | null;
  remaining_recovery_codes: number;
  has_pending_setup: boolean;
}

export interface TwoFactorSetupResponse {
  secret_base32: string;
  otpauth_uri: string;
  issuer: string;
  account: string;
  digits: number;
  period_secs: number;
}

export interface TwoFactorEnableResponse {
  totp_enabled: boolean;
  recovery_codes: string[];
}

export interface TwoFactorDisableResponse {
  totp_enabled: boolean;
}

export interface RegenerateRecoveryCodesResponse {
  recovery_codes: string[];
}

export interface Store {
  id: string;
  name: string;
  slug: string;
  wallet_mode: WalletMode;
  static_address: string | null;
  static_addr_version: number | null;
  low_pool_threshold: number;
  default_expiry_secs: number;
  required_confirmations: number;
  underpayment_tolerance_grains: number;
  brand_color: string;
  logo_url: string | null;
  default_redirect_url: string | null;
  available_addresses: number;
  low_pool_warning: boolean;
  default_payment_method: PaymentMethod;
  ecash_enabled: boolean;
  onchain_enabled: boolean;
  ecash_mint_count: number;
  ecash_ready: boolean;
  ecash_balance_grains: number;
  ecash_balance_xsl: string;
  created_at: string;
  updated_at: string;
}

export interface StoreMember {
  store_id: string;
  user_id: string;
  email: string;
  name: string;
  role: StoreRole;
  created_at: string;
}

export interface EcashAcceptedMint {
  federation_id: string;
  name: string;
  urls: string[];
  swap_fee_grains: number;
}

export interface CheckoutEcashInfo {
  enabled: boolean;
  accepted_mints: EcashAcceptedMint[];
  amount_grains: number;
  amount_xsl: string;
  memo: string;
  cli_command: string;
  payment_request_uri: string;
}

export interface EcashCheckoutReceipt {
  federation_id: string;
  request_id: string;
  gross_grains: number;
  gross_xsl: string;
  fee_grains: number;
  net_grains: number;
  net_xsl: string;
  settled_at: string;
}

export interface PayInvoiceWithEcashResponse {
  invoice: CheckoutInvoice;
  receipt: EcashCheckoutReceipt;
}

export interface CheckoutPayment {
  txid: string;
  out_index?: number;
  amount_grains: number;
  amount_xsl: string;
  confirmations: number;
  block_height?: number | null;
  double_spend_detected: boolean;
  first_seen_at?: string;
  confirmed_at?: string | null;
  payment_method?: PaymentMethod;
  federation_id?: string | null;
  fee_grains?: number | null;
}

export interface CheckoutInvoice {
  id: string;
  store_name: string;
  brand_color: string;
  logo_url: string | null;
  order_id: string | null;
  description: string | null;
  amount_grains: number;
  amount_xsl: string;
  received_grains: number;
  received_xsl: string;
  confirmed_grains: number;
  confirmed_xsl: string;
  remaining_grains: number;
  remaining_xsl: string;
  payment_address: string | null;
  payment_uri: string | null;
  network: ScrupleNetwork | string;
  status: InvoiceStatus;
  status_reason: string | null;
  confirmations: number;
  required_confirmations: number;
  double_spend_detected: boolean;
  overpaid: boolean;
  redirect_url: string | null;
  expires_at: string;
  server_time: string;
  paid_at: string | null;
  settled_at: string | null;
  default_payment_method: PaymentMethod;
  ecash_enabled: boolean;
  onchain_enabled: boolean;
  paid_method: PaymentMethod | null;
  ecash: CheckoutEcashInfo | null;
  payments: CheckoutPayment[];
}

export interface Invoice {
  id: string;
  store_id: string;
  order_id: string | null;
  description: string | null;
  amount_grains: number;
  amount_xsl: string;
  received_grains: number;
  received_xsl: string;
  confirmed_grains: number;
  confirmed_xsl: string;
  payment_address: string | null;
  payment_addr_version?: number | null;
  payment_uri: string | null;
  checkout_url?: string;
  required_confirmations: number;
  confirmations?: number;
  status: InvoiceStatus;
  status_reason: string | null;
  double_spend_detected: boolean;
  default_payment_method: PaymentMethod;
  ecash_enabled: boolean;
  onchain_enabled: boolean;
  paid_method: PaymentMethod | null;
  ecash: CheckoutEcashInfo | null;
  metadata?: Record<string, unknown>;
  redirect_url: string | null;
  expires_at: string;
  paid_at: string | null;
  settled_at: string | null;
  created_at: string;
  updated_at?: string;
  payments?: CheckoutPayment[];
}

export interface PaginatedInvoices {
  items: Invoice[];
  total: number;
  limit: number;
  offset: number;
}

export interface StoreAddress {
  id: string;
  address: string;
  addr_hash: string;
  addr_version: number;
  label: string | null;
  status: AddressStatus;
  assigned_invoice_id: string | null;
  created_at: string;
}

export interface WalletSummary {
  wallet_mode: WalletMode;
  static_address: string | null;
  static_addr_version: number | null;
  low_pool_threshold: number;
  low_pool_warning: boolean;
  counts: {
    available: number;
    assigned: number;
    retired: number;
  };
  addresses: StoreAddress[];
  hot_wallet_initialized: boolean;
  hot_wallet_backed_up: boolean;
  hot_wallet_next_receive_index: number | null;
  hot_wallet_next_change_index: number | null;
  hot_wallet_address_count: number;
}

export interface HotWalletCreateResponse {
  mnemonic: string;
  first_address: string;
  addr_hash: string;
  wallet_mode: WalletMode;
  mnemonic_backed_up: boolean;
}

export interface HotWalletImportResponse {
  first_address: string;
  discovered_receive_count: number;
  discovered_change_count: number;
  wallet_mode: WalletMode;
  mnemonic_backed_up: boolean;
}

export interface HotWalletConfirmBackupResponse {
  mnemonic_backed_up: boolean;
}

export interface WalletBalance {
  wallet_mode: WalletMode;
  can_send: boolean;
  confirmed_spendable_grains: number;
  confirmed_spendable_xsl: string;
  immature_grains: number;
  immature_xsl: string;
  unconfirmed_incoming_grains: number;
  unconfirmed_incoming_xsl: string;
  pending_outgoing_grains: number;
  pending_outgoing_xsl: string;
  total_grains: number;
  total_xsl: string;
  utxo_count: number;
  spendable_utxo_count: number;
  recommended_fee_per_byte: number;
}

export interface WalletReceiveAddress {
  id: string;
  hd_index: number | null;
  address: string;
  addr_hash: string;
  label: string | null;
  assigned_invoice_id: string | null;
  created_at: string;
}

export interface WalletReceiveResponse {
  wallet_mode: WalletMode;
  current_address: string | null;
  current_addr_hash: string | null;
  payment_uri: string | null;
  can_generate: boolean;
  addresses: WalletReceiveAddress[];
}

export interface WalletGenerateReceiveResponse {
  id: string;
  hd_index: number;
  address: string;
  addr_hash: string;
  label: string | null;
  payment_uri: string;
  created_at: string;
}

export interface WalletTransaction {
  txid: string;
  direction: string;
  amount_grains: number;
  amount_xsl: string;
  fee_grains: number;
  fee_xsl: string;
  block_height: number | null;
  timestamp: number | null;
  confirmations: number;
  coinbase: boolean;
  status: string;
  recipient_address: string | null;
  note: string | null;
}

export interface EstimateFeeRequest {
  recipient_address: string;
  amount_xsl?: string;
  amount_grains?: number;
  fee_rate_grains_per_byte?: number;
}

export interface EstimateFeeResponse {
  tx_bytes: number;
  fee_grains: number;
  fee_xsl: string;
  fee_rate_grains_per_byte: number;
  input_count: number;
  has_change: boolean;
  change_grains: number;
  change_xsl: string;
  max_sendable_grains: number;
  max_sendable_xsl: string;
}

export interface SendCoinsRequest {
  recipient_address: string;
  amount_xsl?: string;
  amount_grains?: number;
  fee_rate_grains_per_byte?: number;
  fast_fluff?: boolean;
  note?: string;
  totp_code: string;
}

export interface SendCoinsResponse {
  txid: string;
  recipient_address: string;
  amount_grains: number;
  amount_xsl: string;
  fee_grains: number;
  fee_xsl: string;
  change_grains: number;
  change_xsl: string;
  tx_bytes: number;
  fast_fluff: boolean;
}

export interface AddressImportInvalid {
  address: string;
  reason: string;
}

export interface AddressImportResult {
  imported: number;
  skipped_duplicate: number;
  skipped_used_on_chain: number;
  invalid: AddressImportInvalid[];
}

export interface NodeStatus {
  connected: boolean;
  synced: boolean;
  network: string;
  height: number;
  header_height: number;
  tip_hash: string;
  mempool_len: number;
  mempool_bytes: number;
  utxo_count: number;
  connected_peers: number;
  txindex: boolean;
  dust_floor: number;
  block_reward: number;
  coinbase_maturity: number;
  dsproof_count: number;
  clock_skew_warnings: number;
  pruned_below_height: number;
  last_error: string | null;
}

export interface NodeSettings {
  mode: NodeMode;
  rpc_url: string;
  cookie_path: string | null;
  network: ScrupleNetwork;
  has_manual_token: boolean;
  updated_at: string;
}

export interface UpdateNodeSettingsResponse {
  settings: NodeSettings;
  status: NodeStatus;
}

export interface ApiKey {
  id: string;
  store_id: string;
  label: string;
  key_prefix: string;
  scopes: string[];
  last_used_at: string | null;
  revoked_at: string | null;
  created_at: string;
}

export interface CreatedApiKey extends ApiKey {
  token: string;
}

export interface Webhook {
  id: string;
  store_id: string;
  url: string;
  events: string[];
  enabled: boolean;
  secret?: string;
  created_at: string;
  updated_at: string;
}

export interface WebhookDelivery {
  id: string;
  webhook_id: string;
  store_id?: string;
  invoice_id: string | null;
  event_type: string;
  attempt: number;
  max_attempts: number;
  status: DeliveryStatus;
  http_status: number | null;
  response_body_snippet: string | null;
  error_message: string | null;
  next_retry_at: string | null;
  created_at: string;
  completed_at: string | null;
}

export interface StoreStats {
  store_id: string;
  total_settled_grains: number;
  total_settled_xsl: string;
  ecash_balance_grains: number;
  ecash_balance_xsl: string;
  ecash_mint_count: number;
  ecash_ready: boolean;
  settled_ecash_grains: number;
  settled_ecash_xsl: string;
  settled_onchain_grains: number;
  settled_onchain_xsl: string;
  settled_ecash_count: number;
  settled_onchain_count: number;
  counts: {
    new: number;
    processing: number;
    settled: number;
    expired: number;
    invalid: number;
    total: number;
  };
  pool: {
    wallet_mode: WalletMode;
    available_addresses: number;
    assigned_addresses: number;
    retired_addresses: number;
    low_pool_threshold: number;
    low_pool_warning: boolean;
  };
  webhooks: {
    total: number;
    enabled: number;
    failed_deliveries_24h: number;
    dead_deliveries_24h: number;
  };
  recent_invoices: Invoice[];
}

// Admin Ecash Wallet Types
export interface EcashMintSummary {
  federation_id: string;
  name: string;
  urls: string[];
  enabled: boolean;
  is_primary: boolean;
  network: string;
  status: string;
  balance_grains: number;
  balance_xsl: string;
  unspent_note_count: number;
  max_single_send_grains: number;
  max_single_send_xsl: string;
  swap_fee_grains: number;
  min_melt_fee_reserve_grains: number;
  soft_balance_cap_grains: number;
  retired_tree_grains: number;
  reserves_healthy: boolean | null;
  last_synced_at: string | null;
  last_error: string | null;
}

export interface EcashWalletOverview {
  initialized: boolean;
  ecash_enabled: boolean;
  default_payment_method: PaymentMethod;
  default_mint_url: string | null;
  default_mint_urls?: string[];
  total_balance_grains: number;
  total_balance_xsl: string;
  total_unspent_notes: number;
  mints: EcashMintSummary[];
  notes_needing_consolidation: number;
  retired_tree_warning: boolean;
  can_spend: boolean;
  totp_enabled: boolean;
}

export interface EcashInitRequest {
  mnemonic?: string;
  totp_code?: string;
}

export interface EcashInitResponse {
  initialized: boolean;
  mnemonic?: string;
}

export interface EcashAddMintRequest {
  urls: string[];
  name?: string;
  soft_balance_cap_grains?: number;
  make_primary?: boolean;
  totp_code?: string;
}

export interface EcashAddMintResponse {
  mint: EcashMintSummary;
  mnemonic?: string;
}

export interface EcashUpdateMintRequest {
  name?: string;
  enabled?: boolean;
  is_primary?: boolean;
  soft_balance_cap_grains?: number;
  totp_code?: string;
}

export interface EcashMintResponse {
  mint: EcashMintSummary;
}

export interface EcashDeleteMintResponse {
  deleted: boolean;
}

export interface EcashReceiveRequest {
  token: string;
}

export interface EcashReceiveResponse {
  federation_id: string;
  gross_grains: number;
  gross_xsl: string;
  fee_grains: number;
  net_grains: number;
  net_xsl: string;
  transaction_id: string;
}

export interface EcashSendRequest {
  federation_id: string;
  amount_grains: number;
  memo?: string;
  totp_code: string;
}

export interface EcashSendResponse {
  token: string;
  federation_id: string;
  amount_grains: number;
  amount_xsl: string;
  fee_grains: number;
  change_grains: number;
  transaction_id: string;
}

export interface EcashMeltRequest {
  federation_id: string;
  address: string;
  amount_grains: number;
  speed?: MeltSpeed;
  totp_code: string;
}

export interface EcashMeltResponse {
  quote_id: string;
  status: string;
  federation_id: string;
  amount_grains: number;
  amount_xsl: string;
  fee_reserve_grains: number;
  l1_txid: string | null;
  transaction_id: string;
}

export interface EcashMintQuoteRequest {
  federation_id: string;
  amount_grains: number;
}

export interface EcashMintQuoteResponse {
  quote_id: string;
  address: string;
  amount_grains: number;
  amount_xsl: string;
  state: string;
  required_confirmations: number;
  expiry_unix: number;
}

export interface EcashMintClaimRequest {
  federation_id: string;
  quote_id: string;
}

export interface EcashMintClaimResponse {
  federation_id: string;
  quote_id: string;
  state: string;
  minted_grains: number;
  minted_xsl: string;
  transaction_id: string | null;
}

export interface EcashConsolidateResponse {
  federation_id: string;
  inputs_merged: number;
  fee_grains: number;
  output_grains: number;
  output_xsl: string;
  transaction_id: string;
}

export interface EcashMigrateResponse {
  federation_id: string;
  migrated_notes: number;
  migrated_grains: number;
  migrated_xsl: string;
  transaction_id: string | null;
}

export interface EcashTransactionResponse {
  id: string;
  store_id: string;
  invoice_id: string | null;
  federation_id: string;
  kind: string;
  gross_grains: number;
  gross_xsl: string;
  fee_grains: number;
  net_grains: number;
  net_xsl: string;
  status: string;
  request_id: string | null;
  quote_id: string | null;
  l1_txid: string | null;
  memo: string | null;
  destination: string | null;
  created_at: string;
  updated_at: string;
}

export interface EcashTransactionsListResponse {
  transactions: EcashTransactionResponse[];
}
