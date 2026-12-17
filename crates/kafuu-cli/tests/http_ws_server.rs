use futures_util::{SinkExt, StreamExt};
use kafuu_cli::rpc::handlers::RpcSession;
use kafuu_cli::rpc::server::build_app_router;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn http_ws_and_embedded_ui_server_lifecycle() {
    let session = Arc::new(RpcSession::new());
    let router = build_app_router(session);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let base_url = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. Health & Embedded UI
    let health: Value = client
        .get(format!("{base_url}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["status"], "ok");

    let index_resp = client.get(format!("{base_url}/")).send().await.unwrap();
    assert_eq!(index_resp.status(), 200);
    let ct = index_resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(ct.contains("text/html"));
    let html = index_resp.text().await.unwrap();
    assert!(html.contains("KafuuCheck"));

    let missing_resp = client
        .get(format!("{base_url}/missing-asset.png"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_resp.status(), 404);

    // 2. HTTP JSON-RPC (POST /rpc)
    let nest_fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("kafuu-core")
        .join("tests")
        .join("fixtures")
        .join("nestjs_sample");

    let index_rpc: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "workspace/index",
            "params": { "workspacePath": nest_fixture.to_string_lossy().replace('\\', "/") }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(index_rpc["result"]["endpointsFound"], 3);

    let list_rpc: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "map/listEndpoints",
            "params": {}
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let endpoints = list_rpc["result"].as_array().unwrap();
    assert_eq!(endpoints.len(), 3);

    // Notification -> 204 No Content
    let notif_resp = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "method": "engine/ping",
            "params": {}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(notif_resp.status(), 204);

    // 3. WebSocket Full-Duplex JSON-RPC (GET /ws) sharing the same RpcSession
    let ws_url = format!("ws://{addr}/ws");
    let (mut ws_stream, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();

    ws_stream
        .send(Message::Text(
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "map/buildFunctionMap",
                "params": { "endpointId": "GET:/api/orders/{}" }
            })
            .to_string(),
        ))
        .await
        .unwrap();

    let ws_msg = ws_stream.next().await.unwrap().unwrap();
    let map_resp: Value = serde_json::from_str(ws_msg.to_text().unwrap()).unwrap();
    assert_eq!(
        map_resp["result"]["endpoint"]["endpointId"],
        "GET:/api/orders/{}"
    );
    let nodes = map_resp["result"]["nodes"].as_object().unwrap();
    assert!(nodes.keys().any(|k| k.contains("GetOrderHandler")));
    assert!(nodes.keys().any(|k| k.contains("OrdersRepository")));

    // Wiremock evaluation over WebSocket
    let mock_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/00000000-0000-0000-0000-000000000001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "1" })))
        .mount(&mock_server)
        .await;

    ws_stream
        .send(Message::Text(
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "test/evaluate",
                "params": {
                    "endpointId": "GET:/api/orders/{}",
                    "requestOverrides": { "baseUrl": mock_server.uri() },
                    "includeEdgeFuzz": false
                }
            })
            .to_string(),
        ))
        .await
        .unwrap();

    let eval_msg = ws_stream.next().await.unwrap().unwrap();
    let eval_resp: Value = serde_json::from_str(eval_msg.to_text().unwrap()).unwrap();
    assert_eq!(eval_resp["result"]["endpointId"], "GET:/api/orders/{}");
    assert_eq!(eval_resp["result"]["pillars"].as_array().unwrap().len(), 4);
}

#[tokio::test]
async fn embedded_v2_studio_assets_are_served() {
    let session = Arc::new(RpcSession::new());
    let router = build_app_router(session);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });

    let base_url = format!("http://{addr}");
    let client = reqwest::Client::new();
    for asset in [
        "/styles.css",
        "/logo.png",
        "/main.js",
        "/core/store.js",
        "/core/reducer.js",
        "/core/rpc.js",
        "/core/dom.js",
        "/features/modal/slice.js",
        "/features/modal/view.js",
        "/features/workspace/slice.js",
        "/features/workspace/actions.js",
        "/features/workspace/view.js",
        "/features/endpoints/slice.js",
        "/features/endpoints/actions.js",
        "/features/endpoints/view.js",
        "/features/auth/slice.js",
        "/features/auth/view.js",
        "/features/schemas/actions.js",
        "/features/schemas/view.js",
        "/features/console/slice.js",
        "/features/console/actions.js",
        "/features/console/view.js",
        "/features/history/slice.js",
        "/features/history/actions.js",
        "/features/history/view.js",
        "/features/share/slice.js",
        "/features/share/actions.js",
        "/features/share/view.js",
        "/features/dataflow/slice.js",
        "/features/dataflow/layout.js",
        "/features/dataflow/timing.js",
        "/features/dataflow/location.js",
        "/features/dataflow/inspector.js",
        "/features/dataflow/view.js",
    ] {
        let resp = client
            .get(format!("{base_url}{asset}"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "missing embedded asset {asset}");
        if asset.ends_with(".js") {
            let ct = resp
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap();
            assert!(
                ct.contains("javascript"),
                "expected JS MIME type for {asset}, got {ct}"
            );
        }
    }
}
