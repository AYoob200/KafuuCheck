use kafuu_core::config::KafuuConfig;
use kafuu_core::model::{EndpointMeta, HttpMethod};
use kafuu_core::tester::edge_cases::{check_fuzz_eligibility, run_edge_case_probes};
use kafuu_core::tester::fixtures::prepare_request;
use kafuu_core::tester::http_runner::{compute_median_ms, HttpRunner};
use pretty_assertions::assert_eq;
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn make_endpoint(
    method_verb: HttpMethod,
    route_template: &str,
    canonical_route: &str,
) -> EndpointMeta {
    EndpointMeta {
        endpoint_id: EndpointMeta::build_endpoint_id(method_verb, canonical_route),
        http_method: method_verb,
        route_template: route_template.to_string(),
        canonical_route: canonical_route.to_string(),
        framework: "aspnet-core".to_string(),
        language: "csharp".to_string(),
        entry_node_id: "entry".to_string(),
        guards_and_middlewares: vec![],
        file_path: "Controllers/OrdersController.cs".to_string(),
        line: 10,
        tag: String::new(),
        summary: None,
        description: None,
        deprecated: false,
        requires_auth: false,
        parameters: vec![],
        request_body: None,
        response_type: None,
    }
}

struct SequenceDelayResponder {
    counter: Arc<AtomicUsize>,
    delays_ms: Vec<u64>,
}

impl Respond for SequenceDelayResponder {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let idx = self.counter.fetch_add(1, Ordering::SeqCst);
        let delay = self.delays_ms.get(idx).copied().unwrap_or(20);
        ResponseTemplate::new(200)
            .set_delay(Duration::from_millis(delay))
            .set_body_json(json!({ "ok": true }))
    }
}

#[test]
fn compute_median_handles_even_and_odd_slices() {
    assert_eq!(compute_median_ms(&[10.0, 20.0, 100.0]), 20.0);
    assert_eq!(compute_median_ms(&[10.0, 20.0, 30.0, 100.0]), 25.0);
    assert_eq!(compute_median_ms(&[]), 0.0);
}

#[tokio::test]
async fn warmup_isolates_cold_start_and_median_ignores_single_spike() {
    let server = MockServer::start().await;
    let counter = Arc::new(AtomicUsize::new(0));
    Mock::given(method("GET"))
        .and(path("/api/health/live"))
        .respond_with(SequenceDelayResponder {
            counter,
            delays_ms: vec![250, 20, 25, 22, 180, 24],
        })
        .mount(&server)
        .await;

    let mut cfg = KafuuConfig::default();
    cfg.server.base_url = server.uri();
    cfg.testing.warmup_requests = 1;
    cfg.testing.sample_requests = 5;

    let ep = make_endpoint(HttpMethod::Get, "/api/health/live", "/api/health/live");
    let prepared = prepare_request(&ep, &cfg, None).unwrap();
    let runner = HttpRunner::new(cfg.testing.timeout_ms).unwrap();
    let metrics = runner
        .run_endpoint_probe(&prepared, &cfg.testing)
        .await
        .unwrap();

    assert_eq!(metrics.warmup_runs, 1);
    assert_eq!(metrics.sample_runs, 5);
    assert_eq!(metrics.status_code, 200);
    assert!(
        metrics.median_latency_ms < 80.0,
        "median {}ms should ignore 250ms warmup and 180ms spike",
        metrics.median_latency_ms
    );
}

