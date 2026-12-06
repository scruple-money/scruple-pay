use axum::extract::{FromRequestParts, Path};
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use axum::http::Method;
use sqlx::SqlitePool;

use crate::api::AppState;
use crate::auth::crypto::{constant_time_eq, sha256_hex};
use crate::auth::scopes::has_scope;
use crate::auth::session::{extract_csrf_header, extract_session_cookie};
use crate::db::models::{ApiKeyRow, SessionRow, UserRow};
use crate::db::repo;
use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StoreRole {
    Viewer = 1,
    Manager = 2,
    Owner = 3,
}

impl StoreRole {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "viewer" => Some(Self::Viewer),
            "manager" => Some(Self::Manager),
            "owner" => Some(Self::Owner),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AdminSession {
    pub session: SessionRow,
    pub user: UserRow,
}

impl AdminSession {
    pub fn is_global_admin(&self) -> bool {
        self.user.role == "admin"
    }
}

impl FromRequestParts<AppState> for AdminSession {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let raw_token = extract_session_cookie(&parts.headers)
            .ok_or_else(|| AppError::unauthorized("UNAUTHORIZED", "Authentication required"))?;
        let token_hash = sha256_hex(&raw_token);
        let (session, user) = repo::get_valid_session_with_user(&state.db, &token_hash)
            .await?
            .ok_or_else(|| {
                AppError::unauthorized("UNAUTHORIZED", "Session is invalid or expired")
            })?;

        if is_mutating_method(&parts.method) {
            let csrf = extract_csrf_header(&parts.headers).ok_or_else(|| {
                AppError::forbidden("INVALID_CSRF_TOKEN", "Missing X-CSRF-Token header")
            })?;
            if !constant_time_eq(csrf, &session.csrf_token) {
                return Err(AppError::forbidden(
                    "INVALID_CSRF_TOKEN",
                    "Invalid X-CSRF-Token header",
                ));
            }
        }

        Ok(Self { session, user })
    }
}

#[derive(Debug, Clone)]
pub struct GlobalAdmin(pub AdminSession);

impl FromRequestParts<AppState> for GlobalAdmin {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let admin = AdminSession::from_request_parts(parts, state).await?;
        if !admin.is_global_admin() {
            return Err(AppError::forbidden(
                "ADMIN_REQUIRED",
                "Global administrator privileges are required",
            ));
        }
        Ok(Self(admin))
    }
}

#[derive(Debug, Clone)]
pub struct AuthenticatedApiKey {
    pub row: ApiKeyRow,
    pub scopes: Vec<String>,
}

/// Authenticate a `Bearer sp_...` API key from the `Authorization` header.
pub async fn authenticate_bearer_api_key(
    db: &SqlitePool,
    headers: &axum::http::HeaderMap,
) -> AppResult<AuthenticatedApiKey> {
    let auth_header = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| {
            AppError::unauthorized("UNAUTHORIZED", "Missing Authorization Bearer token")
        })?;

    let token = auth_header
        .strip_prefix("Bearer ")
        .or_else(|| auth_header.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AppError::unauthorized(
                "UNAUTHORIZED",
                "Authorization header must use Bearer scheme",
            )
        })?;

    if !token.starts_with("sp_") {
        return Err(AppError::unauthorized(
            "INVALID_API_KEY",
            "Invalid API key format",
        ));
    }

    let hash = sha256_hex(token);
    let key_row = repo::get_active_api_key_by_hash(db, &hash)
        .await?
        .ok_or_else(|| {
            AppError::unauthorized("INVALID_API_KEY", "API key is invalid or revoked")
        })?;

    if !constant_time_eq(&hash, &key_row.key_hash) {
        return Err(AppError::unauthorized(
            "INVALID_API_KEY",
            "API key verification failed",
        ));
    }

    let scopes: Vec<String> = serde_json::from_str(&key_row.scopes_json).unwrap_or_default();
    let _ = repo::touch_api_key_last_used(db, &key_row.id).await;

    Ok(AuthenticatedApiKey {
        row: key_row,
        scopes,
    })
}

/// Verify that `session` has at least `min_role` on `store_id` (or is a global admin).
pub async fn require_store_access(
    db: &SqlitePool,
    session: &AdminSession,
    store_id: &str,
    min_role: StoreRole,
) -> AppResult<()> {
    // Ensure store exists first for global admins too so 404 is clear.
    let store = repo::get_store_by_id(db, store_id).await?;
    if store.is_none() {
        return Err(AppError::not_found("STORE_NOT_FOUND", "Store not found"));
    }

    if session.is_global_admin() {
        return Ok(());
    }

    let membership = repo::get_store_member(db, store_id, &session.user.id)
        .await?
        .ok_or_else(|| {
            AppError::forbidden(
                "STORE_ACCESS_DENIED",
                "You do not have access to this store",
            )
        })?;

    let actual = StoreRole::parse(&membership.role).unwrap_or(StoreRole::Viewer);
    if actual < min_role {
        return Err(AppError::forbidden(
            "INSUFFICIENT_STORE_ROLE",
            "Your store role does not permit this action",
        ));
    }

    Ok(())
}

/// Caller identity for `/api/v1/stores/{store_id}/*` endpoints: either a scoped Bearer API key
/// or an authenticated admin/member session (with CSRF checked on mutating methods).
#[derive(Debug, Clone)]
pub enum MerchantCaller {
    ApiKey(AuthenticatedApiKey),
    Session(AdminSession),
}

impl MerchantCaller {
    pub async fn authorize_store(
        &self,
        db: &SqlitePool,
        store_id: &str,
        required_scope: &str,
        min_session_role: StoreRole,
    ) -> AppResult<()> {
        match self {
            Self::ApiKey(key) => {
                if key.row.store_id != store_id {
                    return Err(AppError::forbidden(
                        "STORE_SCOPE_MISMATCH",
                        "API key is not authorized for this store",
                    ));
                }
                if !has_scope(&key.scopes, required_scope) {
                    return Err(AppError::forbidden(
                        "INSUFFICIENT_SCOPE",
                        format!("API key is missing required scope {required_scope:?}"),
                    ));
                }
                // Verify store exists.
                if repo::get_store_by_id(db, store_id).await?.is_none() {
                    return Err(AppError::not_found("STORE_NOT_FOUND", "Store not found"));
                }
                Ok(())
            }
            Self::Session(session) => {
                require_store_access(db, session, store_id, min_session_role).await
            }
        }
    }
}

impl FromRequestParts<AppState> for MerchantCaller {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if parts.headers.contains_key(AUTHORIZATION) {
            let key = authenticate_bearer_api_key(&state.db, &parts.headers).await?;
            return Ok(Self::ApiKey(key));
        }
        let session = AdminSession::from_request_parts(parts, state).await?;
        Ok(Self::Session(session))
    }
}

pub fn is_mutating_method(method: &Method) -> bool {
    matches!(
        *method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    )
}

#[allow(dead_code)]
pub fn extract_path_id(path: Path<String>) -> String {
    path.0
}
