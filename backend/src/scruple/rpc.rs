//! Scruple custom HTTP/1.1 JSON-RPC client.
//!
//! Strictly conforms to upstream `scruple` (`v0.0.2`, `src/rpc.rs`):
//! - `POST / HTTP/1.1`
//! - `Content-Type: application/json`
//! - Explicit `Content-Length` (never `Transfer-Encoding: chunked`)
//! - `Connection: close` (no keep-alive reuse)
//! - Non-JSON-RPC-2.0 body: `{"method":"...","params":{...}}`
//! - Response envelope: `{"ok":true,"result":...}` or `{"ok":false,"error":"..."}` (even on HTTP 200)
//! - Cookie auth via `X-Scruple-Cookie` with automatic disk reload + single retry on HTTP 401.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{CONNECTION, CONTENT_TYPE};
use reqwest::StatusCode;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;
use url::Url;

use crate::error::{AppError, AppResult};
use crate::types::{NodeConnectionConfig, NodeMode};

pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const COOKIE_HEADER_NAME: &str = "X-Scruple-Cookie";

#[derive(Clone)]
pub enum RpcAuth {
    /// Read hex token from disk, cache in memory, and automatically reload + retry once on 401.
    CookieFile(PathBuf),
    /// Static pre-shared token / manual cookie string.
    StaticToken(String),
    /// No authentication header configured.
    None,
}

impl RpcAuth {
    pub fn from_config(config: &NodeConnectionConfig) -> Self {
        let token = config
            .rpc_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let cookie_path = config
            .cookie_path
            .as_ref()
            .filter(|p| !p.as_os_str().is_empty())
            .cloned();

        match config.mode {
            NodeMode::External => {
                if let Some(tok) = token {
                    Self::StaticToken(tok)
                } else if let Some(path) = cookie_path {
                    Self::CookieFile(path)
                } else {
                    Self::None
                }
            }
            NodeMode::Embedded => {
                if let Some(path) = cookie_path {
                    Self::CookieFile(path)
                } else if let Some(tok) = token {
                    Self::StaticToken(tok)
                } else {
                    Self::None
                }
            }
        }
    }
}

impl fmt::Debug for RpcAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CookieFile(path) => f.debug_tuple("CookieFile").field(path).finish(),
            Self::StaticToken(_) => f.write_str("StaticToken([REDACTED])"),
            Self::None => f.write_str("None"),
        }
    }
}

/// Validate and normalize a Scruple node RPC URL (`http://` or `https://`).
pub fn normalize_rpc_url(raw: &str) -> AppResult<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::bad_request(
            "INVALID_RPC_URL",
            "Scruple RPC URL cannot be empty",
        ));
    }

    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };

    let mut url = Url::parse(&with_scheme).map_err(|e| {
        AppError::bad_request("INVALID_RPC_URL", format!("invalid Scruple RPC URL: {e}"))
    })?;

    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(AppError::bad_request(
                "INVALID_RPC_URL",
                format!("unsupported RPC URL scheme {other:?} (expected http or https)"),
            ));
        }
    }

    if url.host_str().is_none() {
        return Err(AppError::bad_request(
            "INVALID_RPC_URL",
            "Scruple RPC URL must include a host",
        ));
    }

    if url.path().is_empty() {
        url.set_path("/");
    }

    Ok(url)
}

#[derive(Serialize)]
struct RpcRequest<'a> {
    method: &'a str,
    params: serde_json::Value,
}

#[derive(Deserialize)]
struct RpcResponse {
    ok: bool,
    #[serde(default)]
    result: Option<serde_json::Value>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Clone)]
pub struct ScrupleRpcClient {
    endpoint: Result<Url, String>,
    auth: RpcAuth,
    cached_cookie: Arc<RwLock<Option<String>>>,
    http: reqwest::Client,
}

impl fmt::Debug for ScrupleRpcClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScrupleRpcClient")
            .field(
                "endpoint",
                &self.endpoint.as_ref().map(|u| {
                    let host = u.host_str().unwrap_or("<unknown>");
                    match u.port() {
                        Some(p) => format!("{}://{host}:{p}{}", u.scheme(), u.path()),
                        None => format!("{}://{host}{}", u.scheme(), u.path()),
                    }
                }),
            )
            .field("auth", &self.auth)
            .finish()
    }
}

