//! Single-shot interactive HTTP executor.

use crate::config::UndocumentedFieldPolicy;
use crate::error::{KafuuError, KafuuResult};
use crate::evaluator::diff::evaluate_contract_diff;
use crate::model::{
    AuthPreset, BodyPayload, EndpointMeta, ExpectedContract, FunctionMap, HttpExecutionResult,
    InteractiveRequest, RequestEcho,
};
use crate::tester::curl_builder::build_curl_command;
use crate::tester::flow_tracer::project_live_flow_trace_with_headers;
use serde_json::Value;
use std::collections::hash_map::RandomState;
use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_BODY_PREVIEW_BYTES: usize = 64 * 1024;
static TRACE_COUNTER: AtomicU64 = AtomicU64::new(1);

fn generate_w3c_trace_ids() -> (String, String) {
    let seq = TRACE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos());
    let mut h1 = RandomState::new().build_hasher();
    h1.write_u128(nanos);
    h1.write_u64(seq);
    let hi = h1.finish().max(1);

    let mut h2 = RandomState::new().build_hasher();
    h2.write_u64(hi ^ seq.rotate_left(17));
    h2.write_u128(nanos.rotate_right(13));
    let lo = h2.finish().max(1);

    let mut h3 = RandomState::new().build_hasher();
    h3.write_u64(hi ^ lo);
    let span = h3.finish().max(1);

    (format!("{hi:016x}{lo:016x}"), format!("{span:016x}"))
}

