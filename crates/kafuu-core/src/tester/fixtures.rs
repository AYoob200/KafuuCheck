//! URL & request fixture builder with path/query substitution and auth headers.

use crate::config::KafuuConfig;
use crate::error::{KafuuError, KafuuResult};
use crate::model::{EndpointMeta, HttpMethod};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Caller-supplied overrides for probing a specific endpoint.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RequestOverrides {
    /// Optional override for `config.server.base_url`.
    pub base_url: Option<String>,
    /// Route path parameter overrides keyed by parameter name.
    pub path_params: BTreeMap<String, String>,
    /// Query string parameter overrides.
    pub query_params: BTreeMap<String, String>,
    /// Extra or overriding HTTP headers.
    pub headers: BTreeMap<String, String>,
    /// Explicit JSON request body override.
    pub body: Option<Value>,
}

/// Fully resolved HTTP request ready for execution by `HttpRunner`.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedRequest {
    /// HTTP verb.
    pub method: HttpMethod,
    /// Fully substituted target URL (including query string if any).
    pub url: String,
    /// Merged request headers.
    pub headers: BTreeMap<String, String>,
    /// Optional JSON request body.
    pub body: Option<Value>,
    /// Ordered `(param_name, resolved_value)` pairs for path parameters.
    pub resolved_path_params: Vec<(String, String)>,
}

/// Resolves URL, path/query parameters, headers, and default body for an endpoint probe.
pub fn prepare_request(
    endpoint: &EndpointMeta,
    config: &KafuuConfig,
    overrides: Option<&RequestOverrides>,
) -> KafuuResult<PreparedRequest> {
    let base_url = overrides
        .and_then(|o| o.base_url.as_deref())
        .unwrap_or(&config.server.base_url)
        .trim_end_matches('/');

    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err(KafuuError::InvalidInput(format!(
            "base_url must start with http:// or https:// (got '{base_url}')"
        )));
    }

    let mut resolved_path_params = Vec::new();
    let mut rendered_segments = Vec::new();

    for seg in endpoint.route_template.split('/').filter(|s| !s.is_empty()) {
        if seg.starts_with('{') && seg.ends_with('}') && seg.len() >= 2 {
            let param_name = &seg[1..seg.len() - 1];
            let raw_val = resolve_path_param(param_name, config, overrides);
            resolved_path_params.push((param_name.to_string(), raw_val.clone()));
            rendered_segments.push(percent_encode(&raw_val));
        } else {
            rendered_segments.push(seg.to_string());
        }
    }

    let path_str = if rendered_segments.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", rendered_segments.join("/"))
    };

    let mut url = format!("{base_url}{path_str}");
    if let Some(ov) = overrides {
        if !ov.query_params.is_empty() {
            let qs: Vec<String> = ov
                .query_params
                .iter()
                .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
                .collect();
            url.push('?');
            url.push_str(&qs.join("&"));
        }
    }

    let mut headers = config.auth.headers.clone();
    if let Some(ov) = overrides {
        for (k, v) in &ov.headers {
            headers.insert(k.clone(), v.clone());
        }
    }

    let body = if let Some(b) = overrides.and_then(|o| o.body.clone()) {
        Some(b)
    } else if matches!(
        endpoint.http_method,
        HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch
    ) {
        Some(serde_json::json!({}))
    } else {
        None
    };

    Ok(PreparedRequest {
        method: endpoint.http_method,
        url,
        headers,
        body,
        resolved_path_params,
    })
}

fn resolve_path_param(
    param_name: &str,
    config: &KafuuConfig,
    overrides: Option<&RequestOverrides>,
) -> String {
    if let Some(ov) = overrides {
        if let Some(val) = ov.path_params.get(param_name) {
            return val.clone();
        }
    }

    if let Some(val) = config.fixtures.params.get(param_name) {
        return val.clone();
    }
    for (k, v) in &config.fixtures.params {
        if k.eq_ignore_ascii_case(param_name) {
            return v.clone();
        }
    }

    let lower = param_name.to_ascii_lowercase();
    if lower.contains("guid") || lower.contains("uuid") || lower == "id" || lower.ends_with("id") {
        "00000000-0000-0000-0000-000000000001".to_string()
    } else if lower.contains("page")
        || lower.contains("count")
        || lower.contains("limit")
        || lower.contains("num")
    {
        "1".to_string()
    } else {
        "sample".to_string()
    }
}

/// Percent-encodes a URL path segment or query component according to RFC 3986 unreserved characters.
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'.' | b'_' | b'~');
        if is_unreserved {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}