impl ScrupleRpcClient {
    pub fn new(config: NodeConnectionConfig) -> Self {
        Self::with_timeouts(config, DEFAULT_CONNECT_TIMEOUT, DEFAULT_REQUEST_TIMEOUT)
    }

    pub fn try_new(config: NodeConnectionConfig) -> AppResult<Self> {
        let url = normalize_rpc_url(&config.rpc_url)?;
        Ok(Self::from_parts(
            Ok(url),
            RpcAuth::from_config(&config),
            DEFAULT_CONNECT_TIMEOUT,
            DEFAULT_REQUEST_TIMEOUT,
        ))
    }

    pub fn with_timeouts(
        config: NodeConnectionConfig,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Self {
        let endpoint = normalize_rpc_url(&config.rpc_url).map_err(|e| e.to_string());
        let auth = RpcAuth::from_config(&config);
        Self::from_parts(endpoint, auth, connect_timeout, request_timeout)
    }

    fn from_parts(
        endpoint: Result<Url, String>,
        auth: RpcAuth,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Self {
        let http = reqwest::Client::builder()
            .http1_only()
            .pool_max_idle_per_host(0)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(connect_timeout)
            .timeout(request_timeout)
            .build()
            .expect("reqwest HTTP/1.1 client builder should not fail");

        Self {
            endpoint,
            auth,
            cached_cookie: Arc::new(RwLock::new(None)),
            http,
        }
    }

    /// Execute a Scruple JSON-RPC method and deserialize its `result` field.
    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> AppResult<T> {
        let url = self
            .endpoint
            .as_ref()
            .map_err(|msg| AppError::bad_request("INVALID_RPC_URL", msg.clone()))?;

        let body_bytes = serde_json::to_vec(&RpcRequest { method, params }).map_err(|e| {
            AppError::Internal(anyhow::anyhow!(
                "failed to serialize Scruple RPC request '{method}': {e}"
            ))
        })?;

        let initial_token = self.resolve_auth_token(false).await?;
        let first_resp = self
            .send_once(url, method, body_bytes.clone(), initial_token.as_deref())
            .await?;

        if first_resp.status() == StatusCode::UNAUTHORIZED {
            if let RpcAuth::CookieFile(ref path) = self.auth {
                tracing::info!(
                    method = method,
                    cookie_path = %path.display(),
                    "Scruple node returned HTTP 401; reloading RPC cookie file and retrying once"
                );
                let refreshed = self.resolve_auth_token(true).await?;
                let retry_resp = self
                    .send_once(url, method, body_bytes, refreshed.as_deref())
                    .await?;
                if retry_resp.status() == StatusCode::UNAUTHORIZED {
                    // Drop stale cached cookie so subsequent requests re-read from disk.
                    *self.cached_cookie.write().await = None;
                }
                return Self::parse_response(method, retry_resp).await;
            }
        }

        Self::parse_response(method, first_resp).await
    }

    async fn resolve_auth_token(&self, force_reload: bool) -> AppResult<Option<String>> {
        match &self.auth {
            RpcAuth::None => Ok(None),
            RpcAuth::StaticToken(tok) => Ok(Some(tok.clone())),
            RpcAuth::CookieFile(path) => {
                if !force_reload {
                    if let Some(cached) = self.cached_cookie.read().await.clone() {
                        return Ok(Some(cached));
                    }
                }
                let fresh = read_cookie_file(path).await?;
                *self.cached_cookie.write().await = Some(fresh.clone());
                Ok(Some(fresh))
            }
        }
    }

    async fn send_once(
        &self,
        url: &Url,
        method: &str,
        body_bytes: Vec<u8>,
        auth_token: Option<&str>,
    ) -> AppResult<reqwest::Response> {
        let mut req = self
            .http
            .post(url.clone())
            .header(CONTENT_TYPE, "application/json")
            .header(CONNECTION, "close")
            .body(body_bytes);

        if let Some(token) = auth_token {
            req = req.header(COOKIE_HEADER_NAME, token);
        }

        req.send().await.map_err(|err| {
            let detail = sanitize_reqwest_error(err);
            tracing::debug!(method = method, error = %detail, "Scruple RPC transport error");
            AppError::service_unavailable(
                "NODE_UNAVAILABLE",
                format!("failed to reach Scruple node: {detail}"),
            )
        })
    }

    async fn parse_response<T: DeserializeOwned>(
        method: &str,
        resp: reqwest::Response,
    ) -> AppResult<T> {
        let status = resp.status();
        let bytes = resp.bytes().await.map_err(|err| {
            AppError::service_unavailable(
                "NODE_UNAVAILABLE",
                format!(
                    "failed to read Scruple RPC response body: {}",
                    sanitize_reqwest_error(err)
                ),
            )
        })?;

        if status == StatusCode::UNAUTHORIZED {
            let detail = extract_rpc_error(&bytes)
                .unwrap_or_else(|| "missing or invalid RPC cookie".to_string());
            return Err(AppError::service_unavailable(
                "NODE_AUTH_FAILED",
                format!("Scruple node rejected RPC authentication (HTTP 401): {detail}"),
            ));
        }

        if !status.is_success() {
            let detail = extract_rpc_error(&bytes).unwrap_or_else(|| {
                status
                    .canonical_reason()
                    .unwrap_or("HTTP error")
                    .to_string()
            });
            return Err(AppError::service_unavailable(
                "NODE_RPC_HTTP_ERROR",
                format!(
                    "Scruple node RPC '{method}' failed with HTTP {}: {detail}",
                    status.as_u16()
                ),
            ));
        }

        let envelope: RpcResponse = serde_json::from_slice(&bytes).map_err(|e| {
            AppError::service_unavailable(
                "NODE_RPC_INVALID_RESPONSE",
                format!("invalid JSON from Scruple node RPC '{method}': {e}"),
            )
        })?;

        if !envelope.ok {
            let msg = envelope
                .error
                .unwrap_or_else(|| "unknown Scruple RPC error".to_string());
            return Err(AppError::service_unavailable(
                "NODE_RPC_ERROR",
                format!("Scruple RPC '{method}' error: {msg}"),
            ));
        }

        let result_val = envelope.result.unwrap_or(serde_json::Value::Null);
        serde_json::from_value(result_val).map_err(|e| {
            AppError::service_unavailable(
                "NODE_RPC_INVALID_RESPONSE",
                format!("unexpected result schema for Scruple RPC '{method}': {e}"),
            )
        })
    }
}

async fn read_cookie_file(path: &Path) -> AppResult<String> {
    let raw = tokio::fs::read_to_string(path).await.map_err(|e| {
        AppError::service_unavailable(
            "NODE_COOKIE_UNAVAILABLE",
            format!(
                "failed to read Scruple RPC cookie file '{}': {e}",
                path.display()
            ),
        )
    })?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::service_unavailable(
            "NODE_COOKIE_UNAVAILABLE",
            format!("Scruple RPC cookie file '{}' is empty", path.display()),
        ));
    }
    Ok(trimmed.to_string())
}