/// Executes a single-shot interactive HTTP request against `base_url` with contract diffing and live flow trace.
#[allow(clippy::too_many_arguments)]
pub async fn execute_interactive_request(
    execution_id: u64,
    req: &InteractiveRequest,
    endpoint: &EndpointMeta,
    base_url: &str,
    timeout_ms: u64,
    config_headers: &BTreeMap<String, String>,
    expected_contract: Option<&ExpectedContract>,
    map: Option<&FunctionMap>,
) -> KafuuResult<HttpExecutionResult> {
    let effective_base = req
        .base_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(base_url)
        .trim_end_matches('/');

    let resolved_path = resolve_route_template(&endpoint.route_template, &req.path_params);
    let mut url_str = format!("{effective_base}/{}", resolved_path.trim_start_matches('/'));

    let mut query_pairs: Vec<(String, String)> = req
        .query_params
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if let AuthPreset::ApiKey {
        name,
        value,
        in_query: true,
    } = &req.auth
    {
        query_pairs.push((name.clone(), value.clone()));
    }
    if !query_pairs.is_empty() {
        let qs = query_pairs
            .iter()
            .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
            .collect::<Vec<_>>()
            .join("&");
        url_str.push('?');
        url_str.push_str(&qs);
    }

    let mut headers = config_headers.clone();
    for (k, v) in &req.headers {
        headers.insert(k.clone(), v.clone());
    }
    match &req.auth {
        AuthPreset::None => {}
        AuthPreset::Bearer { token } => {
            headers.insert("Authorization".to_string(), format!("Bearer {token}"));
        }
        AuthPreset::ApiKey {
            name,
            value,
            in_query: false,
        } => {
            headers.insert(name.clone(), value.clone());
        }
        AuthPreset::ApiKey { in_query: true, .. } => {}
        AuthPreset::Basic { username, password } => {
            let encoded = base64_encode(format!("{username}:{password}").as_bytes());
            headers.insert("Authorization".to_string(), format!("Basic {encoded}"));
        }
    }

    let (body_bytes, body_preview) = match &req.body {
        BodyPayload::None => (None, None),
        BodyPayload::Json { value } => {
            headers
                .entry("Content-Type".to_string())
                .or_insert_with(|| "application/json".to_string());
            let txt = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
            (Some(txt.as_bytes().to_vec()), Some(txt))
        }
        BodyPayload::FormUrlEncoded { fields } => {
            headers
                .entry("Content-Type".to_string())
                .or_insert_with(|| "application/x-www-form-urlencoded".to_string());
            let encoded = fields
                .iter()
                .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
                .collect::<Vec<_>>()
                .join("&");
            (Some(encoded.as_bytes().to_vec()), Some(encoded))
        }
        BodyPayload::Raw { content_type, text } => {
            headers.insert("Content-Type".to_string(), content_type.clone());
            (Some(text.as_bytes().to_vec()), Some(text.clone()))
        }
    };

    let (trace_id, span_id) = generate_w3c_trace_ids();
    let has_traceparent = headers
        .keys()
        .any(|k| k.eq_ignore_ascii_case("traceparent"));
    if !has_traceparent {
        headers.insert(
            "traceparent".to_string(),
            format!("00-{trace_id}-{span_id}-01"),
        );
    }
    let has_kafuu_trace = headers
        .keys()
        .any(|k| k.eq_ignore_ascii_case("x-kafuu-trace-id"));
    if !has_kafuu_trace {
        headers.insert("X-Kafuu-Trace-Id".to_string(), trace_id.clone());
    }

    let echo = RequestEcho {
        method: endpoint.http_method,
        final_url: url_str.clone(),
        headers: headers.clone(),
        body_preview,
    };
    let curl_command = build_curl_command(&echo, req.mask_secrets_in_curl);

    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .build()
        .map_err(|e| KafuuError::HttpProbe {
            url: url_str.clone(),
            reason: format!("failed to build HTTP client: {e}"),
        })?;

    let method = reqwest::Method::from_bytes(endpoint.http_method.as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);
    let mut builder = client.request(method, &url_str);
    for (k, v) in &headers {
        builder = builder.header(k, v);
    }
    if let Some(bytes) = body_bytes {
        builder = builder.body(bytes);
    }

    let started = Instant::now();
    let resp = builder.send().await.map_err(|e| KafuuError::HttpProbe {
        url: url_str.clone(),
        reason: e.to_string(),
    })?;
    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;

    let status = resp.status();
    let status_code = status.as_u16();
    let status_text = status.canonical_reason().unwrap_or("").to_string();

    let mut response_headers = BTreeMap::new();
    for (k, v) in resp.headers() {
        response_headers.insert(
            k.as_str().to_lowercase(),
            v.to_str().unwrap_or("<binary>").to_string(),
        );
    }
    let content_type = response_headers.get("content-type").cloned();

    let raw_bytes = resp.bytes().await.map_err(|e| KafuuError::HttpProbe {
        url: url_str.clone(),
        reason: e.to_string(),
    })?;
    let payload_bytes = raw_bytes.len();

    let preview_slice = if raw_bytes.len() > MAX_BODY_PREVIEW_BYTES {
        &raw_bytes[..MAX_BODY_PREVIEW_BYTES]
    } else {
        &raw_bytes[..]
    };
    let raw_body_preview = String::from_utf8_lossy(preview_slice).to_string();

    let response_body = if raw_bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&raw_bytes)
            .unwrap_or_else(|_| Value::String(raw_body_preview.clone()))
    };

    let contract_diff = if req.validate_contract {
        Some(evaluate_contract_diff(
            status_code,
            &response_body,
            expected_contract,
            UndocumentedFieldPolicy::Warn,
        )?)
    } else {
        None
    };

    let flow_trace = if req.trace_data_flow {
        map.map(|m| {
            let mut trace = project_live_flow_trace_with_headers(
                req,
                status_code,
                &response_body,
                &raw_body_preview,
                m,
                Some(duration_ms),
                &response_headers,
            );
            trace.trace_id = Some(trace_id.clone());
            trace
        })
    } else {
        None
    };

    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    Ok(HttpExecutionResult {
        execution_id,
        endpoint_id: endpoint.endpoint_id.clone(),
        timestamp_ms,
        request_echo: echo,
        curl_command,
        status_code,
        status_text,
        duration_ms,
        payload_bytes,
        content_type,
        response_headers,
        response_body,
        raw_body_preview,
        contract_diff,
        flow_trace,
    })
}

fn resolve_route_template(template: &str, path_params: &BTreeMap<String, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in path_params {
        let encoded = url_encode(v);
        // Replace `{k}`, `{k:constraint}`, or `:k`
        while let Some(start) = out.find(&format!("{{{k}")) {
            if let Some(rel_end) = out[start..].find('}') {
                let token = &out[start..=start + rel_end];
                if token == format!("{{{k}}}") || token.starts_with(&format!("{{{k}:")) {
                    out.replace_range(start..=start + rel_end, &encoded);
                    continue;
                }
            }
            break;
        }
        out = out.replace(&format!(":{k}"), &encoded);
    }
    out
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
