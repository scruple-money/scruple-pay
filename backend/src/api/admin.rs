use std::collections::HashSet;
use std::fmt;
use std::net::IpAddr;
use std::path::PathBuf;

use axum::extract::{Path, State};
use axum::http::header::{CACHE_CONTROL, PRAGMA, USER_AGENT};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Json;
use chrono::{Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::extractors::{require_store_access, AdminSession, GlobalAdmin, StoreRole};
use crate::api::AppState;
use crate::auth::crypto::{
    decrypt_secret, encrypt_secret, generate_api_key, generate_hex_token, hash_password,
    sha256_hex, validate_http_url, verify_password,
};
use crate::auth::rate_limit::ClientIp;
use crate::auth::scopes::validate_scopes;
use crate::auth::session::{
    attach_cookie, build_clear_session_cookie, build_session_cookie, SESSION_TTL_SECS,
};
use crate::auth::totp::{
    build_otpauth_uri, generate_recovery_codes, generate_totp_secret, hash_recovery_code,
    normalize_totp_code, verify_totp_now, TOTP_DIGITS, TOTP_ISSUER, TOTP_PERIOD_SECS,
};
use crate::core::dto::{
    ApiKeyCreatedResponse, ApiKeyResponse, EcashAddMintResponse, EcashConsolidateResponse,
    EcashDeleteMintResponse, EcashInitResponse, EcashMeltResponse, EcashMigrateResponse,
    EcashMintClaimResponse, EcashMintQuoteResponse, EcashMintResponse, EcashReceiveResponse,
    EcashSendResponse, EcashTransactionsListResponse, EcashWalletOverview,
    GeneratedReceiveAddressResponse, HotWalletCreateResponse, HotWalletImportResponse,
    InvoiceCountsDto, InvoiceResponse, NodeSettingsResponse, PoolHealthDto, StoreResponse,
    StoreStatsResponse, TotpEnableResponse, TotpSetupResponse, TotpStatusResponse, UserResponse,
    WalletBalanceResponse, WalletFeeEstimateResponse, WalletReceiveResponse, WalletResponse,
    WalletSendResponse, WalletTransactionsResponse, WebhookHealthDto,
};
use crate::core::ecash as core_ecash;
use crate::core::invoice::{hydrate_invoice_responses, invalidate_invoice};
use crate::core::wallet::{self, SendHotWalletParams};
use crate::db::repo::{self, CreateStoreParams, NewPoolAddress, UpdateStoreParams};
use crate::ecash::{validate_mint_url, EcashMeltSpeed};
use crate::error::{AppError, AppResult};
use crate::scruple::address::parse_and_validate_address;
use crate::types::{
    format_grains_as_xsl, NodeConnectionConfig, NodeMode, NodeStatus, PaymentMethod,
    ScrupleNetwork, WalletMode,
};
use zeroize::Zeroizing;

const MIN_PASSWORD_LEN: usize = 12;
const AUTH_CHALLENGE_TTL_SECS: i64 = 300;
const AUTH_CHALLENGE_MAX_ATTEMPTS: i64 = 5;

fn no_store_headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store, private"));
    headers.insert(PRAGMA, HeaderValue::from_static("no-cache"));
    headers
}

fn resolve_store_payment_methods(
    ecash_enabled: bool,
    onchain_enabled: bool,
    requested_default: Option<PaymentMethod>,
    existing_default: Option<&str>,
) -> AppResult<Option<String>> {
    if !ecash_enabled && !onchain_enabled {
        return Err(AppError::bad_request(
            "INVALID_PAYMENT_METHODS",
            "At least one payment method (ecash or onchain) must remain enabled",
        ));
    }
    match requested_default {
        Some(PaymentMethod::Ecash) if !ecash_enabled => Err(AppError::bad_request(
            "INVALID_PAYMENT_METHODS",
            "default_payment_method cannot be 'ecash' when ecash is disabled",
        )),
        Some(PaymentMethod::Onchain) if !onchain_enabled => Err(AppError::bad_request(
            "INVALID_PAYMENT_METHODS",
            "default_payment_method cannot be 'onchain' when onchain is disabled",
        )),
        Some(m) => Ok(Some(m.as_str().to_string())),
        None => match existing_default {
            Some("ecash") if !ecash_enabled => Ok(Some("onchain".to_string())),
            Some("onchain") if !onchain_enabled => Ok(Some("ecash".to_string())),
            Some(_) => Ok(None),
            None => Ok(Some(if ecash_enabled {
                PaymentMethod::Ecash.as_str().to_string()
            } else {
                PaymentMethod::Onchain.as_str().to_string()
            })),
        },
    }
}

fn validate_email(email: &str) -> AppResult<String> {
    let trimmed = email.trim().to_ascii_lowercase();
    let parts: Vec<&str> = trimmed.split('@').collect();
    if parts.len() != 2 || parts[0].is_empty() || !parts[1].contains('.') || trimmed.len() > 254 {
        return Err(AppError::bad_request(
            "INVALID_EMAIL",
            "Please provide a valid email address",
        ));
    }
    Ok(trimmed)
}

fn validate_password(password: &str) -> AppResult<()> {
    if password.len() < MIN_PASSWORD_LEN {
        return Err(AppError::bad_request(
            "PASSWORD_TOO_SHORT",
            format!("Password must be at least {MIN_PASSWORD_LEN} characters long"),
        ));
    }
    if password.len() > 256 {
        return Err(AppError::bad_request(
            "PASSWORD_TOO_LONG",
            "Password must be at most 256 characters long",
        ));
    }
    Ok(())
}

fn slugify(input: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.len() < 2 {
        format!("store-{}", generate_hex_token(4))
    } else {
        trimmed.chars().take(64).collect()
    }
}

fn validate_slug(raw: &str) -> AppResult<String> {
    let s = raw.trim().to_ascii_lowercase();
    if s.len() < 2 || s.len() > 64 {
        return Err(AppError::bad_request(
            "INVALID_SLUG",
            "Store slug must be between 2 and 64 characters",
        ));
    }
    if !s
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || s.starts_with('-')
        || s.ends_with('-')
    {
        return Err(AppError::bad_request(
            "INVALID_SLUG",
            "Store slug may only contain lowercase letters, numbers, and hyphens",
        ));
    }
    Ok(s)
}

fn validate_brand_color(color: &str) -> AppResult<String> {
    let trimmed = color.trim();
    let valid = trimmed.starts_with('#')
        && (trimmed.len() == 4 || trimmed.len() == 7)
        && trimmed[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if !valid {
        return Err(AppError::bad_request(
            "INVALID_BRAND_COLOR",
            "brand_color must be a valid hex color such as #0f766e",
        ));
    }
    Ok(trimmed.to_string())
}

// ============================================================================
// Bootstrap & Auth
// ============================================================================

pub async fn bootstrap_status(State(state): State<AppState>) -> AppResult<Json<Value>> {
    let user_count = repo::count_users(&state.db).await?;
    let network = state.scruple.current_network().await;
    Ok(Json(json!({
        "needs_setup": user_count == 0,
        "network": network.as_str()
    })))
}

#[derive(Debug, Deserialize)]
pub struct SetupRequest {
    pub email: String,
    pub name: String,
    pub password: String,
    pub store_name: Option<String>,
    pub ecash_mint_url: Option<String>,
}

pub async fn initial_setup(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<SetupRequest>,
) -> AppResult<impl IntoResponse> {
    state.rate_limiters.auth.check(ip)?;

    if repo::count_users(&state.db).await? > 0 {
        return Err(AppError::forbidden(
            "ALREADY_INITIALIZED",
            "Initial setup has already been completed",
        ));
    }

    let email = validate_email(&req.email)?;
    let name = req.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(AppError::bad_request(
            "INVALID_NAME",
            "Name must be between 1 and 120 characters",
        ));
    }
    validate_password(&req.password)?;

    let network = state.scruple.current_network().await;
    let setup_mint_urls: Vec<String> = match req.ecash_mint_url.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let mut urls = Vec::new();
            for part in raw.split([',', '\n', '\r']) {
                let t = part.trim();
                if !t.is_empty() {
                    let valid = validate_mint_url(t, network, state.config.allow_local_mints)
                        .map_err(|msg| AppError::bad_request("INVALID_MINT_URL", msg))?;
                    urls.push(valid);
                }
            }
            urls
        }
        _ => Vec::new(),
    };

    let pw_hash = hash_password(&req.password).map_err(AppError::Internal)?;
    let store_name = req
        .store_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Default Store")
        .to_string();
    let slug = slugify(&store_name);
    let (user, store) = repo::bootstrap_initial_admin_and_store(
        &state.db,
        &email,
        name,
        &pw_hash,
        CreateStoreParams {
            name: store_name,
            slug,
            brand_color: "#0f766e".to_string(),
            default_expiry_secs: 900,
            required_confirmations: 0,
            underpayment_tolerance_grains: 0,
            logo_url: None,
            default_redirect_url: None,
            default_payment_method: PaymentMethod::Ecash.as_str().to_string(),
            ecash_enabled: true,
            onchain_enabled: true,
        },
    )
    .await?;

    let ip_str = ip.to_string();
    let mut ecash_mnemonic: Option<String> = None;
    let mut ecash_setup_error: Option<String> = None;
    if !setup_mint_urls.is_empty() {
        match core_ecash::add_store_ecash_mint(
            &state.db,
            state.ecash.as_ref(),
            network,
            state.config.allow_local_mints,
            &store.id,
            Some(&user.id),
            &setup_mint_urls,
            None,
            None,
            true,
            Some(&ip_str),
        )
        .await
        {
            Ok(added) => {
                ecash_mnemonic = added.mnemonic;
            }
            Err(err) => {
                let err_msg = err.to_string();
                tracing::warn!(
                    store_id = %store.id,
                    error = %err_msg,
                    "initial setup mint join failed; admin can retry from Wallet -> Ecash"
                );
                ecash_setup_error = Some(err_msg);
            }
        }
    }

    let raw_token = generate_hex_token(32);
    let token_hash = sha256_hex(&raw_token);
    let csrf_token = generate_hex_token(32);
    let expires_at = repo::format_rfc3339(Utc::now() + Duration::seconds(SESSION_TTL_SECS));
    let ua = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());

    repo::create_session(
        &state.db,
        &token_hash,
        &user.id,
        &csrf_token,
        &expires_at,
        Some(&ip_str),
        ua,
    )
    .await?;

    let _ = repo::insert_audit_log(
        &state.db,
        Some(&user.id),
        Some(&store.id),
        "bootstrap.setup",
        "{}",
        Some(&ip_str),
    )
    .await;

    let counts = repo::get_address_pool_counts(&state.db, &store.id).await?;
    let ecash_summary =
        core_ecash::load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &store.id)
            .await?;
    let mut resp_headers = no_store_headers();
    attach_cookie(
        &mut resp_headers,
        build_session_cookie(&raw_token, state.config.secure_cookies),
    );

    let mut payload = json!({
        "user": UserResponse::from(user),
        "store": StoreResponse::from_row(store, &counts, &ecash_summary),
        "csrf_token": csrf_token
    });
    if let Some(m) = ecash_mnemonic {
        payload["ecash_mnemonic"] = json!(m);
    }
    if let Some(err_msg) = ecash_setup_error {
        payload["ecash_setup_error"] = json!(err_msg);
    }

    Ok((StatusCode::CREATED, resp_headers, Json(payload)))
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

