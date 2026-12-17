//! Authentication middleware and read-only policy guard for shared Cloudflare Quick Tunnel sessions.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::sync::Arc;
use tokio::sync::RwLock;

const SHARE_COOKIE_NAME: &str = "kafuu_share_token";

/// Origin classification for incoming HTTP/WebSocket/RPC requests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RequestOrigin {
    /// Request originated from loopback (`localhost`, `127.0.0.1`, `[::1]`) or stdio.
    #[default]
    Local,
    /// Request arrived via a non-loopback host or proxy/tunnel forwarding headers.
    Remote,
}

/// Active sharing security policy enforced by `share_auth_middleware` and `RpcSession`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharePolicy {
    /// Active access token/PIN required for remote visitors (`None` disables token check).
    pub token: Option<String>,
    /// Whether remote guests are restricted to read-only operations.
    pub read_only: bool,
}

/// Generates a 24-character URL-safe alphanumeric access token using OS randomness.
pub fn generate_share_token() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut bytes = [0u8; 24];
    if getrandom::getrandom(&mut bytes).is_err() {
        // Fallback only if OS entropy fails; still avoids predictable constants.
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        for (idx, b) in bytes.iter_mut().enumerate() {
            *b = ((nanos >> ((idx % 16) * 4)) & 0xFF) as u8;
        }
    }
    bytes
        .iter()
        .map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char)
        .collect()
}

/// Constant-time byte slice equality check.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Classifies whether an HTTP request originated locally or from a remote tunnel/proxy.
pub fn classify_request_origin(headers: &HeaderMap) -> RequestOrigin {
    if headers.contains_key("cf-connecting-ip") || headers.contains_key("x-forwarded-for") {
        return RequestOrigin::Remote;
    }

    let Some(host_val) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return RequestOrigin::Local;
    };

    let host_only = strip_host_port(host_val.trim());
    if host_only.eq_ignore_ascii_case("localhost")
        || host_only == "127.0.0.1"
        || host_only == "::1"
        || host_only == "[::1]"
    {
        RequestOrigin::Local
    } else {
        RequestOrigin::Remote
    }
}

fn strip_host_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        if let Some(end) = rest.find(']') {
            return &rest[..end];
        }
    }
    match host.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => host,
    }
}

/// Axum middleware that classifies request origin and enforces share token authentication.
pub async fn share_auth_middleware(
    State(policy_lock): State<Arc<RwLock<SharePolicy>>>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let origin = classify_request_origin(req.headers());
    req.extensions_mut().insert(origin);

    let path = req.uri().path().to_string();
    if path == "/health" || origin == RequestOrigin::Local {
        return next.run(req).await;
    }

    let policy = policy_lock.read().await.clone();
    let Some(expected_token) = policy.token else {
        return next.run(req).await;
    };

    if has_valid_header_or_cookie(req.headers(), &expected_token) {
        return next.run(req).await;
    }

    if let Some(query) = req.uri().query() {
        if let Some(query_token) = extract_query_param(query, "token") {
            if constant_time_eq(query_token.as_bytes(), expected_token.as_bytes()) {
                let redirect_target = strip_token_from_query(&path, query);
                let cookie =
                    format!("{SHARE_COOKIE_NAME}={expected_token}; Path=/; HttpOnly; SameSite=Lax");
                return (
                    StatusCode::FOUND,
                    [
                        (header::LOCATION, redirect_target),
                        (header::SET_COOKIE, cookie),
                    ],
                )
                    .into_response();
            }
        }
    }

    if path == "/rpc" || path == "/ws" {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"unauthorized","message":"Valid KafuuCheck share token required"}"#,
        )
            .into_response();
    }

    (
        StatusCode::UNAUTHORIZED,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        PIN_UNLOCK_HTML,
    )
        .into_response()
}