fn extract_rpc_error(body: &[u8]) -> Option<String> {
    serde_json::from_slice::<RpcResponse>(body)
        .ok()
        .and_then(|r| r.error)
        .filter(|s| !s.trim().is_empty())
}

fn sanitize_reqwest_error(err: reqwest::Error) -> String {
    if err.is_timeout() {
        "request timed out".to_string()
    } else if err.is_connect() {
        "connection refused or unreachable".to_string()
    } else {
        err.without_url().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::TcpListener;

    use crate::types::ScrupleNetwork;

    #[derive(Debug)]
    struct CapturedHttpRequest {
        request_line: String,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    }

    async fn read_raw_http_request(stream: &mut tokio::net::TcpStream) -> CapturedHttpRequest {
        let mut reader = BufReader::new(stream);
        let mut request_line = String::new();
        reader.read_line(&mut request_line).await.unwrap();

        let mut headers = Vec::new();
        let mut content_length: usize = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.unwrap();
            if line == "\r\n" || line == "\n" || line.is_empty() {
                break;
            }
            let (k, v) = line.split_once(':').expect("header colon");
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().expect("numeric content-length");
            }
            headers.push((key, val));
        }

        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body).await.unwrap();
        }

        CapturedHttpRequest {
            request_line,
            headers,
            body,
        }
    }

    async fn write_raw_http_response(
        stream: &mut tokio::net::TcpStream,
        status: &str,
        json_body: &str,
    ) {
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{json_body}",
            json_body.len()
        );
        stream.write_all(resp.as_bytes()).await.unwrap();
        stream.flush().await.unwrap();
    }

    #[tokio::test]
    async fn enforces_scruple_http11_wire_protocol_and_redacts_secrets() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let req = read_raw_http_request(&mut socket).await;
            write_raw_http_response(&mut socket, "200 OK", r#"{"ok":true,"result":{"pong":42}}"#)
                .await;
            req
        });

        let secret_token = "deadbeef0123456789abcdef0123456789abcdef0123456789abcdef01234567";
        let cfg = NodeConnectionConfig {
            mode: NodeMode::External,
            rpc_url: format!("http://{addr}"),
            cookie_path: None,
            rpc_token: Some(secret_token.to_string()),
            network: ScrupleNetwork::Devnet,
        };
        let client = ScrupleRpcClient::new(cfg);

        // Debug representation must never leak static token.
        let dbg = format!("{client:?}");
        assert!(
            !dbg.contains(secret_token),
            "Debug output leaked secret token: {dbg}"
        );
        assert!(dbg.contains("REDACTED"));

        let res: serde_json::Value = client
            .call("info", serde_json::json!({}))
            .await
            .expect("rpc call succeeds");
        assert_eq!(res["pong"], 42);

        let captured = server.await.unwrap();
        assert_eq!(captured.request_line.trim(), "POST / HTTP/1.1");

        // Must have exactly ONE content-length header and ZERO transfer-encoding headers.
        let cl_headers: Vec<_> = captured
            .headers
            .iter()
            .filter(|(k, _)| k == "content-length")
            .collect();
        assert_eq!(
            cl_headers.len(),
            1,
            "expected exactly 1 content-length header"
        );
        assert_eq!(cl_headers[0].1, captured.body.len().to_string());
        assert!(
            !captured
                .headers
                .iter()
                .any(|(k, _)| k == "transfer-encoding"),
            "Transfer-Encoding must never be sent to scruple node"
        );

        // Must send Content-Type: application/json, Connection: close, X-Scruple-Cookie.
        assert!(captured
            .headers
            .iter()
            .any(|(k, v)| k == "content-type" && v == "application/json"));
        assert!(captured
            .headers
            .iter()
            .any(|(k, v)| k == "connection" && v.eq_ignore_ascii_case("close")));
        assert!(captured
            .headers
            .iter()
            .any(|(k, v)| k == "x-scruple-cookie" && v == secret_token));

        // Body must be Scruple's non-JSON-RPC-2.0 shape: {"method":"info","params":{}}.
        let body_json: serde_json::Value = serde_json::from_slice(&captured.body).unwrap();
        assert_eq!(body_json["method"], "info");
        assert_eq!(body_json["params"], serde_json::json!({}));
        assert!(body_json.get("jsonrpc").is_none());
        assert!(body_json.get("id").is_none());
    }

    #[tokio::test]
    async fn reloads_cookie_file_and_retries_once_on_401() {
        let dir = tempfile::tempdir().unwrap();
        let cookie_path = dir.path().join(".cookie");
        let old_cookie = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let new_cookie = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        std::fs::write(&cookie_path, format!("{old_cookie}\n")).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_cookie = Arc::new(RwLock::new(old_cookie.to_string()));
        let req_count = Arc::new(AtomicUsize::new(0));

        let expected_clone = Arc::clone(&expected_cookie);
        let req_count_clone = Arc::clone(&req_count);
        let server = tokio::spawn(async move {
            // Serve 3 requests:
            // 1. Succeeds with old_cookie (populates cache)
            // 2. Returns 401 when node restarted with new_cookie
            // 3. Succeeds on automatic retry after client re-reads cookie file
            for _ in 0..3 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let req = read_raw_http_request(&mut socket).await;
                req_count_clone.fetch_add(1, Ordering::SeqCst);

                let got = req
                    .headers
                    .iter()
                    .find(|(k, _)| k == "x-scruple-cookie")
                    .map(|(_, v)| v.as_str())
                    .unwrap_or("");
                let want = expected_clone.read().await.clone();

                if got == want {
                    write_raw_http_response(
                        &mut socket,
                        "200 OK",
                        r#"{"ok":true,"result":{"ok_call":true}}"#,
                    )
                    .await;
                } else {
                    write_raw_http_response(
                        &mut socket,
                        "401 Unauthorized",
                        r#"{"ok":false,"error":"unauthorized: missing or invalid RPC cookie"}"#,
                    )
                    .await;
                }
            }
        });

        let cfg = NodeConnectionConfig {
            mode: NodeMode::Embedded,
            rpc_url: format!("http://{addr}"),
            cookie_path: Some(cookie_path.clone()),
            rpc_token: None,
            network: ScrupleNetwork::Devnet,
        };
        let client = ScrupleRpcClient::new(cfg);

        // Call #1 succeeds and caches old_cookie.
        let r1: serde_json::Value = client.call("info", serde_json::json!({})).await.unwrap();
        assert_eq!(r1["ok_call"], true);
        assert_eq!(req_count.load(Ordering::SeqCst), 1);

        // Simulate scruple node restart rotating .cookie on disk and in server memory.
        *expected_cookie.write().await = new_cookie.to_string();
        std::fs::write(&cookie_path, format!("{new_cookie}\n")).unwrap();

        // Call #2 hits 401 with cached old_cookie, reloads .cookie, retries once with new_cookie, and succeeds!
        let r2: serde_json::Value = client.call("info", serde_json::json!({})).await.unwrap();
        assert_eq!(r2["ok_call"], true);
        assert_eq!(req_count.load(Ordering::SeqCst), 3);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn handles_ok_false_on_http_200_and_persistent_401() {
        let dir = tempfile::tempdir().unwrap();
        let cookie_path = dir.path().join(".cookie");
        std::fs::write(
            &cookie_path,
            "1111111111111111111111111111111111111111111111111111111111111111",
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            // Request 1: HTTP 200 with ok: false
            let (mut s1, _) = listener.accept().await.unwrap();
            let _ = read_raw_http_request(&mut s1).await;
            write_raw_http_response(
                &mut s1,
                "200 OK",
                r#"{"ok":false,"error":"unknown RPC method: bogus"}"#,
            )
            .await;

            // Requests 2 & 3: persistent 401 (initial + single retry, then stop)
            for _ in 0..2 {
                let (mut s, _) = listener.accept().await.unwrap();
                let _ = read_raw_http_request(&mut s).await;
                write_raw_http_response(
                    &mut s,
                    "401 Unauthorized",
                    r#"{"ok":false,"error":"unauthorized: missing or invalid RPC cookie"}"#,
                )
                .await;
            }
        });

        let cfg = NodeConnectionConfig {
            mode: NodeMode::Embedded,
            rpc_url: format!("http://{addr}"),
            cookie_path: Some(cookie_path),
            rpc_token: None,
            network: ScrupleNetwork::Devnet,
        };
        let client = ScrupleRpcClient::new(cfg);

        // HTTP 200 with {"ok":false,"error":"..."} must return NODE_RPC_ERROR
        let err1 = client
            .call::<serde_json::Value>("bogus", serde_json::json!({}))
            .await
            .unwrap_err();
        match err1 {
            AppError::ServiceUnavailable { code, message } => {
                assert_eq!(code, "NODE_RPC_ERROR");
                assert!(message.contains("unknown RPC method: bogus"));
            }
            other => panic!("expected NODE_RPC_ERROR, got {other:?}"),
        }

        // Persistent 401 retries once and then fails cleanly with NODE_AUTH_FAILED
        let err2 = client
            .call::<serde_json::Value>("info", serde_json::json!({}))
            .await
            .unwrap_err();
        match err2 {
            AppError::ServiceUnavailable { code, .. } => {
                assert_eq!(code, "NODE_AUTH_FAILED");
            }
            other => panic!("expected NODE_AUTH_FAILED, got {other:?}"),
        }

        server.await.unwrap();
    }

    #[test]
    fn normalize_rpc_url_validation() {
        assert_eq!(
            normalize_rpc_url("127.0.0.1:18332").unwrap().as_str(),
            "http://127.0.0.1:18332/"
        );
        assert_eq!(
            normalize_rpc_url("http://scruple-node:18332")
                .unwrap()
                .as_str(),
            "http://scruple-node:18332/"
        );
        assert_eq!(
            normalize_rpc_url("https://node.example.com/rpc")
                .unwrap()
                .as_str(),
            "https://node.example.com/rpc"
        );
        assert!(normalize_rpc_url("").is_err());
        assert!(normalize_rpc_url("ftp://127.0.0.1:18332").is_err());
    }
}