pub async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> AppResult<impl IntoResponse> {
    state.rate_limiters.auth.check(ip)?;

    let user = repo::get_user_by_email(&state.db, &req.email)
        .await?
        .ok_or_else(|| {
            AppError::unauthorized("INVALID_CREDENTIALS", "Invalid email or password")
        })?;

    if user.is_active == 0 || !verify_password(&req.password, &user.password_hash) {
        return Err(AppError::unauthorized(
            "INVALID_CREDENTIALS",
            "Invalid email or password",
        ));
    }

    let ua = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());
    let ip_str = ip.to_string();

    if user.totp_enabled != 0 {
        let challenge_token = generate_hex_token(32);
        let token_hash = sha256_hex(&challenge_token);
        let expires_at =
            repo::format_rfc3339(Utc::now() + Duration::seconds(AUTH_CHALLENGE_TTL_SECS));

        repo::create_auth_challenge(
            &state.db,
            &token_hash,
            &user.id,
            &expires_at,
            Some(&ip_str),
            ua,
        )
        .await?;

        return Ok((
            StatusCode::OK,
            HeaderMap::new(),
            Json(json!({
                "requires_2fa": true,
                "challenge_token": challenge_token,
                "expires_in_secs": AUTH_CHALLENGE_TTL_SECS
            })),
        ));
    }

    let raw_token = generate_hex_token(32);
    let token_hash = sha256_hex(&raw_token);
    let csrf_token = generate_hex_token(32);
    let expires_at = repo::format_rfc3339(Utc::now() + Duration::seconds(SESSION_TTL_SECS));

    repo::create_session(
        &state.db,
        &token_hash,
        &user.id,
        &csrf_token,
        &expires_at,
        Some(&ip_str),
        ua,
    )
    .await?;

    let mut resp_headers = HeaderMap::new();
    attach_cookie(
        &mut resp_headers,
        build_session_cookie(&raw_token, state.config.secure_cookies),
    );

    Ok((
        StatusCode::OK,
        resp_headers,
        Json(json!({
            "requires_2fa": false,
            "user": UserResponse::from(user),
            "csrf_token": csrf_token
        })),
    ))
}

#[derive(Debug, Deserialize)]
pub struct Login2faRequest {
    #[serde(default)]
    pub challenge_token: String,
    #[serde(default)]
    pub code: String,
}

pub async fn login_2fa(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<Login2faRequest>,
) -> AppResult<impl IntoResponse> {
    state.rate_limiters.auth.check(ip)?;

    let challenge_raw = req.challenge_token.trim();
    if challenge_raw.is_empty() {
        return Err(AppError::unauthorized(
            "AUTH_CHALLENGE_EXPIRED",
            "Missing or expired 2FA login challenge",
        ));
    }

    let challenge_hash = sha256_hex(challenge_raw);
    let challenge = repo::get_auth_challenge(&state.db, &challenge_hash)
        .await?
        .ok_or_else(|| {
            AppError::unauthorized(
                "AUTH_CHALLENGE_EXPIRED",
                "2FA login challenge is invalid or expired",
            )
        })?;

    let expired = repo::parse_rfc3339(&challenge.expires_at)
        .map(|exp| Utc::now() >= exp)
        .unwrap_or(true);
    if challenge.consumed_at.is_some()
        || expired
        || challenge.attempts >= AUTH_CHALLENGE_MAX_ATTEMPTS
    {
        return Err(AppError::unauthorized(
            "AUTH_CHALLENGE_EXPIRED",
            "2FA login challenge is expired or has exceeded maximum attempts",
        ));
    }

    let code_trimmed = req.code.trim();
    if code_trimmed.is_empty() {
        return Err(AppError::bad_request(
            "TOTP_REQUIRED",
            "An authenticator or recovery code is required",
        ));
    }

    let user = repo::get_user_by_id(&state.db, &challenge.user_id)
        .await?
        .filter(|u| u.is_active != 0 && u.totp_enabled != 0)
        .ok_or_else(|| {
            AppError::unauthorized(
                "AUTH_CHALLENGE_EXPIRED",
                "2FA login challenge is no longer valid",
            )
        })?;

    // Atomically reserve one of the 5 allowed attempt slots BEFORE verifying TOTP or
    // consuming a single-use recovery code (eliminates TOCTOU races on `attempts < 5`).
    let attempt_reserved =
        repo::reserve_auth_challenge_attempt_atomic(&state.db, &challenge_hash).await?;
    if !attempt_reserved {
        return Err(AppError::unauthorized(
            "AUTH_CHALLENGE_EXPIRED",
            "2FA login challenge is expired or has exceeded maximum attempts",
        ));
    }

    let used_recovery_code = if let Some(digits) = normalize_totp_code(code_trimmed) {
        let enc_secret = user.totp_secret_enc.as_deref().ok_or_else(|| {
            AppError::Internal(anyhow::anyhow!("totp_enabled user missing secret"))
        })?;
        let secret = Zeroizing::new(
            decrypt_secret(&state.config.master_key, enc_secret).map_err(AppError::Internal)?,
        );
        let matched = verify_totp_now(&secret, &digits);
        let ok = match matched {
            Some(step) => repo::claim_totp_step_atomic(&state.db, &user.id, step).await?,
            None => false,
        };
        if !ok {
            return Err(AppError::unauthorized(
                "TOTP_INVALID",
                "Invalid or already used authenticator code",
            ));
        }
        false
    } else {
        let recovery_hash = hash_recovery_code(&user.id, code_trimmed);
        let consumed =
            repo::consume_recovery_code_atomic(&state.db, &user.id, &recovery_hash).await?;
        if !consumed {
            return Err(AppError::unauthorized(
                "TOTP_INVALID",
                "Invalid authenticator or recovery code",
            ));
        }
        true
    };

    let challenge_consumed =
        repo::consume_auth_challenge_atomic(&state.db, &challenge_hash).await?;
    if !challenge_consumed {
        return Err(AppError::unauthorized(
            "AUTH_CHALLENGE_EXPIRED",
            "2FA login challenge was already used or expired",
        ));
    }

    let raw_token = generate_hex_token(32);
    let token_hash = sha256_hex(&raw_token);
    let csrf_token = generate_hex_token(32);
    let expires_at = repo::format_rfc3339(Utc::now() + Duration::seconds(SESSION_TTL_SECS));
    let ua = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());
    let ip_str = ip.to_string();

    repo::create_session(
        &state.db,
        &token_hash,
        &user.id,
        &csrf_token,
        &expires_at,
        Some(&ip_str),
        ua,
    )
    .await?;

    let remaining_recovery_codes =
        repo::count_remaining_recovery_codes(&state.db, &user.id).await?;

    let _ = repo::insert_audit_log(
        &state.db,
        Some(&user.id),
        None,
        "auth.login_2fa",
        &json!({ "used_recovery_code": used_recovery_code }).to_string(),
        Some(&ip_str),
    )
    .await;

    let mut resp_headers = HeaderMap::new();
    attach_cookie(
        &mut resp_headers,
        build_session_cookie(&raw_token, state.config.secure_cookies),
    );

    Ok((
        StatusCode::OK,
        resp_headers,
        Json(json!({
            "user": UserResponse::from(user),
            "csrf_token": csrf_token,
            "used_recovery_code": used_recovery_code,
            "remaining_recovery_codes": remaining_recovery_codes
        })),
    ))
}

pub async fn logout(
    State(state): State<AppState>,
    session: AdminSession,
) -> AppResult<impl IntoResponse> {
    repo::delete_session(&state.db, &session.session.token_hash).await?;
    let mut resp_headers = HeaderMap::new();
    attach_cookie(
        &mut resp_headers,
        build_clear_session_cookie(state.config.secure_cookies),
    );
    Ok((StatusCode::OK, resp_headers, Json(json!({ "ok": true }))))
}

pub async fn auth_me(
    State(state): State<AppState>,
    session: AdminSession,
) -> AppResult<Json<Value>> {
    let is_admin = session.is_global_admin();
    let stores_rows = repo::list_stores_for_user(&state.db, &session.user.id, is_admin).await?;
    let network = state.scruple.current_network().await;
    let mut stores = Vec::with_capacity(stores_rows.len());
    for s in stores_rows {
        let counts = repo::get_address_pool_counts(&state.db, &s.id).await?;
        let ecash_summary =
            core_ecash::load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &s.id)
                .await?;
        stores.push(StoreResponse::from_row(s, &counts, &ecash_summary));
    }
    let recovery_codes_remaining =
        repo::count_remaining_recovery_codes(&state.db, &session.user.id).await?;

    Ok(Json(json!({
        "user": UserResponse::from(session.user),
        "csrf_token": session.session.csrf_token,
        "stores": stores,
        "recovery_codes_remaining": recovery_codes_remaining
    })))
}

// ============================================================================
// Account Security: TOTP 2FA Management (Architecture Section 11.3)
// ============================================================================

pub async fn get_account_2fa(
    State(state): State<AppState>,
    session: AdminSession,
) -> AppResult<Json<TotpStatusResponse>> {
    let user = repo::get_user_by_id(&state.db, &session.user.id)
        .await?
        .ok_or_else(|| AppError::unauthorized("UNAUTHORIZED", "User not found"))?;
    let remaining_recovery_codes =
        repo::count_remaining_recovery_codes(&state.db, &user.id).await?;

    Ok(Json(TotpStatusResponse {
        totp_enabled: user.totp_enabled != 0,
        totp_enabled_at: user.totp_enabled_at,
        remaining_recovery_codes,
        has_pending_setup: user.totp_pending_secret_enc.is_some(),
    }))
}