fn has_valid_header_or_cookie(headers: &HeaderMap, expected_token: &str) -> bool {
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(bearer) = auth.strip_prefix("Bearer ") {
            if constant_time_eq(bearer.trim().as_bytes(), expected_token.as_bytes()) {
                return true;
            }
        }
    }

    if let Some(header_tok) = headers.get("x-kafuu-token").and_then(|v| v.to_str().ok()) {
        if constant_time_eq(header_tok.trim().as_bytes(), expected_token.as_bytes()) {
            return true;
        }
    }

    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for part in cookie_hdr.split(';') {
            let trimmed = part.trim();
            if let Some((name, val)) = trimmed.split_once('=') {
                if name.trim() == SHARE_COOKIE_NAME
                    && constant_time_eq(val.trim().as_bytes(), expected_token.as_bytes())
                {
                    return true;
                }
            }
        }
    }

    false
}

fn extract_query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

fn strip_token_from_query(path: &str, query: &str) -> String {
    let remaining: Vec<&str> = query
        .split('&')
        .filter(|pair| !pair.is_empty() && !pair.starts_with("token="))
        .collect();
    if remaining.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{}", remaining.join("&"))
    }
}

const PIN_UNLOCK_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>KafuuCheck — Share Access Required</title>
  <style>
    body { margin: 0; font-family: system-ui, -apple-system, sans-serif; background: #0f172a; color: #e2e8f0; display: grid; place-items: center; min-height: 100vh; }
    .card { background: #1e293b; border: 1px solid #334155; border-radius: 12px; padding: 28px; width: min(380px, 90vw); box-shadow: 0 20px 50px rgba(0,0,0,0.4); }
    h1 { margin: 0 0 8px; font-size: 1.2rem; }
    p { margin: 0 0 18px; color: #94a3b8; font-size: 0.92rem; line-height: 1.45; }
    input { width: 100%; box-sizing: border-box; padding: 10px 12px; border-radius: 8px; border: 1px solid #475569; background: #0f172a; color: #f8fafc; font-size: 0.95rem; margin-bottom: 12px; }
    button { width: 100%; padding: 10px 14px; border: 0; border-radius: 8px; background: #38bdf8; color: #0f172a; font-weight: 600; font-size: 0.95rem; cursor: pointer; }
    button:hover { background: #7dd3fc; }
  </style>
</head>
<body>
  <form class="card" method="GET" action="/">
    <h1>KafuuCheck Shared Session</h1>
    <p>Enter the temporary access token provided by the session host to open KafuuCheck Studio.</p>
    <input type="password" name="token" placeholder="Access Token / PIN" required autofocus />
    <button type="submit">Unlock Studio</button>
  </form>
</body>
</html>"#;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn generates_24_char_alphanumeric_token() {
        let tok = generate_share_token();
        assert_eq!(tok.len(), 24);
        assert!(tok.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn classifies_local_and_remote_origins() {
        let mut local_headers = HeaderMap::new();
        local_headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7070"));
        assert_eq!(
            classify_request_origin(&local_headers),
            RequestOrigin::Local
        );

        let mut localhost_headers = HeaderMap::new();
        localhost_headers.insert(header::HOST, HeaderValue::from_static("localhost:7070"));
        assert_eq!(
            classify_request_origin(&localhost_headers),
            RequestOrigin::Local
        );

        let mut remote_headers = HeaderMap::new();
        remote_headers.insert(
            header::HOST,
            HeaderValue::from_static("bright-fox.trycloudflare.com"),
        );
        assert_eq!(
            classify_request_origin(&remote_headers),
            RequestOrigin::Remote
        );

        let mut cf_headers = HeaderMap::new();
        cf_headers.insert(header::HOST, HeaderValue::from_static("127.0.0.1:7070"));
        cf_headers.insert("cf-connecting-ip", HeaderValue::from_static("203.0.113.5"));
        assert_eq!(classify_request_origin(&cf_headers), RequestOrigin::Remote);
    }

    #[test]
    fn constant_time_equality_works() {
        assert!(constant_time_eq(b"abc123", b"abc123"));
        assert!(!constant_time_eq(b"abc123", b"abc124"));
        assert!(!constant_time_eq(b"abc123", b"abc12"));
    }
}
