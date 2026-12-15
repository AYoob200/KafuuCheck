//! Safe, opt-in, route-excluded sequential edge-case fuzzer and leak detector.

use crate::config::KafuuConfig;
use crate::error::{KafuuError, KafuuResult};
use crate::model::{EdgeCaseProbeOutcome, EndpointMeta, HttpMethod};
use crate::tester::fixtures::PreparedRequest;
use crate::tester::http_runner::HttpRunner;
use globset::{Glob, GlobSetBuilder};
use regex::Regex;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, CONTENT_TYPE};

const DOTNET_STACK_REGEX: &str = r"(?m)^\s+at\s+[\w.<>]+\(.*\)\s+in\s+.*:line\s+\d+";
const NODE_STACK_REGEX: &str = r"(?m)^\s+at\s+\S+\s+\(.*\.(ts|js):\d+:\d+\)";

/// Enforces the three safety gates for edge-case fuzzing.
///
/// Returns `Ok(None)` when fuzzing is permitted, or `Ok(Some(skip_reason))` when skipped.
pub fn check_fuzz_eligibility(
    endpoint: &EndpointMeta,
    config: &KafuuConfig,
    include_edge_fuzz_override: Option<bool>,
) -> KafuuResult<Option<String>> {
    let enabled = include_edge_fuzz_override.unwrap_or(config.testing.enable_edge_fuzzing);
    if !enabled {
        return Ok(Some("edge-case fuzzing disabled".to_string()));
    }

    if endpoint.http_method.is_mutating() && !config.testing.allow_mutating_fuzz {
        return Ok(Some(format!(
            "mutating method {} skipped (allow_mutating_fuzz = false)",
            endpoint.http_method
        )));
    }

    if !config.testing.exclude_fuzz_routes.is_empty() {
        let mut builder = GlobSetBuilder::new();
        for pattern in &config.testing.exclude_fuzz_routes {
            let glob = Glob::new(pattern).map_err(|e| {
                KafuuError::Config(format!(
                    "invalid testing.exclude_fuzz_routes glob '{pattern}': {e}"
                ))
            })?;
            builder.add(glob);
        }
        let glob_set = builder
            .build()
            .map_err(|e| KafuuError::Config(format!("failed to build exclude_fuzz_routes: {e}")))?;

        if glob_set.is_match(&endpoint.route_template)
            || glob_set.is_match(&endpoint.canonical_route)
        {
            return Ok(Some("route matched exclude_fuzz_routes".to_string()));
        }
    }

    Ok(None)
}

/// Runs sequential (`concurrency = 1`) edge-case probes against an eligible endpoint.
pub async fn run_edge_case_probes(
    runner: &HttpRunner,
    endpoint: &EndpointMeta,
    prepared: &PreparedRequest,
    config: &KafuuConfig,
    include_edge_fuzz_override: Option<bool>,
) -> KafuuResult<Vec<EdgeCaseProbeOutcome>> {
    if check_fuzz_eligibility(endpoint, config, include_edge_fuzz_override)?.is_some() {
        return Ok(Vec::new());
    }

    let mut cases: Vec<(&'static str, &'static str, String, Option<String>)> = Vec::new();
    let base_url_no_query = prepared
        .url
        .split('?')
        .next()
        .unwrap_or(&prepared.url)
        .to_string();

    if let Some((_, first_val)) = prepared.resolved_path_params.first() {
        if let Some(pos) = base_url_no_query.rfind(first_val.as_str()) {
            let mut invalid_url = base_url_no_query.clone();
            invalid_url.replace_range(pos..pos + first_val.len(), "__kafuu_invalid_type__");
            cases.push(("invalid_path_param_type", "path", invalid_url, None));

            let mut neg_url = base_url_no_query.clone();
            neg_url.replace_range(pos..pos + first_val.len(), "-999999");
            cases.push(("negative_numeric_path_param", "path", neg_url, None));
        }
    }

    // Query parameter cases
    let sep = if prepared.url.contains('?') { "&" } else { "?" };
    cases.push((
        "empty_and_null_query_values",
        "query",
        format!("{}{}id=&limit=-1&filter=null", prepared.url, sep),
        None,
    ));
    cases.push((
        "oversized_query_value",
        "query",
        format!("{}{}q={}", prepared.url, sep, "A".repeat(512)),
        None,
    ));

    // Body payload cases (only when mutating AND explicitly permitted)
    if endpoint.http_method.is_mutating() && config.testing.allow_mutating_fuzz {
        cases.push((
            "empty_json_object",
            "body",
            prepared.url.clone(),
            Some("{}".to_string()),
        ));
        cases.push((
            "null_json_root",
            "body",
            prepared.url.clone(),
            Some("null".to_string()),
        ));
        cases.push((
            "malformed_json_syntax",
            "body",
            prepared.url.clone(),
            Some("{\"unclosed\": [".to_string()),
        ));
        cases.push((
            "unexpected_array_root",
            "body",
            prepared.url.clone(),
            Some("[1, 2, 3]".to_string()),
        ));
    }

    let mut outcomes = Vec::with_capacity(cases.len());
    for (case_name, target_location, url, raw_body) in cases {
        let outcome = execute_single_fuzz_case(
            runner,
            prepared,
            case_name,
            target_location,
            &url,
            raw_body.as_deref(),
        )
        .await;
        outcomes.push(outcome);
    }

    Ok(outcomes)
}