pub async fn setup_account_2fa(
    State(state): State<AppState>,
    session: AdminSession,
) -> AppResult<Json<TotpSetupResponse>> {
    let user = repo::get_user_by_id(&state.db, &session.user.id)
        .await?
        .ok_or_else(|| AppError::unauthorized("UNAUTHORIZED", "User not found"))?;
    if user.totp_enabled != 0 {
        return Err(AppError::conflict(
            "TOTP_ALREADY_ENABLED",
            "Two-factor authentication is already enabled on this account",
        ));
    }

    let secret = generate_totp_secret();
    let enc = encrypt_secret(&state.config.master_key, &secret).map_err(AppError::Internal)?;
    repo::set_user_totp_pending_secret(&state.db, &user.id, &enc).await?;

    let otpauth_uri = build_otpauth_uri(&user.email, &secret);

    Ok(Json(TotpSetupResponse {
        secret_base32: secret.to_string(),
        otpauth_uri,
        issuer: TOTP_ISSUER.to_string(),
        account: user.email,
        digits: TOTP_DIGITS,
        period_secs: TOTP_PERIOD_SECS,
    }))
}

#[derive(Debug, Deserialize)]
pub struct Enable2faRequest {
    #[serde(default)]
    pub code: String,
}

pub async fn enable_account_2fa(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Json(req): Json<Enable2faRequest>,
) -> AppResult<Json<TotpEnableResponse>> {
    state.rate_limiters.totp.check(ip)?;
    let user = repo::get_user_by_id(&state.db, &session.user.id)
        .await?
        .ok_or_else(|| AppError::unauthorized("UNAUTHORIZED", "User not found"))?;
    if user.totp_enabled != 0 {
        return Err(AppError::conflict(
            "TOTP_ALREADY_ENABLED",
            "Two-factor authentication is already enabled on this account",
        ));
    }
    let pending_enc = user.totp_pending_secret_enc.as_deref().ok_or_else(|| {
        AppError::bad_request(
            "TOTP_NOT_PENDING",
            "No pending 2FA setup found; start setup first",
        )
    })?;

    let digits = normalize_totp_code(&req.code).ok_or_else(|| {
        AppError::bad_request(
            "TOTP_REQUIRED",
            "A valid 6-digit authenticator code is required",
        )
    })?;

    let pending_secret = Zeroizing::new(
        decrypt_secret(&state.config.master_key, pending_enc).map_err(AppError::Internal)?,
    );
    let matched_step = verify_totp_now(&pending_secret, &digits).ok_or_else(|| {
        AppError::unauthorized(
            "TOTP_INVALID",
            "Invalid authenticator code; verify your device clock and try again",
        )
    })?;

    let recovery_codes = generate_recovery_codes();
    let hashes: Vec<String> = recovery_codes
        .iter()
        .map(|c| hash_recovery_code(&user.id, c))
        .collect();

    repo::enable_user_totp_atomic(&state.db, &user.id, matched_step, &hashes).await?;

    let ip_str = ip.to_string();
    let _ = repo::insert_audit_log(
        &state.db,
        Some(&user.id),
        None,
        "account.2fa_enabled",
        "{}",
        Some(&ip_str),
    )
    .await;

    Ok(Json(TotpEnableResponse {
        totp_enabled: true,
        recovery_codes,
    }))
}

#[derive(Deserialize)]
pub struct PasswordAndCodeRequest {
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub code: String,
}

impl fmt::Debug for PasswordAndCodeRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PasswordAndCodeRequest")
            .field("password", &"[REDACTED]")
            .field("code", &"[REDACTED]")
            .finish()
    }
}

pub async fn disable_account_2fa(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Json(req): Json<PasswordAndCodeRequest>,
) -> AppResult<Json<Value>> {
    state.rate_limiters.totp.check(ip)?;
    let user = repo::get_user_by_id(&state.db, &session.user.id)
        .await?
        .ok_or_else(|| AppError::unauthorized("UNAUTHORIZED", "User not found"))?;
    if user.totp_enabled == 0 {
        return Err(AppError::bad_request(
            "TOTP_NOT_ENABLED",
            "Two-factor authentication is not enabled on this account",
        ));
    }

    if !verify_password(&req.password, &user.password_hash) {
        return Err(AppError::unauthorized(
            "INVALID_CREDENTIALS",
            "Current password is incorrect",
        ));
    }

    let code_trimmed = req.code.trim();
    if code_trimmed.is_empty() {
        return Err(AppError::bad_request(
            "TOTP_REQUIRED",
            "A valid authenticator or recovery code is required",
        ));
    }

    let valid = if let Some(digits) = normalize_totp_code(code_trimmed) {
        let enc_secret = user.totp_secret_enc.as_deref().ok_or_else(|| {
            AppError::Internal(anyhow::anyhow!("totp_enabled user missing secret"))
        })?;
        let secret = Zeroizing::new(
            decrypt_secret(&state.config.master_key, enc_secret).map_err(AppError::Internal)?,
        );
        match verify_totp_now(&secret, &digits) {
            Some(step) => repo::claim_totp_step_atomic(&state.db, &user.id, step).await?,
            None => false,
        }
    } else {
        let recovery_hash = hash_recovery_code(&user.id, code_trimmed);
        repo::consume_recovery_code_atomic(&state.db, &user.id, &recovery_hash).await?
    };

    if !valid {
        return Err(AppError::unauthorized(
            "TOTP_INVALID",
            "Invalid or already used authenticator/recovery code",
        ));
    }

    repo::disable_user_totp_atomic(&state.db, &user.id).await?;

    let ip_str = ip.to_string();
    let _ = repo::insert_audit_log(
        &state.db,
        Some(&user.id),
        None,
        "account.2fa_disabled",
        "{}",
        Some(&ip_str),
    )
    .await;

    Ok(Json(json!({ "totp_enabled": false })))
}

pub async fn regenerate_recovery_codes(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Json(req): Json<PasswordAndCodeRequest>,
) -> AppResult<Json<Value>> {
    state.rate_limiters.totp.check(ip)?;
    let user = repo::get_user_by_id(&state.db, &session.user.id)
        .await?
        .ok_or_else(|| AppError::unauthorized("UNAUTHORIZED", "User not found"))?;
    if user.totp_enabled == 0 {
        return Err(AppError::bad_request(
            "TOTP_NOT_ENABLED",
            "Two-factor authentication is not enabled on this account",
        ));
    }

    if !verify_password(&req.password, &user.password_hash) {
        return Err(AppError::unauthorized(
            "INVALID_CREDENTIALS",
            "Current password is incorrect",
        ));
    }

    let digits = normalize_totp_code(&req.code).ok_or_else(|| {
        AppError::bad_request(
            "TOTP_REQUIRED",
            "A live 6-digit authenticator code is required to regenerate recovery codes",
        )
    })?;

    let enc_secret = user
        .totp_secret_enc
        .as_deref()
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("totp_enabled user missing secret")))?;
    let secret = Zeroizing::new(
        decrypt_secret(&state.config.master_key, enc_secret).map_err(AppError::Internal)?,
    );
    let matched_step = verify_totp_now(&secret, &digits)
        .ok_or_else(|| AppError::unauthorized("TOTP_INVALID", "Invalid authenticator code"))?;

    let claimed = repo::claim_totp_step_atomic(&state.db, &user.id, matched_step).await?;
    if !claimed {
        return Err(AppError::unauthorized(
            "TOTP_INVALID",
            "Authenticator code has already been used; wait for the next 30-second code",
        ));
    }

    let recovery_codes = generate_recovery_codes();
    let hashes: Vec<String> = recovery_codes
        .iter()
        .map(|c| hash_recovery_code(&user.id, c))
        .collect();
    repo::replace_recovery_codes_atomic(&state.db, &user.id, &hashes).await?;

    let ip_str = ip.to_string();
    let _ = repo::insert_audit_log(
        &state.db,
        Some(&user.id),
        None,
        "account.2fa_recovery_codes_regenerated",
        "{}",
        Some(&ip_str),
    )
    .await;

    Ok(Json(json!({ "recovery_codes": recovery_codes })))
}

// ============================================================================
// Users (Global Admin Only)
// ============================================================================

pub async fn list_users(
    State(state): State<AppState>,
    _admin: GlobalAdmin,
) -> AppResult<Json<Value>> {
    let rows = repo::list_users(&state.db).await?;
    let items: Vec<UserResponse> = rows.into_iter().map(UserResponse::from).collect();
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
pub struct CreateUserRequest {
    pub email: String,
    pub name: String,
    pub password: String,
    pub role: String,
}

pub async fn create_user(
    State(state): State<AppState>,
    admin: GlobalAdmin,
    Json(req): Json<CreateUserRequest>,
) -> AppResult<(StatusCode, Json<UserResponse>)> {
    let email = validate_email(&req.email)?;
    let name = req.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(AppError::bad_request(
            "INVALID_NAME",
            "Name must be between 1 and 120 characters",
        ));
    }
    validate_password(&req.password)?;
    if !matches!(req.role.as_str(), "admin" | "user") {
        return Err(AppError::bad_request(
            "INVALID_ROLE",
            "Role must be 'admin' or 'user'",
        ));
    }

    let pw_hash = hash_password(&req.password).map_err(AppError::Internal)?;
    let user = repo::create_user(&state.db, &email, name, &pw_hash, &req.role).await?;
    let _ = repo::insert_audit_log(
        &state.db,
        Some(&admin.0.user.id),
        None,
        "user.created",
        &json!({ "target_user_id": user.id, "role": user.role }).to_string(),
        None,
    )
    .await;

    Ok((StatusCode::CREATED, Json(UserResponse::from(user))))
}

#[derive(Debug, Deserialize)]
pub struct UpdateUserRequest {
    pub name: Option<String>,
    pub role: Option<String>,
    pub is_active: Option<bool>,
    pub password: Option<String>,
}

