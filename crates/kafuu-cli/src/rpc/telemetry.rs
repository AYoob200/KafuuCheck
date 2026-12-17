//! Bounded in-memory telemetry span collector (`POST /v1/traces` & `POST /telemetry/spans`).

use crate::rpc::handlers::RpcSession;
use crate::rpc::share_guard::RequestOrigin;
use axum::body::Bytes;
use axum::extract::{Extension, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use kafuu_core::model::RuntimeSpan;
use kafuu_core::tester::span_matcher::parse_otlp_json_traces;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Notify};

const DEFAULT_MAX_RETAINED_TRACES: usize = 200;
const MAX_SPANS_PER_TRACE: usize = 512;

#[derive(Debug)]
struct StoreInner {
    order: VecDeque<String>,
    traces: HashMap<String, Vec<RuntimeSpan>>,
    max_traces: usize,
    total_spans_ingested: u64,
}

impl Default for StoreInner {
    fn default() -> Self {
        Self {
            order: VecDeque::new(),
            traces: HashMap::new(),
            max_traces: DEFAULT_MAX_RETAINED_TRACES,
            total_spans_ingested: 0,
        }
    }
}

/// Thread-safe bounded ring buffer for recently ingested runtime telemetry spans.
#[derive(Debug, Default)]
pub struct TraceSpanStore {
    inner: Mutex<StoreInner>,
    notify: Notify,
}

impl TraceSpanStore {
    /// Creates a new `TraceSpanStore` with default retention limits.
    pub fn new() -> Self {
        Self::default()
    }

    /// Updates the maximum number of retained traces, evicting oldest entries if needed.
    pub async fn set_max_traces(&self, max_traces: usize) {
        let cap = max_traces.max(10);
        let mut guard = self.inner.lock().await;
        guard.max_traces = cap;
        while guard.order.len() > cap {
            if let Some(oldest) = guard.order.pop_front() {
                guard.traces.remove(&oldest);
            }
        }
    }

    /// Ingests runtime spans into the bounded store and wakes waiting `http/execute` callers.
    pub async fn ingest_spans(&self, spans: Vec<RuntimeSpan>) -> usize {
        if spans.is_empty() {
            return 0;
        }
        let mut accepted = 0usize;
        {
            let mut guard = self.inner.lock().await;
            for mut span in spans {
                span.trace_id = span.trace_id.trim().to_ascii_lowercase();
                if span.trace_id.is_empty() {
                    continue;
                }
                if !guard.traces.contains_key(&span.trace_id) {
                    while guard.order.len() >= guard.max_traces {
                        if let Some(oldest) = guard.order.pop_front() {
                            guard.traces.remove(&oldest);
                        }
                    }
                    guard.order.push_back(span.trace_id.clone());
                    guard.traces.insert(span.trace_id.clone(), Vec::new());
                }
                if let Some(bucket) = guard.traces.get_mut(&span.trace_id) {
                    if bucket.len() < MAX_SPANS_PER_TRACE {
                        bucket.push(span);
                        accepted += 1;
                        guard.total_spans_ingested += 1;
                    }
                }
            }
        }
        if accepted > 0 {
            self.notify.notify_waiters();
        }
        accepted
    }

    /// Returns all currently stored spans for `trace_id`.
    pub async fn get_trace(&self, trace_id: &str) -> Vec<RuntimeSpan> {
        let key = trace_id.trim().to_ascii_lowercase();
        let guard = self.inner.lock().await;
        guard.traces.get(&key).cloned().unwrap_or_default()
    }