async fn execute_single_fuzz_case(
    runner: &HttpRunner,
    prepared: &PreparedRequest,
    case_name: &str,
    target_location: &str,
    url: &str,
    raw_body: Option<&str>,
) -> EdgeCaseProbeOutcome {
    let method = match prepared.method {
        HttpMethod::Get => reqwest::Method::GET,
        HttpMethod::Post => reqwest::Method::POST,
        HttpMethod::Put => reqwest::Method::PUT,
        HttpMethod::Delete => reqwest::Method::DELETE,
        HttpMethod::Patch => reqwest::Method::PATCH,
        HttpMethod::Head => reqwest::Method::HEAD,
        HttpMethod::Options => reqwest::Method::OPTIONS,
    };

    let mut req = runner.client().request(method, url);
    let mut header_map = HeaderMap::new();
    for (k, v) in &prepared.headers {
        if let (Ok(name), Ok(val)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(v),
        ) {
            header_map.insert(name, val);
        }
    }
    if raw_body.is_some() {
        header_map.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    req = req.headers(header_map);

    if let Some(body_str) = raw_body {
        req = req.body(body_str.to_string());
    } else if let Some(ref json_body) = prepared.body {
        req = req.json(json_body);
    }

    match req.send().await {
        Ok(resp) => {
            let status_code = resp.status().as_u16();
            let body_text = resp.text().await.unwrap_or_default();
            let leak = detect_sensitive_error_leak(&body_text);
            EdgeCaseProbeOutcome {
                case_name: case_name.to_string(),
                target_location: target_location.to_string(),
                status_code: Some(status_code),
                leaked_sensitive_error: leak.is_some(),
                error_detail: leak,
            }
        }
        Err(err) => EdgeCaseProbeOutcome {
            case_name: case_name.to_string(),
            target_location: target_location.to_string(),
            status_code: None,
            leaked_sensitive_error: false,
            error_detail: Some(err.to_string()),
        },
    }
}

/// Scans an HTTP response body for leaked stack traces, ORM exceptions, or raw SQL errors.
pub fn detect_sensitive_error_leak(body_text: &str) -> Option<String> {
    const LITERAL_SIGNATURES: &[&str] = &[
        "System.NullReferenceException",
        "System.ArgumentNullException",
        "Microsoft.Data.SqlClient.SqlException",
        "Npgsql.PostgresException",
        "PrismaClientKnownRequestError",
        "PrismaClientValidationError",
        "QueryFailedError",
        "TypeError: Cannot read properties of",
        "SQLSTATE[",
        "syntax error at or near",
        "sqlite3.OperationalError",
        "ORA-00",
    ];

    for sig in LITERAL_SIGNATURES {
        if body_text.contains(sig) {
            return Some(format!("matched sensitive signature '{sig}'"));
        }
    }

    if let Ok(dotnet_re) = Regex::new(DOTNET_STACK_REGEX) {
        if dotnet_re.is_match(body_text) {
            return Some("matched .NET stack trace frame".to_string());
        }
    }
    if let Ok(node_re) = Regex::new(NODE_STACK_REGEX) {
        if node_re.is_match(body_text) {
            return Some("matched Node.js/TypeScript stack trace frame".to_string());
        }
    }

    None
}