pub async fn update_user(
    State(state): State<AppState>,
    admin: GlobalAdmin,
    Path(user_id): Path<String>,
    Json(req): Json<UpdateUserRequest>,
) -> AppResult<Json<UserResponse>> {
    let target = repo::get_user_by_id(&state.db, &user_id)
        .await?
        .ok_or_else(|| AppError::not_found("USER_NOT_FOUND", "User not found"))?;

    if let Some(ref role) = req.role {
        if !matches!(role.as_str(), "admin" | "user") {
            return Err(AppError::bad_request(
                "INVALID_ROLE",
                "Role must be 'admin' or 'user'",
            ));
        }
    }
    if let Some(ref name) = req.name {
        if name.trim().is_empty() || name.trim().len() > 120 {
            return Err(AppError::bad_request(
                "INVALID_NAME",
                "Name must be between 1 and 120 characters",
            ));
        }
    }

    // Prevent demoting or deactivating the last active global admin.
    let removing_admin_privileges = target.role == "admin"
        && target.is_active != 0
        && (req.role.as_deref() == Some("user") || req.is_active == Some(false));
    if removing_admin_privileges && repo::count_active_admins(&state.db).await? <= 1 {
        return Err(AppError::conflict(
            "LAST_ADMIN_PROTECTED",
            "Cannot demote or deactivate the last active global administrator",
        ));
    }
    if user_id == admin.0.user.id && req.is_active == Some(false) {
        return Err(AppError::conflict(
            "CANNOT_DISABLE_SELF",
            "You cannot deactivate your own account",
        ));
    }

    let pw_hash = match req.password {
        Some(ref pw) if !pw.is_empty() => {
            validate_password(pw)?;
            Some(hash_password(pw).map_err(AppError::Internal)?)
        }
        _ => None,
    };

    let updated = repo::update_user(
        &state.db,
        &user_id,
        req.name.as_deref(),
        req.role.as_deref(),
        req.is_active,
        pw_hash.as_deref(),
    )
    .await?;

    Ok(Json(UserResponse::from(updated)))
}

pub async fn delete_user(
    State(state): State<AppState>,
    admin: GlobalAdmin,
    Path(user_id): Path<String>,
) -> AppResult<StatusCode> {
    if user_id == admin.0.user.id {
        return Err(AppError::conflict(
            "CANNOT_DELETE_SELF",
            "You cannot delete your own account",
        ));
    }
    let target = repo::get_user_by_id(&state.db, &user_id)
        .await?
        .ok_or_else(|| AppError::not_found("USER_NOT_FOUND", "User not found"))?;
    if target.role == "admin"
        && target.is_active != 0
        && repo::count_active_admins(&state.db).await? <= 1
    {
        return Err(AppError::conflict(
            "LAST_ADMIN_PROTECTED",
            "Cannot delete the last active global administrator",
        ));
    }

    repo::delete_user(&state.db, &user_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ============================================================================
// Stores & Membership
// ============================================================================

pub async fn list_stores(
    State(state): State<AppState>,
    session: AdminSession,
) -> AppResult<Json<Value>> {
    let stores =
        repo::list_stores_for_user(&state.db, &session.user.id, session.is_global_admin()).await?;
    let network = state.scruple.current_network().await;
    let mut items = Vec::with_capacity(stores.len());
    for s in stores {
        let counts = repo::get_address_pool_counts(&state.db, &s.id).await?;
        let ecash_summary =
            core_ecash::load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &s.id)
                .await?;
        items.push(StoreResponse::from_row(s, &counts, &ecash_summary));
    }
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
pub struct CreateStoreRequest {
    pub name: String,
    pub slug: Option<String>,
    pub brand_color: Option<String>,
    pub default_expiry_secs: Option<i64>,
    pub required_confirmations: Option<i64>,
    pub underpayment_tolerance_grains: Option<i64>,
    pub logo_url: Option<String>,
    pub default_redirect_url: Option<String>,
    pub default_payment_method: Option<PaymentMethod>,
    pub ecash_enabled: Option<bool>,
    pub onchain_enabled: Option<bool>,
}

pub async fn create_store(
    State(state): State<AppState>,
    session: AdminSession,
    Json(req): Json<CreateStoreRequest>,
) -> AppResult<(StatusCode, Json<StoreResponse>)> {
    let name = req.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(AppError::bad_request(
            "INVALID_NAME",
            "Store name must be between 1 and 120 characters",
        ));
    }
    let slug = match req.slug {
        Some(ref s) if !s.trim().is_empty() => validate_slug(s)?,
        _ => slugify(name),
    };
    let brand_color = match req.brand_color {
        Some(ref c) if !c.trim().is_empty() => validate_brand_color(c)?,
        _ => "#0f766e".to_string(),
    };
    let default_expiry_secs = req.default_expiry_secs.unwrap_or(900);
    if !(60..=86_400).contains(&default_expiry_secs) {
        return Err(AppError::bad_request(
            "INVALID_EXPIRY",
            "default_expiry_secs must be between 60 and 86400",
        ));
    }
    let required_confirmations = req.required_confirmations.unwrap_or(0);
    if !(0..=12).contains(&required_confirmations) {
        return Err(AppError::bad_request(
            "INVALID_CONFIRMATIONS",
            "required_confirmations must be between 0 and 12",
        ));
    }
    let underpayment_tolerance_grains = req.underpayment_tolerance_grains.unwrap_or(0);
    if underpayment_tolerance_grains < 0 {
        return Err(AppError::bad_request(
            "INVALID_TOLERANCE",
            "underpayment_tolerance_grains cannot be negative",
        ));
    }
    let logo_url = match req.logo_url {
        Some(ref u) if !u.trim().is_empty() => {
            Some(validate_http_url(u).map_err(|e| AppError::bad_request("INVALID_URL", e))?)
        }
        _ => None,
    };
    let default_redirect_url = match req.default_redirect_url {
        Some(ref u) if !u.trim().is_empty() => {
            Some(validate_http_url(u).map_err(|e| AppError::bad_request("INVALID_URL", e))?)
        }
        _ => None,
    };

    let ecash_enabled = req.ecash_enabled.unwrap_or(true);
    let onchain_enabled = req.onchain_enabled.unwrap_or(true);
    let default_payment_method = resolve_store_payment_methods(
        ecash_enabled,
        onchain_enabled,
        req.default_payment_method,
        None,
    )?
    .unwrap_or_else(|| PaymentMethod::Ecash.as_str().to_string());

    let store = repo::create_store_with_owner(
        &state.db,
        &session.user.id,
        CreateStoreParams {
            name: name.to_string(),
            slug,
            brand_color,
            default_expiry_secs,
            required_confirmations,
            underpayment_tolerance_grains,
            logo_url,
            default_redirect_url,
            default_payment_method,
            ecash_enabled,
            onchain_enabled,
        },
    )
    .await?;

    let counts = repo::get_address_pool_counts(&state.db, &store.id).await?;
    let network = state.scruple.current_network().await;
    let ecash_summary =
        core_ecash::load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &store.id)
            .await?;
    Ok((
        StatusCode::CREATED,
        Json(StoreResponse::from_row(store, &counts, &ecash_summary)),
    ))
}

pub async fn get_store(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<StoreResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let store = repo::get_store_by_id(&state.db, &store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let counts = repo::get_address_pool_counts(&state.db, &store_id).await?;
    let network = state.scruple.current_network().await;
    let ecash_summary =
        core_ecash::load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &store_id)
            .await?;
    Ok(Json(StoreResponse::from_row(
        store,
        &counts,
        &ecash_summary,
    )))
}

#[derive(Debug, Deserialize)]
pub struct UpdateStoreRequest {
    pub name: Option<String>,
    pub slug: Option<String>,
    pub low_pool_threshold: Option<i64>,
    pub default_expiry_secs: Option<i64>,
    pub required_confirmations: Option<i64>,
    pub underpayment_tolerance_grains: Option<i64>,
    pub brand_color: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub logo_url: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub default_redirect_url: Option<Option<String>>,
    pub default_payment_method: Option<PaymentMethod>,
    pub ecash_enabled: Option<bool>,
    pub onchain_enabled: Option<bool>,
}

fn deserialize_double_option<'de, D>(deserializer: D) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

pub async fn update_store(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<UpdateStoreRequest>,
) -> AppResult<Json<StoreResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Manager).await?;

    if let Some(ref name) = req.name {
        if name.trim().is_empty() || name.trim().len() > 120 {
            return Err(AppError::bad_request(
                "INVALID_NAME",
                "Store name must be between 1 and 120 characters",
            ));
        }
    }
    let slug = match req.slug {
        Some(ref s) => Some(validate_slug(s)?),
        None => None,
    };
    if let Some(t) = req.low_pool_threshold {
        if !(0..=100_000).contains(&t) {
            return Err(AppError::bad_request(
                "INVALID_THRESHOLD",
                "low_pool_threshold must be between 0 and 100000",
            ));
        }
    }
    if let Some(exp) = req.default_expiry_secs {
        if !(60..=86_400).contains(&exp) {
            return Err(AppError::bad_request(
                "INVALID_EXPIRY",
                "default_expiry_secs must be between 60 and 86400",
            ));
        }
    }
    if let Some(confs) = req.required_confirmations {
        if !(0..=12).contains(&confs) {
            return Err(AppError::bad_request(
                "INVALID_CONFIRMATIONS",
                "required_confirmations must be between 0 and 12",
            ));
        }
    }
    if let Some(tol) = req.underpayment_tolerance_grains {
        if tol < 0 {
            return Err(AppError::bad_request(
                "INVALID_TOLERANCE",
                "underpayment_tolerance_grains cannot be negative",
            ));
        }
    }
    let brand_color = match req.brand_color {
        Some(ref c) => Some(validate_brand_color(c)?),
        None => None,
    };
    let logo_url = match req.logo_url {
        Some(Some(ref u)) if !u.trim().is_empty() => Some(Some(
            validate_http_url(u).map_err(|e| AppError::bad_request("INVALID_URL", e))?,
        )),
        Some(_) => Some(None),
        None => None,
    };
    let default_redirect_url = match req.default_redirect_url {
        Some(Some(ref u)) if !u.trim().is_empty() => Some(Some(
            validate_http_url(u).map_err(|e| AppError::bad_request("INVALID_URL", e))?,
        )),
        Some(_) => Some(None),
        None => None,
    };

    let existing_store = repo::get_store_by_id(&state.db, &store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;

    let next_ecash = req
        .ecash_enabled
        .unwrap_or(existing_store.ecash_enabled != 0);
    let next_onchain = req
        .onchain_enabled
        .unwrap_or(existing_store.onchain_enabled != 0);
    let next_default_method = resolve_store_payment_methods(
        next_ecash,
        next_onchain,
        req.default_payment_method,
        Some(&existing_store.default_payment_method),
    )?;

    let updated = repo::update_store(
        &state.db,
        &store_id,
        UpdateStoreParams {
            name: req.name,
            slug,
            low_pool_threshold: req.low_pool_threshold,
            default_expiry_secs: req.default_expiry_secs,
            required_confirmations: req.required_confirmations,
            underpayment_tolerance_grains: req.underpayment_tolerance_grains,
            brand_color,
            logo_url,
            default_redirect_url,
            default_payment_method: next_default_method,
            ecash_enabled: req.ecash_enabled,
            onchain_enabled: req.onchain_enabled,
        },
    )
    .await?;

    let counts = repo::get_address_pool_counts(&state.db, &store_id).await?;
    let network = state.scruple.current_network().await;
    let ecash_summary =
        core_ecash::load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &store_id)
            .await?;
    Ok(Json(StoreResponse::from_row(
        updated,
        &counts,
        &ecash_summary,
    )))
}