    /// Waits up to `wait` for at least one span matching `trace_id` to arrive, returning early
    /// as soon as spans are available.
    pub async fn wait_for_trace(&self, trace_id: &str, wait: Duration) -> Vec<RuntimeSpan> {
        let existing = self.get_trace(trace_id).await;
        if !existing.is_empty() || wait.is_zero() {
            return existing;
        }

        let deadline = tokio::time::Instant::now() + wait;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            let notified = self.notify.notified();
            let spans = self.get_trace(trace_id).await;
            if !spans.is_empty() {
                return spans;
            }
            if tokio::time::timeout(remaining, notified).await.is_err() {
                break;
            }
            let spans = self.get_trace(trace_id).await;
            if !spans.is_empty() {
                return spans;
            }
        }
        self.get_trace(trace_id).await
    }

    /// Returns `(retained_traces, total_spans_ingested)`.
    pub async fn stats(&self) -> (usize, u64) {
        let guard = self.inner.lock().await;
        (guard.traces.len(), guard.total_spans_ingested)
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomSpansPayload {
    #[serde(default)]
    trace_id: Option<String>,
    spans: Vec<RuntimeSpan>,
}

/// Axum handler for `POST /v1/traces` (OTLP/HTTP JSON `ExportTraceServiceRequest`).
pub async fn otlp_traces_handler(
    State(session): State<Arc<RpcSession>>,
    origin: Option<Extension<RequestOrigin>>,
    body: Bytes,
) -> Response {
    if origin.map_or(RequestOrigin::Local, |Extension(o)| o) == RequestOrigin::Remote {
        return (
            StatusCode::FORBIDDEN,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"forbidden","message":"telemetry collector is restricted to localhost"}"#,
        )
            .into_response();
    }

    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/json")],
                json!({ "error": format!("invalid OTLP JSON payload: {e}") }).to_string(),
            )
                .into_response();
        }
    };

    let spans = parse_otlp_json_traces(&payload);
    let accepted = session.telemetry_store().ingest_spans(spans).await;
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "acceptedSpans": accepted }).to_string(),
    )
        .into_response()
}

/// Axum handler for `POST /telemetry/spans` (lightweight custom JSON span ingestion).
pub async fn custom_spans_handler(
    State(session): State<Arc<RpcSession>>,
    origin: Option<Extension<RequestOrigin>>,
    body: Bytes,
) -> Response {
    if origin.map_or(RequestOrigin::Local, |Extension(o)| o) == RequestOrigin::Remote {
        return (
            StatusCode::FORBIDDEN,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"forbidden","message":"telemetry collector is restricted to localhost"}"#,
        )
            .into_response();
    }

    let mut payload: CustomSpansPayload = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/json")],
                json!({ "error": format!("invalid custom spans payload: {e}") }).to_string(),
            )
                .into_response();
        }
    };

    if let Some(default_tid) = payload.trace_id {
        for span in &mut payload.spans {
            if span.trace_id.trim().is_empty() {
                span.trace_id = default_tid.clone();
            }
        }
    }

    let accepted = session.telemetry_store().ingest_spans(payload.spans).await;
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        json!({ "acceptedSpans": accepted }).to_string(),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_span(tid: &str, sid: &str) -> RuntimeSpan {
        RuntimeSpan {
            trace_id: tid.to_string(),
            span_id: sid.to_string(),
            parent_span_id: None,
            name: "GetById".to_string(),
            code_namespace: None,
            code_function: None,
            code_filepath: None,
            code_lineno: None,
            start_time_ns: 1_000_000,
            end_time_ns: 5_000_000,
            is_error: false,
            outcome: None,
        }
    }

    #[tokio::test]
    async fn ring_buffer_evicts_oldest_traces_when_capped() {
        let store = TraceSpanStore::new();
        store.set_max_traces(10).await;

        for i in 0..15 {
            store
                .ingest_spans(vec![mk_span(&format!("trace-{i:02}"), "span-1")])
                .await;
        }
        let (retained, total) = store.stats().await;
        assert_eq!(retained, 10);
        assert_eq!(total, 15);
        assert!(store.get_trace("trace-00").await.is_empty());
        assert_eq!(store.get_trace("trace-14").await.len(), 1);
    }
}
