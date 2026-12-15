//! Interactive Swagger HTTP execution, auth presets, Swagger specs, and source snippet models.

use crate::model::contract::{DiffResult, ExpectedContract};
use crate::model::dataflow::LiveFlowTrace;
use crate::model::endpoint::{EndpointMeta, HttpMethod};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Global or per-request authentication preset for interactive HTTP execution.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AuthPreset {
    /// No interactive auth override (uses `kafuu.toml` headers only).
    #[default]
    None,
    /// HTTP Bearer token (`Authorization: Bearer <token>`).
    Bearer {
        /// Raw JWT or opaque bearer token.
        token: String,
    },
    /// API Key passed in a header or query parameter.
    ApiKey {
        /// Header or query parameter name.
        name: String,
        /// Secret API key value.
        value: String,
        /// `true` to append as query parameter; `false` to send as HTTP header.
        in_query: bool,
    },
    /// HTTP Basic authentication (`Authorization: Basic <base64>`).
    Basic {
        /// Username.
        username: String,
        /// Password.
        password: String,
    },
}

/// Request body payload format for interactive Swagger execution.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BodyPayload {
    /// No request body.
    #[default]
    None,
    /// `application/json` body.
    Json {
        /// JSON payload value.
        value: serde_json::Value,
    },
    /// `application/x-www-form-urlencoded` body.
    FormUrlEncoded {
        /// Ordered form field key-value pairs.
        fields: BTreeMap<String, String>,
    },
    /// Raw text body with explicit `Content-Type`.
    Raw {
        /// Explicit `Content-Type` header value.
        content_type: String,
        /// Raw body text.
        text: String,
    },
}

fn default_true() -> bool {
    true
}

/// Interactive single-shot HTTP execution request sent from Swagger Studio or RPC clients.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InteractiveRequest {
    /// Target endpoint ID (`"{METHOD}:{canonical_route}"`).
    pub endpoint_id: String,
    /// Optional base URL override.
    pub base_url: Option<String>,
    /// Route path parameter values keyed by parameter name.
    pub path_params: BTreeMap<String, String>,
    /// Query parameter values.
    pub query_params: BTreeMap<String, String>,
    /// Custom HTTP request headers.
    pub headers: BTreeMap<String, String>,
    /// Authentication preset.
    pub auth: AuthPreset,
    /// Request body payload.
    pub body: BodyPayload,
    /// Whether to run contract diffing on the response (default `true`).
    #[serde(default = "default_true")]
    pub validate_contract: bool,
    /// Whether to project `LiveFlowTrace` onto the endpoint's `DataFlowGraph` (default `true`).
    #[serde(default = "default_true")]
    pub trace_data_flow: bool,
    /// Whether to redact secret header values in the generated `curlCommand`.
    pub mask_secrets_in_curl: bool,
}

/// Echo of the resolved outgoing HTTP request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestEcho {
    /// HTTP method executed.
    pub method: HttpMethod,
    /// Final resolved URL including query parameters.
    pub final_url: String,
    /// Resolved outgoing HTTP headers.
    pub headers: BTreeMap<String, String>,
    /// Optional preview of the transmitted body.
    pub body_preview: Option<String>,
}

/// Complete response, timing, contract diff, and live data-flow trace for a single execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HttpExecutionResult {
    /// Monotonic session execution ID.
    pub execution_id: u64,
    /// Evaluated endpoint ID.
    pub endpoint_id: String,
    /// Unix epoch timestamp in milliseconds.
    pub timestamp_ms: u64,
    /// Resolved outgoing request details.
    pub request_echo: RequestEcho,
    /// Copyable `curl` command reproducing this request.
    pub curl_command: String,
    /// HTTP response status code.
    pub status_code: u16,
    /// HTTP status reason phrase (e.g., `"OK"`, `"Unauthorized"`).
    pub status_text: String,
    /// Total request-response round-trip duration in milliseconds.
    pub duration_ms: f64,
    /// Response body size in bytes.
    pub payload_bytes: usize,
    /// Response `Content-Type` header if present.
    pub content_type: Option<String>,
    /// Lowercased response headers.
    pub response_headers: BTreeMap<String, String>,
    /// Parsed JSON response body (or string/null fallback).
    pub response_body: serde_json::Value,
    /// UTF-8 raw body preview (capped at 64 KiB).
    pub raw_body_preview: String,
    /// Optional contract diff result.
    pub contract_diff: Option<DiffResult>,
    /// Optional live data-flow overlay across internal functions.
    pub flow_trace: Option<LiveFlowTrace>,
}

/// Complete Swagger-ready specification for a single endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointSwaggerSpec {
    /// Enriched endpoint metadata.
    pub endpoint: EndpointMeta,
    /// Compiled JSON Schema for the request body, if applicable.
    pub request_schema: Option<serde_json::Value>,
    /// Pre-filled sample JSON request body for "Try It Out".
    pub sample_request_body: Option<serde_json::Value>,
    /// Resolved expected response contract (`OpenAPI > Snapshot > CodeInference`).
    pub expected_contract: Option<ExpectedContract>,
    /// Pre-filled sample JSON response body.
    pub sample_response_body: Option<serde_json::Value>,
    /// Default copyable `curl` command for this endpoint.
    pub default_curl: String,
}

/// Single line inside a `SourceSnippet`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceLine {
    /// 1-based line number.
    pub line_number: usize,
    /// Line text without trailing newline.
    pub text: String,
    /// `true` if this is the requested target line.
    pub is_target: bool,
}

/// Path-jailed workspace source code snippet around a target line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSnippet {
    /// Workspace-relative forward-slash file path.
    pub file_path: String,
    /// Language identifier (`"csharp"`, `"typescript"`, `"text"`).
    pub language: String,
    /// 1-based requested target line.
    pub target_line: usize,
    /// 1-based start line included in `lines`.
    pub start_line: usize,
    /// 1-based end line included in `lines`.
    pub end_line: usize,
    /// Ordered source lines.
    pub lines: Vec<SourceLine>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::json;

    #[test]
    fn interactive_request_and_execution_result_round_trip() {
        let req = InteractiveRequest {
            endpoint_id: "POST:/api/orders".to_string(),
            base_url: Some("http://localhost:5032".to_string()),
            path_params: BTreeMap::new(),
            query_params: BTreeMap::from([("dryRun".to_string(), "true".to_string())]),
            headers: BTreeMap::new(),
            auth: AuthPreset::Bearer {
                token: "jwt-123".to_string(),
            },
            body: BodyPayload::Json {
                value: json!({ "number": "ORD-1" }),
            },
            validate_contract: true,
            trace_data_flow: true,
            mask_secrets_in_curl: true,
        };

        let req_val = serde_json::to_value(&req).unwrap();
        assert_eq!(req_val["auth"]["type"], "bearer");
        assert_eq!(req_val["body"]["kind"], "json");
        let decoded_req: InteractiveRequest = serde_json::from_value(req_val).unwrap();
        assert_eq!(decoded_req, req);

        let snippet = SourceSnippet {
            file_path: "Controllers/OrdersController.cs".to_string(),
            language: "csharp".to_string(),
            target_line: 25,
            start_line: 20,
            end_line: 30,
            lines: vec![SourceLine {
                line_number: 25,
                text: "return Ok(result);".to_string(),
                is_target: true,
            }],
        };
        let snip_val = serde_json::to_value(&snippet).unwrap();
        assert_eq!(snip_val["lines"][0]["isTarget"], true);
        let decoded_snip: SourceSnippet = serde_json::from_value(snip_val).unwrap();
        assert_eq!(decoded_snip, snippet);
    }
}