pub async fn delete_store(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<StatusCode> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    repo::delete_store(&state.db, &store_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_store_members(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<Value>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let items = repo::list_store_members(&state.db, &store_id).await?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
pub struct AddStoreMemberRequest {
    pub email: String,
    pub role: String,
}

pub async fn add_store_member(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<AddStoreMemberRequest>,
) -> AppResult<(StatusCode, Json<Value>)> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    if !matches!(req.role.as_str(), "owner" | "manager" | "viewer") {
        return Err(AppError::bad_request(
            "INVALID_ROLE",
            "Store member role must be 'owner', 'manager', or 'viewer'",
        ));
    }
    let user = repo::get_user_by_email(&state.db, &req.email)
        .await?
        .ok_or_else(|| {
            AppError::not_found("USER_NOT_FOUND", "No user found with that email address")
        })?;

    repo::upsert_store_member(&state.db, &store_id, &user.id, &req.role).await?;
    let members = repo::list_store_members(&state.db, &store_id).await?;
    let member = members
        .into_iter()
        .find(|m| m.user_id == user.id)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("added store member missing")))?;
    Ok((StatusCode::CREATED, Json(json!(member))))
}

pub async fn remove_store_member(
    State(state): State<AppState>,
    session: AdminSession,
    Path((store_id, user_id)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    let removed = repo::remove_store_member(&state.db, &store_id, &user_id).await?;
    if !removed {
        return Err(AppError::not_found(
            "MEMBER_NOT_FOUND",
            "Store member not found",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ============================================================================
// Dashboard Stats & Admin Invoice Invalidate
// ============================================================================

pub async fn store_stats(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<StoreStatsResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let store = repo::get_store_by_id(&state.db, &store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let inv_stats = repo::get_store_invoice_stats(&state.db, &store_id).await?;
    let pool_counts = repo::get_address_pool_counts(&state.db, &store_id).await?;
    let (wh_total, wh_enabled, wh_failed_24h, wh_dead_24h) =
        repo::get_store_webhook_health(&state.db, &store_id).await?;
    let (recent_rows, _) =
        repo::list_invoices_for_store(&state.db, &store_id, None, None, 10, 0).await?;

    let recent_invoices =
        hydrate_invoice_responses(&state.db, &store_id, recent_rows, &state.config.public_url)
            .await?;

    let settled_grains = inv_stats.total_settled_grains.max(0) as u64;
    let settled_ecash_grains = inv_stats.settled_ecash_grains.max(0) as u64;
    let settled_onchain_grains = inv_stats.settled_onchain_grains.max(0) as u64;
    let total_invoices = inv_stats.count_new
        + inv_stats.count_processing
        + inv_stats.count_settled
        + inv_stats.count_expired
        + inv_stats.count_invalid;
    let low_pool_warning =
        store.wallet_mode == "address_pool" && pool_counts.available <= store.low_pool_threshold;
    let network = state.scruple.current_network().await;
    let ecash_summary =
        core_ecash::load_store_ecash_summary(&state.db, state.ecash.as_ref(), network, &store_id)
            .await?;
    let ecash_ready = store.ecash_enabled != 0 && ecash_summary.enabled_mint_count > 0;

    Ok(Json(StoreStatsResponse {
        store_id,
        total_settled_grains: settled_grains,
        total_settled_xsl: format_grains_as_xsl(settled_grains),
        ecash_balance_grains: ecash_summary.balance_grains,
        ecash_balance_xsl: format_grains_as_xsl(ecash_summary.balance_grains),
        ecash_mint_count: ecash_summary.mint_count,
        ecash_ready,
        settled_ecash_grains,
        settled_ecash_xsl: format_grains_as_xsl(settled_ecash_grains),
        settled_onchain_grains,
        settled_onchain_xsl: format_grains_as_xsl(settled_onchain_grains),
        settled_ecash_count: inv_stats.settled_ecash_count,
        settled_onchain_count: inv_stats.settled_onchain_count,
        counts: InvoiceCountsDto {
            new: inv_stats.count_new,
            processing: inv_stats.count_processing,
            settled: inv_stats.count_settled,
            expired: inv_stats.count_expired,
            invalid: inv_stats.count_invalid,
            total: total_invoices,
        },
        pool: PoolHealthDto {
            wallet_mode: store.wallet_mode,
            available_addresses: pool_counts.available,
            assigned_addresses: pool_counts.assigned,
            retired_addresses: pool_counts.retired,
            low_pool_threshold: store.low_pool_threshold,
            low_pool_warning,
        },
        webhooks: WebhookHealthDto {
            total: wh_total,
            enabled: wh_enabled,
            failed_deliveries_24h: wh_failed_24h,
            dead_deliveries_24h: wh_dead_24h,
        },
        recent_invoices,
    }))
}

#[derive(Debug, Default, Deserialize)]
pub struct InvalidateInvoiceRequest {
    pub reason: Option<String>,
}

pub async fn admin_invalidate_invoice(
    State(state): State<AppState>,
    session: AdminSession,
    Path((store_id, invoice_id)): Path<(String, String)>,
    body: Option<Json<InvalidateInvoiceRequest>>,
) -> AppResult<Json<InvoiceResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Manager).await?;
    let reason = body.and_then(|Json(b)| b.reason);
    let resp = invalidate_invoice(
        &state.db,
        state.scruple.as_ref(),
        &state.event_bus,
        &state.webhooks,
        &state.invoice_locks,
        &state.config.public_url,
        &store_id,
        &invoice_id,
        reason,
    )
    .await?;
    Ok(Json(resp))
}

// ============================================================================
// Wallet Management (Watch-Only & Optional Hot Wallet)
// ============================================================================

async fn build_wallet_response(state: &AppState, store_id: &str) -> AppResult<WalletResponse> {
    let store = repo::get_store_by_id(&state.db, store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;
    let counts = repo::get_address_pool_counts(&state.db, store_id).await?;
    let addresses = repo::list_store_addresses(&state.db, store_id, 200).await?;
    let hot_wallet = repo::get_store_hot_wallet(&state.db, store_id).await?;
    let hot_wallet_address_count = if hot_wallet.is_some() {
        repo::count_hot_wallet_addresses(&state.db, store_id).await?
    } else {
        0
    };
    Ok(WalletResponse::build(
        &store,
        &counts,
        addresses,
        hot_wallet.as_ref(),
        hot_wallet_address_count,
    ))
}

pub async fn get_wallet(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<WalletResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    Ok(Json(build_wallet_response(&state, &store_id).await?))
}

#[derive(Debug, Deserialize)]
pub struct UpdateWalletRequest {
    pub wallet_mode: String,
    pub static_address: Option<String>,
    pub low_pool_threshold: Option<i64>,
}

pub async fn update_wallet(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<UpdateWalletRequest>,
) -> AppResult<Json<WalletResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;

    let mode: WalletMode = req
        .wallet_mode
        .parse()
        .map_err(|e| AppError::bad_request("INVALID_WALLET_MODE", e))?;

    if let Some(t) = req.low_pool_threshold {
        if !(0..=100_000).contains(&t) {
            return Err(AppError::bad_request(
                "INVALID_THRESHOLD",
                "low_pool_threshold must be between 0 and 100000",
            ));
        }
    }

    if mode == WalletMode::HotWallet
        && repo::get_store_hot_wallet(&state.db, &store_id)
            .await?
            .is_none()
    {
        return Err(AppError::bad_request(
            "HOT_WALLET_NOT_INITIALIZED",
            "Create or import a hot wallet before switching wallet_mode to 'hot_wallet'",
        ));
    }

    let network = state.scruple.current_network().await;
    let existing = repo::get_store_by_id(&state.db, &store_id)
        .await?
        .ok_or_else(|| AppError::not_found("STORE_NOT_FOUND", "Store not found"))?;

    let (static_addr, static_hash, static_ver) = match mode {
        WalletMode::StaticAddress => {
            let raw = req
                .static_address
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::bad_request(
                        "MISSING_STATIC_ADDRESS",
                        "static_address is required when wallet_mode is 'static_address'",
                    )
                })?;
            let parsed = parse_and_validate_address(raw, network)
                .map_err(|msg| AppError::bad_request("INVALID_ADDRESS", msg))?;
            (
                Some(parsed.canonical_bech32m),
                Some(parsed.addr_hash_hex),
                Some(i64::from(parsed.version)),
            )
        }
        WalletMode::AddressPool | WalletMode::HotWallet => {
            if let Some(raw) = req
                .static_address
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let parsed = parse_and_validate_address(raw, network)
                    .map_err(|msg| AppError::bad_request("INVALID_ADDRESS", msg))?;
                (
                    Some(parsed.canonical_bech32m),
                    Some(parsed.addr_hash_hex),
                    Some(i64::from(parsed.version)),
                )
            } else {
                (
                    existing.static_address,
                    existing.static_addr_hash,
                    existing.static_addr_version,
                )
            }
        }
    };

    repo::update_store_wallet(
        &state.db,
        &store_id,
        mode,
        static_addr.as_deref(),
        static_hash.as_deref(),
        static_ver,
        req.low_pool_threshold,
    )
    .await?;

    Ok(Json(build_wallet_response(&state, &store_id).await?))
}

#[derive(Debug, Default, Deserialize)]
pub struct CreateHotWalletRequest {
    pub activate: Option<bool>,
}

pub async fn create_hot_wallet(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Path(store_id): Path<String>,
    body: Option<Json<CreateHotWalletRequest>>,
) -> AppResult<(StatusCode, HeaderMap, Json<HotWalletCreateResponse>)> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    let activate = body.and_then(|Json(b)| b.activate).unwrap_or(true);
    let ip_str = ip.to_string();

    let resp = wallet::create_hot_wallet(
        &state.db,
        state.scruple.as_ref(),
        &state.config.master_key,
        &state.store_locks,
        &store_id,
        &session.user.id,
        activate,
        Some(&ip_str),
    )
    .await?;

    Ok((StatusCode::CREATED, no_store_headers(), Json(resp)))
}