#[tokio::test]
async fn substitutes_auth_headers_and_path_params() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/ord-123"))
        .and(header("Authorization", "Bearer secret-test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "ord-123" })))
        .mount(&server)
        .await;

    let mut cfg = KafuuConfig::default();
    cfg.server.base_url = server.uri();
    cfg.auth.headers.insert(
        "Authorization".to_string(),
        "Bearer secret-test-token".to_string(),
    );
    cfg.fixtures
        .params
        .insert("id".to_string(), "ord-123".to_string());
    cfg.testing.warmup_requests = 0;
    cfg.testing.sample_requests = 1;

    let ep = make_endpoint(HttpMethod::Get, "/api/orders/{id}", "/api/orders/{}");
    let prepared = prepare_request(&ep, &cfg, None).unwrap();
    let runner = HttpRunner::new(cfg.testing.timeout_ms).unwrap();
    let metrics = runner
        .run_endpoint_probe(&prepared, &cfg.testing)
        .await
        .unwrap();
    assert_eq!(metrics.status_code, 200);
    assert_eq!(metrics.actual_body["id"], "ord-123");
}

#[tokio::test]
async fn mutating_verb_safety_block_sends_zero_fuzz_requests() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/orders"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;

    let mut cfg = KafuuConfig::default();
    cfg.server.base_url = server.uri();
    cfg.testing.enable_edge_fuzzing = true;
    cfg.testing.allow_mutating_fuzz = false;

    let ep = make_endpoint(HttpMethod::Post, "/api/orders", "/api/orders");
    let skip = check_fuzz_eligibility(&ep, &cfg, None).unwrap();
    assert!(skip
        .as_deref()
        .is_some_and(|s| s.contains("mutating method POST skipped")));

    let prepared = prepare_request(&ep, &cfg, None).unwrap();
    let runner = HttpRunner::new(cfg.testing.timeout_ms).unwrap();
    let outcomes = run_edge_case_probes(&runner, &ep, &prepared, &cfg, None)
        .await
        .unwrap();
    assert!(outcomes.is_empty());
}

#[tokio::test]
async fn exclude_fuzz_routes_glob_sends_zero_fuzz_requests() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/reports/annual"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;

    let mut cfg = KafuuConfig::default();
    cfg.server.base_url = server.uri();
    cfg.testing.enable_edge_fuzzing = true;
    cfg.testing
        .exclude_fuzz_routes
        .push("/api/reports/**".to_string());

    let ep = make_endpoint(
        HttpMethod::Get,
        "/api/reports/annual",
        "/api/reports/annual",
    );
    let prepared = prepare_request(&ep, &cfg, None).unwrap();
    let runner = HttpRunner::new(cfg.testing.timeout_ms).unwrap();
    let outcomes = run_edge_case_probes(&runner, &ep, &prepared, &cfg, None)
        .await
        .unwrap();
    assert!(outcomes.is_empty());
}

#[tokio::test]
async fn fuzzer_detects_500_and_stack_trace_or_orm_leaks() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/__kafuu_invalid_type__"))
        .respond_with(ResponseTemplate::new(500).set_body_string(
            "System.NullReferenceException: Object reference\n   at OrdersController.GetById(Guid id) in OrdersController.cs:line 42",
        ))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/api/orders/ord-1"))
        .respond_with(
            ResponseTemplate::new(400).set_body_string("PrismaClientKnownRequestError: P2025"),
        )
        .mount(&server)
        .await;

    let mut cfg = KafuuConfig::default();
    cfg.server.base_url = server.uri();
    cfg.fixtures
        .params
        .insert("id".to_string(), "ord-1".to_string());
    cfg.testing.enable_edge_fuzzing = true;

    let ep = make_endpoint(HttpMethod::Get, "/api/orders/{id}", "/api/orders/{}");
    let prepared = prepare_request(&ep, &cfg, None).unwrap();
    let runner = HttpRunner::new(cfg.testing.timeout_ms).unwrap();
    let outcomes = run_edge_case_probes(&runner, &ep, &prepared, &cfg, None)
        .await
        .unwrap();

    let path_leak = outcomes
        .iter()
        .find(|o| o.case_name == "invalid_path_param_type")
        .unwrap();
    assert_eq!(path_leak.status_code, Some(500));
    assert!(path_leak.leaked_sensitive_error);

    let query_leak = outcomes
        .iter()
        .find(|o| o.case_name == "empty_and_null_query_values")
        .unwrap();
    assert_eq!(query_leak.status_code, Some(400));
    assert!(query_leak.leaked_sensitive_error);
}
