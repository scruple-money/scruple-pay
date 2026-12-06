export type ScrupleNetwork = 'mainnet' | 'testnet' | 'devnet';
export type NodeMode = 'embedded' | 'external';
export type WalletMode = 'address_pool' | 'static_address';
export type InvoiceStatus = 'new' | 'processing' | 'settled' | 'expired' | 'invalid';
export type GlobalRole = 'admin' | 'user';
export type StoreRole = 'owner' | 'manager' | 'viewer';
export type AddressStatus = 'available' | 'assigned' | 'retired';
export type DeliveryStatus = 'pending' | 'succeeded' | 'failed' | 'dead';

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
  created_at: string;
  updated_at?: string;
}

export interface AuthSessionResponse {
  user: User;
  csrf_token: string;
  store?: Store;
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
  payment_address: string;
  payment_uri: string;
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
  payment_address: string;
  payment_addr_version?: number;
  payment_uri: string;
  checkout_url?: string;
  required_confirmations: number;
  confirmations?: number;
  status: InvoiceStatus;
  status_reason: string | null;
  double_spend_detected: boolean;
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