#[derive(Deserialize)]
pub struct ImportHotWalletRequest {
    pub mnemonic: String,
    pub activate: Option<bool>,
    pub gap_limit: Option<usize>,
}

impl fmt::Debug for ImportHotWalletRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImportHotWalletRequest")
            .field("mnemonic", &"[REDACTED]")
            .field("activate", &self.activate)
            .field("gap_limit", &self.gap_limit)
            .finish()
    }
}

pub async fn import_hot_wallet(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<ImportHotWalletRequest>,
) -> AppResult<(StatusCode, HeaderMap, Json<HotWalletImportResponse>)> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    let activate = req.activate.unwrap_or(true);
    let gap_limit = req.gap_limit.unwrap_or(20);
    let ip_str = ip.to_string();

    let resp = wallet::import_hot_wallet(
        &state.db,
        state.scruple.as_ref(),
        &state.config.master_key,
        &state.store_locks,
        &store_id,
        &session.user.id,
        &req.mnemonic,
        activate,
        gap_limit,
        Some(&ip_str),
    )
    .await?;

    Ok((StatusCode::CREATED, no_store_headers(), Json(resp)))
}

pub async fn confirm_hot_wallet_backup(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<Value>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    let row = repo::confirm_hot_wallet_backup(&state.db, &store_id).await?;
    Ok(Json(json!({
        "mnemonic_backed_up": row.mnemonic_backed_up != 0
    })))
}

pub async fn get_wallet_balance(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<WalletBalanceResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let resp = wallet::get_wallet_balance(&state.db, state.scruple.as_ref(), &store_id).await?;
    Ok(Json(resp))
}

pub async fn get_wallet_receive(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<WalletReceiveResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let resp = wallet::get_wallet_receive(&state.db, &store_id).await?;
    Ok(Json(resp))
}

#[derive(Debug, Default, Deserialize)]
pub struct GenerateReceiveRequest {
    pub label: Option<String>,
}

pub async fn generate_wallet_receive(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
    body: Option<Json<GenerateReceiveRequest>>,
) -> AppResult<(StatusCode, Json<GeneratedReceiveAddressResponse>)> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    let label = body.and_then(|Json(b)| b.label);
    let resp = wallet::generate_hot_receive_address(
        &state.db,
        state.scruple.as_ref(),
        &state.config.master_key,
        &state.store_locks,
        &store_id,
        label,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(resp)))
}

pub async fn get_wallet_transactions(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<WalletTransactionsResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let resp =
        wallet::get_wallet_transactions(&state.db, state.scruple.as_ref(), &store_id).await?;
    Ok(Json(resp))
}

#[derive(Debug, Deserialize)]
pub struct EstimateWalletFeeRequest {
    pub recipient_address: String,
    pub amount_grains: Option<u64>,
    pub amount_xsl: Option<String>,
    #[serde(default)]
    pub send_max: bool,
    pub fee_rate_grains_per_byte: Option<u64>,
}

pub async fn estimate_wallet_fee(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<EstimateWalletFeeRequest>,
) -> AppResult<Json<WalletFeeEstimateResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let resp = wallet::estimate_wallet_fee(
        &state.db,
        state.scruple.as_ref(),
        &store_id,
        &req.recipient_address,
        req.amount_grains,
        req.amount_xsl.as_deref(),
        req.send_max,
        req.fee_rate_grains_per_byte,
    )
    .await?;
    Ok(Json(resp))
}

#[derive(Deserialize)]
pub struct SendWalletRequest {
    pub recipient_address: String,
    pub amount_grains: Option<u64>,
    pub amount_xsl: Option<String>,
    #[serde(default)]
    pub send_max: bool,
    pub fee_rate_grains_per_byte: Option<u64>,
    #[serde(default)]
    pub fast_fluff: bool,
    pub note: Option<String>,
    #[serde(default)]
    pub totp_code: String,
}

impl fmt::Debug for SendWalletRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SendWalletRequest")
            .field("recipient_address", &self.recipient_address)
            .field("amount_grains", &self.amount_grains)
            .field("amount_xsl", &self.amount_xsl)
            .field("send_max", &self.send_max)
            .field("fee_rate_grains_per_byte", &self.fee_rate_grains_per_byte)
            .field("fast_fluff", &self.fast_fluff)
            .field("note", &self.note)
            .field("totp_code", &"[REDACTED]")
            .finish()
    }
}

pub async fn send_wallet_funds(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<SendWalletRequest>,
) -> AppResult<(StatusCode, Json<WalletSendResponse>)> {
    state.rate_limiters.totp.check(ip)?;

    let (actor_user_id, matched_step) =
        verify_owner_live_totp(&state, &session, &store_id, &req.totp_code).await?;

    // Execute serialized UTXO selection, atomic TOTP step claim, SQIsign signing, and broadcast.
    let ip_str = ip.to_string();
    let resp = wallet::send_hot_wallet_funds(
        &state.db,
        state.scruple.as_ref(),
        &state.config.master_key,
        &state.store_locks,
        SendHotWalletParams {
            store_id: &store_id,
            actor_user_id: &actor_user_id,
            totp_matched_step: matched_step,
            recipient_address: &req.recipient_address,
            amount_grains: req.amount_grains,
            amount_xsl: req.amount_xsl.as_deref(),
            send_max: req.send_max,
            fee_rate_grains_per_byte: req.fee_rate_grains_per_byte,
            fast_fluff: req.fast_fluff,
            note: req.note,
            ip_address: Some(&ip_str),
        },
    )
    .await?;

    Ok((StatusCode::CREATED, Json(resp)))
}

#[derive(Debug, Deserialize)]
pub struct BulkImportAddressesRequest {
    pub addresses: Vec<String>,
    pub label: Option<String>,
    pub skip_seen_check: Option<bool>,
}

#[derive(Debug, Serialize)]
pub struct InvalidAddressItem {
    pub address: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct BulkImportAddressesResponse {
    pub imported: usize,
    pub skipped_duplicate: usize,
    pub skipped_used_on_chain: usize,
    pub invalid: Vec<InvalidAddressItem>,
}

pub async fn bulk_import_addresses(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<BulkImportAddressesRequest>,
) -> AppResult<Json<BulkImportAddressesResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Manager).await?;

    if req.addresses.len() > 10_000 {
        return Err(AppError::bad_request(
            "TOO_MANY_ADDRESSES",
            "Maximum 10,000 addresses per import batch",
        ));
    }

    let network = state.scruple.current_network().await;
    let label = req
        .label
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut invalid = Vec::new();
    let mut skipped_duplicate = 0usize;
    let mut batch_seen_hashes = HashSet::new();
    let mut candidates = Vec::new();

    for raw in req.addresses {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        match parse_and_validate_address(trimmed, network) {
            Ok(parsed) => {
                if !batch_seen_hashes.insert(parsed.addr_hash_hex.clone()) {
                    skipped_duplicate += 1;
                    continue;
                }
                candidates.push(NewPoolAddress {
                    address: parsed.canonical_bech32m,
                    addr_hash: parsed.addr_hash_hex,
                    addr_version: i64::from(parsed.version),
                    label: label.clone(),
                });
            }
            Err(reason) => {
                invalid.push(InvalidAddressItem {
                    address: trimmed.to_string(),
                    reason,
                });
            }
        }
    }

    let mut skipped_used_on_chain = 0usize;
    let skip_seen = req.skip_seen_check.unwrap_or(false);

    if !skip_seen && !candidates.is_empty() {
        let hashes: Vec<String> = candidates.iter().map(|c| c.addr_hash.clone()).collect();
        let used_hashes = state
            .scruple
            .seen_addresses(&hashes)
            .await
            .map_err(|err| {
                AppError::service_unavailable(
                    "NODE_UNAVAILABLE",
                    format!(
                        "Cannot verify unused addresses against Scruple node ({err}). Connect the node or explicitly set skip_seen_check=true."
                    ),
                )
            })?;

        let before = candidates.len();
        candidates.retain(|c| !used_hashes.contains(&c.addr_hash));
        skipped_used_on_chain = before - candidates.len();
    }

    let (imported, db_duplicates) =
        repo::bulk_insert_store_addresses(&state.db, &store_id, &candidates).await?;
    skipped_duplicate += db_duplicates;

    Ok(Json(BulkImportAddressesResponse {
        imported,
        skipped_duplicate,
        skipped_used_on_chain,
        invalid,
    }))
}

