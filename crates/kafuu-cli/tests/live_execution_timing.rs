use kafuu_cli::rpc::handlers::RpcSession;
use kafuu_cli::rpc::server::build_app_router_with_share;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn aspnet_fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../kafuu-core/tests/fixtures/aspnet_sample")
        .canonicalize()
        .expect("aspnet fixture exists")
}

async fn spawn_test_server(session: Arc<RpcSession>) -> String {
    let app = build_app_router_with_share(session);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

struct OtlpEmittingResponder {
    otlp_url: String,
}

impl Respond for OtlpEmittingResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let trace_id = request
            .headers
            .get("x-kafuu-trace-id")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("00000000000000000000000000000001")
            .to_string();
        let otlp_url = self.otlp_url.clone();

        tokio::spawn(async move {
            let payload = json!({
                "resourceSpans": [{
                    "scopeSpans": [{
                        "spans": [
                            {
                                "traceId": trace_id,
                                "spanId": "1111111111111111",
                                "name": "OrdersController.GetById",
                                "startTimeUnixNano": "2000000000",
                                "endTimeUnixNano": "2020000000",
                                "attributes": [
                                    { "key": "kafuu.outcome", "value": { "stringValue": "Success" } }
                                ]
                            },
                            {
                                "traceId": trace_id,
                                "spanId": "2222222222222222",
                                "parentSpanId": "1111111111111111",
                                "name": "OrderRepository.FindByIdAsync",
                                "startTimeUnixNano": "2004000000",
                                "endTimeUnixNano": "2018000000"
                            }
                        ]
                    }]
                }]
            });
            let _ = reqwest::Client::new()
                .post(otlp_url)
                .json(&payload)
                .send()
                .await;
        });

        ResponseTemplate::new(200).set_body_json(json!({ "id": 42, "status": "Paid" }))
    }
}

#[tokio::test]
async fn live_execution_path_projected_server_timing_and_otlp_e2e() {
    let session = Arc::new(RpcSession::new());
    let base_url = spawn_test_server(Arc::clone(&session)).await;
    session.set_local_studio_url(base_url.clone()).await;

    let client = reqwest::Client::new();

    // 1. Version check
    let health: Value = client
        .get(format!("{base_url}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));

    // Index ASP.NET fixture
    let idx: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "workspace/index",
            "params": { "workspacePath": aspnet_fixture_dir().to_string_lossy() }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(idx["result"]["endpointsFound"].as_u64().unwrap() > 0);

    let endpoints_resp: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "map/listEndpoints", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let get_ep_id = endpoints_resp["result"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["httpMethod"] == "GET" && e["routeTemplate"] == "/api/orders/{id}")
        .unwrap()["endpointId"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. Tier 1: Projected path (no telemetry, no Server-Timing)
    let mock_plain = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 42 })))
        .mount(&mock_plain)
        .await;

    let projected_resp: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "http/execute",
            "params": {
                "endpointId": get_ep_id,
                "baseUrl": mock_plain.uri(),
                "pathParams": { "id": "42" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let projected_trace = &projected_resp["result"]["flowTrace"];
    assert_eq!(projected_trace["traceMode"], "projected");
    assert!(projected_trace["traceId"].as_str().is_some());
    assert!(projected_trace["steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["executionOrder"] == 1));

    // 3. Tier 2B: W3C Server-Timing header
    let mock_st = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/42"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Server-Timing", "FindByIdAsync;dur=14.5, GetById;dur=19.2")
                .set_body_json(json!({ "id": 42 })),
        )
        .mount(&mock_st)
        .await;

    let st_resp: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "http/execute",
            "params": {
                "endpointId": get_ep_id,
                "baseUrl": mock_st.uri(),
                "pathParams": { "id": "42" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let st_trace = &st_resp["result"]["flowTrace"];
    assert_eq!(st_trace["traceMode"], "serverTiming");
    let st_repo = st_trace["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["nodeId"].as_str().unwrap_or("").contains("FindByIdAsync"))
        .expect("FindByIdAsync step");
    assert_eq!(st_repo["status"], "executedExact");
    assert_eq!(st_repo["inclusiveDurationMs"], 14.5);

    // 4. Tier 2A: Built-in OTLP/HTTP JSON collector (POST /v1/traces)
    let mock_otlp = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/42"))
        .respond_with(OtlpEmittingResponder {
            otlp_url: format!("{base_url}/v1/traces"),
        })
        .mount(&mock_otlp)
        .await;

    let otlp_resp: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "http/execute",
            "params": {
                "endpointId": get_ep_id,
                "baseUrl": mock_otlp.uri(),
                "pathParams": { "id": "42" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let otlp_trace = &otlp_resp["result"]["flowTrace"];
    assert_eq!(otlp_trace["traceMode"], "exactTelemetry");
    let ctrl_step = otlp_trace["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["nodeId"].as_str().unwrap_or("").contains("GetById"))
        .expect("GetById step");
    assert_eq!(ctrl_step["status"], "executedExact");
    assert_eq!(ctrl_step["executionOrder"], 1);
    assert_eq!(ctrl_step["inclusiveDurationMs"], 20.0);
    assert_eq!(ctrl_step["selfDurationMs"], 6.0);
    assert_eq!(ctrl_step["branchOutcome"], "Success");

    let repo_step = otlp_trace["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["nodeId"].as_str().unwrap_or("").contains("FindByIdAsync"))
        .expect("FindByIdAsync step");
    assert_eq!(repo_step["status"], "executedExact");
    assert_eq!(repo_step["executionOrder"], 2);
    assert_eq!(repo_step["inclusiveDurationMs"], 14.0);
    assert_eq!(repo_step["selfDurationMs"], 14.0);

    // 5. Collector security (remote host -> 403) & telemetry/* RPCs
    let remote_otlp = client
        .post(format!("{base_url}/v1/traces"))
        .header("Host", "demo.trycloudflare.com")
        .json(&json!({ "resourceSpans": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(remote_otlp.status(), 403);

    let tel_status: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({ "jsonrpc": "2.0", "id": 6, "method": "telemetry/status", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tel_status["result"]["enabled"], true);
    assert!(tel_status["result"]["totalSpansIngested"].as_u64().unwrap() >= 2);

    let tid = otlp_trace["traceId"].as_str().unwrap();
    let tel_get: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "telemetry/getTrace",
            "params": { "traceId": tid }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(tel_get["result"]["spans"].as_array().unwrap().len(), 2);
}