pub async fn delete_pool_address(
    State(state): State<AppState>,
    session: AdminSession,
    Path((store_id, address_id)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Manager).await?;
    let removed = repo::retire_available_address(&state.db, &store_id, &address_id).await?;
    if !removed {
        return Err(AppError::not_found(
            "ADDRESS_NOT_FOUND",
            "Available pool address not found (assigned addresses cannot be deleted)",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ============================================================================
// API Keys
// ============================================================================

pub async fn list_api_keys(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<Value>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let rows = repo::list_api_keys_for_store(&state.db, &store_id).await?;
    let items: Vec<ApiKeyResponse> = rows.into_iter().map(ApiKeyResponse::from).collect();
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
pub struct CreateApiKeyRequest {
    pub label: String,
    pub scopes: Vec<String>,
}

pub async fn create_api_key(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<CreateApiKeyRequest>,
) -> AppResult<(StatusCode, Json<ApiKeyCreatedResponse>)> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Manager).await?;
    let label = req.label.trim();
    if label.is_empty() || label.len() > 120 {
        return Err(AppError::bad_request(
            "INVALID_LABEL",
            "API key label must be between 1 and 120 characters",
        ));
    }
    let scopes =
        validate_scopes(&req.scopes).map_err(|msg| AppError::bad_request("INVALID_SCOPES", msg))?;
    let scopes_json =
        serde_json::to_string(&scopes).map_err(|e| AppError::Internal(anyhow::anyhow!(e)))?;

    let (token, prefix, hash) = generate_api_key();
    let row = repo::create_api_key(
        &state.db,
        &store_id,
        &session.user.id,
        label,
        &prefix,
        &hash,
        &scopes_json,
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(ApiKeyCreatedResponse {
            id: row.id,
            store_id: row.store_id,
            label: row.label,
            key_prefix: row.key_prefix,
            scopes,
            last_used_at: row.last_used_at,
            revoked_at: row.revoked_at,
            created_at: row.created_at,
            token,
        }),
    ))
}

pub async fn revoke_api_key(
    State(state): State<AppState>,
    session: AdminSession,
    Path((store_id, key_id)): Path<(String, String)>,
) -> AppResult<StatusCode> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Manager).await?;
    let revoked = repo::revoke_api_key(&state.db, &store_id, &key_id).await?;
    if !revoked {
        return Err(AppError::not_found(
            "API_KEY_NOT_FOUND",
            "Active API key not found",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ============================================================================
// Node Status & Live Connection Settings
// ============================================================================

pub async fn get_node_status(
    State(state): State<AppState>,
    _session: AdminSession,
) -> Json<NodeStatus> {
    Json(state.scruple.get_node_status().await)
}

pub async fn get_node_settings(
    State(state): State<AppState>,
    _admin: GlobalAdmin,
) -> AppResult<Json<NodeSettingsResponse>> {
    if let Some(row) = repo::get_node_settings(&state.db).await? {
        return Ok(Json(NodeSettingsResponse::from(row)));
    }
    Ok(Json(NodeSettingsResponse {
        mode: state.config.default_node.mode.as_str().to_string(),
        rpc_url: state.config.default_node.rpc_url.clone(),
        cookie_path: state
            .config
            .default_node
            .cookie_path
            .as_ref()
            .map(|p| p.display().to_string()),
        network: state.config.default_node.network.as_str().to_string(),
        has_manual_token: state.config.default_node.rpc_token.is_some(),
        updated_at: repo::now_rfc3339(),
    }))
}

#[derive(Debug, Deserialize)]
pub struct UpdateNodeSettingsRequest {
    pub mode: String,
    pub rpc_url: String,
    pub cookie_path: Option<String>,
    pub rpc_token: Option<String>,
    pub clear_rpc_token: Option<bool>,
    pub network: String,
}

pub async fn update_node_settings(
    State(state): State<AppState>,
    admin: GlobalAdmin,
    Json(req): Json<UpdateNodeSettingsRequest>,
) -> AppResult<Json<Value>> {
    let mode: NodeMode = req
        .mode
        .parse()
        .map_err(|e| AppError::bad_request("INVALID_NODE_MODE", e))?;
    let network: ScrupleNetwork = req
        .network
        .parse()
        .map_err(|e| AppError::bad_request("INVALID_NETWORK", e))?;
    let rpc_url =
        validate_http_url(&req.rpc_url).map_err(|e| AppError::bad_request("INVALID_RPC_URL", e))?;

    let cookie_path = req
        .cookie_path
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let existing = repo::get_node_settings(&state.db).await?;
    let (rpc_token_plain, rpc_token_encrypted) = if req.clear_rpc_token.unwrap_or(false) {
        (None, None)
    } else if let Some(tok) = req
        .rpc_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let enc = encrypt_secret(&state.config.master_key, tok).map_err(AppError::Internal)?;
        (Some(tok.to_string()), Some(enc))
    } else if let Some(ref prev) = existing {
        let plain = match prev.rpc_token_encrypted.as_deref() {
            Some(enc) => {
                Some(decrypt_secret(&state.config.master_key, enc).map_err(AppError::Internal)?)
            }
            None => None,
        };
        (plain, prev.rpc_token_encrypted.clone())
    } else {
        let plain = state.config.default_node.rpc_token.clone();
        let enc = match plain.as_deref() {
            Some(tok) => {
                Some(encrypt_secret(&state.config.master_key, tok).map_err(AppError::Internal)?)
            }
            None => None,
        };
        (plain, enc)
    };

    let row = repo::upsert_node_settings(
        &state.db,
        mode.as_str(),
        &rpc_url,
        cookie_path.as_deref(),
        rpc_token_encrypted.as_deref(),
        network.as_str(),
    )
    .await?;

    let conn_cfg = NodeConnectionConfig {
        mode,
        rpc_url,
        cookie_path: cookie_path.map(PathBuf::from),
        rpc_token: rpc_token_plain,
        network,
    };

    let status = state.scruple.update_connection(conn_cfg).await?;
    let _ = repo::insert_audit_log(
        &state.db,
        Some(&admin.0.user.id),
        None,
        "node.settings_updated",
        &json!({ "mode": row.mode, "network": row.network }).to_string(),
        None,
    )
    .await;

    Ok(Json(json!({
        "settings": NodeSettingsResponse::from(row),
        "status": status
    })))
}

// ============================================================================
// Admin SIP-0002 Ecash Wallet & Mint Management
// ============================================================================

/// Enforce Store Owner (or Global Admin) + mandatory 2FA + live non-replayed 6-digit TOTP code.
/// Returns `(actor_user_id, matched_totp_step)` so the core spend routine can atomically claim the step.
async fn verify_owner_live_totp(
    state: &AppState,
    session: &AdminSession,
    store_id: &str,
    totp_code: &str,
) -> AppResult<(String, i64)> {
    require_store_access(&state.db, session, store_id, StoreRole::Owner).await?;

    let user = repo::get_user_by_id(&state.db, &session.user.id)
        .await?
        .ok_or_else(|| AppError::unauthorized("UNAUTHORIZED", "User not found"))?;
    if user.totp_enabled == 0 {
        return Err(AppError::forbidden(
            "TOTP_SETUP_REQUIRED",
            "Enable 2FA in Account Security before sending or melting funds",
        ));
    }

    let digits = normalize_totp_code(totp_code).ok_or_else(|| {
        AppError::bad_request(
            "TOTP_REQUIRED",
            "A live 6-digit authenticator code is required to send or melt funds",
        )
    })?;
    let enc_secret = user
        .totp_secret_enc
        .as_deref()
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("totp_enabled user missing secret")))?;
    let secret = Zeroizing::new(
        decrypt_secret(&state.config.master_key, enc_secret).map_err(AppError::Internal)?,
    );
    let matched_step = verify_totp_now(&secret, &digits)
        .ok_or_else(|| AppError::unauthorized("TOTP_INVALID", "Invalid authenticator code"))?;
    if user
        .totp_last_used_step
        .is_some_and(|last| matched_step <= last)
    {
        return Err(AppError::unauthorized(
            "TOTP_INVALID",
            "Authenticator code has already been used; wait for the next 30-second code",
        ));
    }

    Ok((user.id, matched_step))
}

fn extract_totp_code<'a>(body_code: Option<&'a str>, headers: &'a HeaderMap) -> &'a str {
    if let Some(code) = body_code {
        if !code.trim().is_empty() {
            return code;
        }
    }
    headers
        .get("x-totp-code")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

/// Enforce Store Owner (or Global Admin), AND when the caller has TOTP 2FA enabled, require and
/// atomically claim a live non-replayed 6-digit TOTP code (supplied via JSON `totp_code` or
/// `X-TOTP-Code` header). When 2FA is not yet enabled, allows onboarding mutations without TOTP.
async fn verify_owner_optional_live_totp(
    state: &AppState,
    session: &AdminSession,
    store_id: &str,
    headers: &HeaderMap,
    body_totp_code: Option<&str>,
    ip: IpAddr,
) -> AppResult<()> {
    require_store_access(&state.db, session, store_id, StoreRole::Owner).await?;
    let user = repo::get_user_by_id(&state.db, &session.user.id)
        .await?
        .ok_or_else(|| AppError::unauthorized("UNAUTHORIZED", "User not found"))?;
    if user.totp_enabled == 0 {
        return Ok(());
    }

    state.rate_limiters.totp.check(ip)?;
    let raw_code = extract_totp_code(body_totp_code, headers);
    let digits = normalize_totp_code(raw_code).ok_or_else(|| {
        AppError::bad_request(
            "TOTP_REQUIRED",
            "A live 6-digit authenticator code is required because 2FA is enabled on your account",
        )
    })?;
    let enc_secret = user
        .totp_secret_enc
        .as_deref()
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("totp_enabled user missing secret")))?;
    let secret = Zeroizing::new(
        decrypt_secret(&state.config.master_key, enc_secret).map_err(AppError::Internal)?,
    );
    let matched_step = verify_totp_now(&secret, &digits)
        .ok_or_else(|| AppError::unauthorized("TOTP_INVALID", "Invalid authenticator code"))?;
    if user
        .totp_last_used_step
        .is_some_and(|last| matched_step <= last)
    {
        return Err(AppError::unauthorized(
            "TOTP_INVALID",
            "Authenticator code has already been used; wait for the next 30-second code",
        ));
    }
    let claimed = repo::claim_totp_step_atomic(&state.db, &user.id, matched_step).await?;
    if !claimed {
        return Err(AppError::unauthorized(
            "TOTP_INVALID",
            "Authenticator code has already been used; wait for the next 30-second code",
        ));
    }
    Ok(())
}

pub async fn get_ecash_overview(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<EcashWalletOverview>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let is_owner = require_store_access(&state.db, &session, &store_id, StoreRole::Owner)
        .await
        .is_ok();
    let user = repo::get_user_by_id(&state.db, &session.user.id)
        .await?
        .ok_or_else(|| AppError::unauthorized("UNAUTHORIZED", "User not found"))?;
    let network = state.scruple.current_network().await;

    let overview = core_ecash::get_ecash_wallet_overview(
        &state.db,
        state.ecash.as_ref(),
        network,
        state.config.default_mint_url(),
        state.config.default_mint_urls.clone(),
        &store_id,
        is_owner,
        user.totp_enabled != 0,
    )
    .await?;

    Ok(Json(overview))
}

#[derive(Default, Deserialize)]
pub struct EcashInitRequest {
    pub mnemonic: Option<String>,
    pub totp_code: Option<String>,
}

impl fmt::Debug for EcashInitRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashInitRequest")
            .field("mnemonic", &self.mnemonic.as_ref().map(|_| "[REDACTED]"))
            .field("totp_code", &self.totp_code.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

pub async fn init_ecash_wallet(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    session: AdminSession,
    Path(store_id): Path<String>,
    body: Option<Json<EcashInitRequest>>,
) -> AppResult<(StatusCode, HeaderMap, Json<EcashInitResponse>)> {
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let is_import = req
        .mnemonic
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if is_import {
        verify_owner_optional_live_totp(
            &state,
            &session,
            &store_id,
            &headers,
            req.totp_code.as_deref(),
            ip,
        )
        .await?;
    } else {
        require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    }

    let network = state.scruple.current_network().await;
    let ip_str = ip.to_string();

    let resp = core_ecash::init_store_ecash_wallet(
        &state.db,
        state.ecash.as_ref(),
        network,
        &store_id,
        &session.user.id,
        req.mnemonic.as_deref(),
        Some(&ip_str),
    )
    .await?;

    Ok((StatusCode::CREATED, no_store_headers(), Json(resp)))
}

#[derive(Deserialize)]
pub struct EcashAddMintRequest {
    pub urls: Vec<String>,
    pub name: Option<String>,
    pub soft_balance_cap_grains: Option<u64>,
    pub make_primary: Option<bool>,
    pub totp_code: Option<String>,
}

impl fmt::Debug for EcashAddMintRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashAddMintRequest")
            .field("urls", &self.urls)
            .field("name", &self.name)
            .field("soft_balance_cap_grains", &self.soft_balance_cap_grains)
            .field("make_primary", &self.make_primary)
            .field("totp_code", &self.totp_code.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

pub async fn add_ecash_mint(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<EcashAddMintRequest>,
) -> AppResult<(StatusCode, HeaderMap, Json<EcashAddMintResponse>)> {
    verify_owner_optional_live_totp(
        &state,
        &session,
        &store_id,
        &headers,
        req.totp_code.as_deref(),
        ip,
    )
    .await?;
    let network = state.scruple.current_network().await;
    let ip_str = ip.to_string();

    let resp = core_ecash::add_store_ecash_mint(
        &state.db,
        state.ecash.as_ref(),
        network,
        state.config.allow_local_mints,
        &store_id,
        Some(&session.user.id),
        &req.urls,
        req.name.as_deref(),
        req.soft_balance_cap_grains,
        req.make_primary.unwrap_or(false),
        Some(&ip_str),
    )
    .await?;

    Ok((StatusCode::CREATED, no_store_headers(), Json(resp)))
}

#[derive(Deserialize)]
pub struct EcashUpdateMintRequest {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub is_primary: Option<bool>,
    pub soft_balance_cap_grains: Option<u64>,
    pub totp_code: Option<String>,
}

impl fmt::Debug for EcashUpdateMintRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashUpdateMintRequest")
            .field("name", &self.name)
            .field("enabled", &self.enabled)
            .field("is_primary", &self.is_primary)
            .field("soft_balance_cap_grains", &self.soft_balance_cap_grains)
            .field("totp_code", &self.totp_code.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

pub async fn update_ecash_mint(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    session: AdminSession,
    Path((store_id, federation_id)): Path<(String, String)>,
    Json(req): Json<EcashUpdateMintRequest>,
) -> AppResult<Json<EcashMintResponse>> {
    verify_owner_optional_live_totp(
        &state,
        &session,
        &store_id,
        &headers,
        req.totp_code.as_deref(),
        ip,
    )
    .await?;
    let network = state.scruple.current_network().await;
    let ip_str = ip.to_string();

    let resp = core_ecash::update_store_ecash_mint(
        &state.db,
        state.ecash.as_ref(),
        network,
        &store_id,
        &session.user.id,
        &federation_id,
        req.name.as_deref(),
        req.enabled,
        req.is_primary,
        req.soft_balance_cap_grains,
        Some(&ip_str),
    )
    .await?;

    Ok(Json(resp))
}

pub async fn delete_ecash_mint(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    session: AdminSession,
    Path((store_id, federation_id)): Path<(String, String)>,
) -> AppResult<Json<EcashDeleteMintResponse>> {
    verify_owner_optional_live_totp(&state, &session, &store_id, &headers, None, ip).await?;
    let network = state.scruple.current_network().await;
    let ip_str = ip.to_string();

    let resp = core_ecash::delete_store_ecash_mint(
        &state.db,
        state.ecash.as_ref(),
        network,
        &store_id,
        &session.user.id,
        &federation_id,
        Some(&ip_str),
    )
    .await?;

    Ok(Json(resp))
}

pub async fn sync_ecash_mint(
    State(state): State<AppState>,
    session: AdminSession,
    Path((store_id, federation_id)): Path<(String, String)>,
) -> AppResult<Json<EcashMintResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Manager).await?;
    let network = state.scruple.current_network().await;

    let resp = core_ecash::sync_store_ecash_mint(
        &state.db,
        state.ecash.as_ref(),
        network,
        &store_id,
        &federation_id,
    )
    .await?;

    Ok(Json(resp))
}

#[derive(Deserialize)]
pub struct EcashReceiveRequest {
    pub token: String,
}

impl fmt::Debug for EcashReceiveRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashReceiveRequest")
            .field("token", &"[REDACTED]")
            .finish()
    }
}

pub async fn receive_ecash(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<EcashReceiveRequest>,
) -> AppResult<Json<EcashReceiveResponse>> {
    state.rate_limiters.ecash_admin.check(ip)?;
    require_store_access(&state.db, &session, &store_id, StoreRole::Manager).await?;
    let network = state.scruple.current_network().await;
    let ip_str = ip.to_string();

    let resp = core_ecash::admin_receive_ecash(
        &state.db,
        state.ecash.as_ref(),
        network,
        &store_id,
        &session.user.id,
        &req.token,
        Some(&ip_str),
    )
    .await?;

    Ok(Json(resp))
}

#[derive(Deserialize)]
pub struct EcashSendRequest {
    pub federation_id: String,
    pub amount_grains: u64,
    pub memo: Option<String>,
    #[serde(default)]
    pub totp_code: String,
}

impl fmt::Debug for EcashSendRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashSendRequest")
            .field("federation_id", &self.federation_id)
            .field("amount_grains", &self.amount_grains)
            .field("memo", &self.memo)
            .field("totp_code", &"[REDACTED]")
            .finish()
    }
}

pub async fn send_ecash(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<EcashSendRequest>,
) -> AppResult<(StatusCode, HeaderMap, Json<EcashSendResponse>)> {
    state.rate_limiters.totp.check(ip)?;
    let (actor_user_id, matched_step) =
        verify_owner_live_totp(&state, &session, &store_id, &req.totp_code).await?;
    let network = state.scruple.current_network().await;
    let ip_str = ip.to_string();

    let resp = core_ecash::admin_send_ecash(
        &state.db,
        state.ecash.as_ref(),
        &state.store_locks,
        network,
        &store_id,
        &actor_user_id,
        matched_step,
        &req.federation_id,
        req.amount_grains,
        req.memo.as_deref(),
        Some(&ip_str),
    )
    .await?;

    Ok((StatusCode::CREATED, no_store_headers(), Json(resp)))
}

#[derive(Deserialize)]
pub struct EcashMeltRequest {
    pub federation_id: String,
    pub address: String,
    pub amount_grains: u64,
    #[serde(default)]
    pub speed: EcashMeltSpeed,
    #[serde(default)]
    pub totp_code: String,
}

impl fmt::Debug for EcashMeltRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EcashMeltRequest")
            .field("federation_id", &self.federation_id)
            .field("address", &self.address)
            .field("amount_grains", &self.amount_grains)
            .field("speed", &self.speed)
            .field("totp_code", &"[REDACTED]")
            .finish()
    }
}

pub async fn melt_ecash(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<EcashMeltRequest>,
) -> AppResult<(StatusCode, Json<EcashMeltResponse>)> {
    state.rate_limiters.totp.check(ip)?;
    let (actor_user_id, matched_step) =
        verify_owner_live_totp(&state, &session, &store_id, &req.totp_code).await?;
    let network = state.scruple.current_network().await;
    let ip_str = ip.to_string();

    let resp = core_ecash::admin_melt_ecash(
        &state.db,
        state.ecash.as_ref(),
        &state.store_locks,
        network,
        &store_id,
        &actor_user_id,
        matched_step,
        &req.federation_id,
        &req.address,
        req.amount_grains,
        req.speed,
        Some(&ip_str),
    )
    .await?;

    Ok((StatusCode::CREATED, Json(resp)))
}

#[derive(Debug, Deserialize)]
pub struct EcashMintQuoteRequest {
    pub federation_id: String,
    pub amount_grains: u64,
}

pub async fn create_ecash_mint_quote(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<EcashMintQuoteRequest>,
) -> AppResult<(StatusCode, Json<EcashMintQuoteResponse>)> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    let network = state.scruple.current_network().await;

    let resp = core_ecash::admin_mint_quote(
        &state.db,
        state.ecash.as_ref(),
        network,
        &store_id,
        &req.federation_id,
        req.amount_grains,
    )
    .await?;

    Ok((StatusCode::CREATED, Json(resp)))
}

#[derive(Debug, Deserialize)]
pub struct EcashMintClaimRequest {
    pub federation_id: String,
    pub quote_id: String,
}

pub async fn claim_ecash_mint(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<EcashMintClaimRequest>,
) -> AppResult<Json<EcashMintClaimResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    let network = state.scruple.current_network().await;

    let resp = core_ecash::admin_mint_claim(
        &state.db,
        state.ecash.as_ref(),
        network,
        &store_id,
        &req.federation_id,
        &req.quote_id,
    )
    .await?;

    Ok(Json(resp))
}

#[derive(Debug, Deserialize)]
pub struct EcashFederationActionRequest {
    pub federation_id: String,
}

pub async fn consolidate_ecash(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<EcashFederationActionRequest>,
) -> AppResult<Json<EcashConsolidateResponse>> {
    state.rate_limiters.ecash_admin.check(ip)?;
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    let network = state.scruple.current_network().await;
    let ip_str = ip.to_string();

    let resp = core_ecash::admin_consolidate_ecash(
        &state.db,
        state.ecash.as_ref(),
        &state.store_locks,
        network,
        &store_id,
        &session.user.id,
        &req.federation_id,
        Some(&ip_str),
    )
    .await?;

    Ok(Json(resp))
}

pub async fn migrate_ecash(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    session: AdminSession,
    Path(store_id): Path<String>,
    Json(req): Json<EcashFederationActionRequest>,
) -> AppResult<Json<EcashMigrateResponse>> {
    state.rate_limiters.ecash_admin.check(ip)?;
    require_store_access(&state.db, &session, &store_id, StoreRole::Owner).await?;
    let network = state.scruple.current_network().await;
    let ip_str = ip.to_string();

    let resp = core_ecash::admin_migrate_ecash(
        &state.db,
        state.ecash.as_ref(),
        &state.store_locks,
        network,
        &store_id,
        &session.user.id,
        &req.federation_id,
        Some(&ip_str),
    )
    .await?;

    Ok(Json(resp))
}

pub async fn list_ecash_transactions(
    State(state): State<AppState>,
    session: AdminSession,
    Path(store_id): Path<String>,
) -> AppResult<Json<EcashTransactionsListResponse>> {
    require_store_access(&state.db, &session, &store_id, StoreRole::Viewer).await?;
    let resp = core_ecash::list_store_ecash_transactions(&state.db, &store_id, 200).await?;
    Ok(Json(resp))
}
