use assert_cmd::Command;
use kafuu_cli::rpc::handlers::RpcSession;
use kafuu_cli::rpc::server::build_app_router_with_share;
use reqwest::redirect::Policy;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::net::TcpListener;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn aspnet_fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../kafuu-core/tests/fixtures/aspnet_sample")
        .canonicalize()
        .expect("aspnet fixture exists")
}

fn create_mock_cloudflared(dir: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let script = dir.join("mock-cloudflared.cmd");
        let body = "@echo off\r\n>&2 echo INF +-------------------------------------------+\r\n>&2 echo INF ^|  https://e2e-kafuu-test.trycloudflare.com   ^|\r\nping -n 30 127.0.0.1 >nul\r\n";
        std::fs::write(&script, body).unwrap();
        script
    }
    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::fs::PermissionsExt;
        let script = dir.join("mock-cloudflared.sh");
        let body =
            "#!/bin/sh\necho 'INF |  https://e2e-kafuu-test.trycloudflare.com  |' >&2\nsleep 30\n";
        std::fs::write(&script, body).unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
        script
    }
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

#[test]
fn cli_version_flag_reports_workspace_version() {
    let expected = env!("CARGO_PKG_VERSION");
    let output = Command::cargo_bin("kafuu")
        .unwrap()
        .arg("--version")
        .output()
        .unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(expected),
        "expected version {expected} in --version output, got: {stdout}"
    );
}

#[tokio::test]
async fn share_tunnel_lifecycle_auth_guard_and_readonly_e2e() {
    let temp = tempfile::TempDir::new().unwrap();
    let mock_bin = create_mock_cloudflared(temp.path());

    // Start a wiremock backend to test interactive http/execute through the shared session.
    let backend = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": 42 })))
        .mount(&backend)
        .await;

    let session = Arc::new(RpcSession::new());
    session.set_cloudflared_bin(Some(mock_bin)).await;
    let base_url = spawn_test_server(Arc::clone(&session)).await;
    session.set_local_studio_url(base_url.clone()).await;

    let client = reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .unwrap();

    // 1. Version assertions on /health and engine/ping
    let health: Value = client
        .get(format!("{base_url}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["version"], env!("CARGO_PKG_VERSION"));

    let ping: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "engine/ping", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ping["result"]["version"], env!("CARGO_PKG_VERSION"));

    // 2. Embedded UI contains Stage 05 share elements & dynamic version badge
    let index_html = client
        .get(format!("{base_url}/"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(index_html.contains("id=\"btn-share\""));
    assert!(index_html.contains("id=\"share-live-banner\""));
    assert!(index_html.contains("id=\"studio-version-badge\""));

    // Index workspace locally
    let idx_resp: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "workspace/index",
            "params": { "workspacePath": aspnet_fixture_dir().to_string_lossy() }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(idx_resp["result"]["endpointsFound"].as_u64().unwrap() > 0);

    let endpoints_resp: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({ "jsonrpc": "2.0", "id": 3, "method": "map/listEndpoints", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let endpoints = endpoints_resp["result"].as_array().unwrap();
    let get_ep_id = endpoints
        .iter()
        .find(|e| {
            e["httpMethod"] == "GET" && e["routeTemplate"].as_str() == Some("/api/orders/{id}")
        })
        .expect("GET /api/orders/{id} fixture endpoint")["endpointId"]
        .as_str()
        .unwrap()
        .to_string();
    let post_ep = endpoints.iter().find(|e| e["httpMethod"] == "POST");

    // 3. Start Quick Tunnel in read-only + token mode from local host
    let start_resp: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "share/start",
            "params": { "target": "studio", "protocol": "http2", "readOnly": true, "requireToken": true, "token": "secret-pin-99" }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(start_resp["result"]["active"], true);
    assert_eq!(start_resp["result"]["protocol"], "http2");
    assert_eq!(
        start_resp["result"]["publicUrl"],
        "https://e2e-kafuu-test.trycloudflare.com"
    );
    assert_eq!(
        start_resp["result"]["shareUrlWithToken"],
        "https://e2e-kafuu-test.trycloudflare.com/?token=secret-pin-99"
    );

    // 4. Remote unauthenticated caller is blocked (401 HTML & 401 JSON)
    let unauth_ui = client
        .get(format!("{base_url}/"))
        .header("Host", "e2e-kafuu-test.trycloudflare.com")
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_ui.status(), 401);
    assert!(unauth_ui
        .text()
        .await
        .unwrap()
        .contains("KafuuCheck Shared Session"));

    let unauth_rpc = client
        .post(format!("{base_url}/rpc"))
        .header("Host", "e2e-kafuu-test.trycloudflare.com")
        .json(&json!({ "jsonrpc": "2.0", "id": 5, "method": "share/status", "params": {} }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_rpc.status(), 401);

    // 5. ?token= handoff sets HttpOnly cookie and redirects
    let handoff = client
        .get(format!("{base_url}/?token=secret-pin-99"))
        .header("Host", "e2e-kafuu-test.trycloudflare.com")
        .send()
        .await
        .unwrap();
    assert_eq!(handoff.status(), 302);
    let set_cookie = handoff
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(set_cookie.contains("kafuu_share_token=secret-pin-99"));
    assert!(set_cookie.contains("HttpOnly"));

    // 6. Remote authenticated caller: share/status redacts shareUrlWithToken, share/stop & source/getSnippet blocked
    let remote_status: Value = client
        .post(format!("{base_url}/rpc"))
        .header("Host", "e2e-kafuu-test.trycloudflare.com")
        .header("Authorization", "Bearer secret-pin-99")
        .json(&json!({ "jsonrpc": "2.0", "id": 6, "method": "share/status", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(remote_status["result"]["active"], true);
    assert_eq!(remote_status["result"]["protocol"], "http2");
    assert!(remote_status["result"].get("shareUrlWithToken").is_none());

    let remote_stop: Value = client
        .post(format!("{base_url}/rpc"))
        .header("Host", "e2e-kafuu-test.trycloudflare.com")
        .header("X-Kafuu-Token", "secret-pin-99")
        .json(&json!({ "jsonrpc": "2.0", "id": 7, "method": "share/stop", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(remote_stop["error"]["code"], -32005);

    let remote_snippet: Value = client
        .post(format!("{base_url}/rpc"))
        .header("Host", "e2e-kafuu-test.trycloudflare.com")
        .header("X-Kafuu-Token", "secret-pin-99")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "source/getSnippet",
            "params": { "filePath": "Controllers/OrdersController.cs", "line": 1 }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(remote_snippet["error"]["code"], -32005);

    // Remote read-only GET http/execute succeeds against wiremock
    let remote_get: Value = client
        .post(format!("{base_url}/rpc"))
        .header("Host", "e2e-kafuu-test.trycloudflare.com")
        .header("X-Kafuu-Token", "secret-pin-99")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "http/execute",
            "params": {
                "endpointId": get_ep_id,
                "baseUrl": backend.uri(),
                "pathParams": { "id": "42" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(remote_get["result"]["statusCode"], 200);

    // Remote read-only POST http/execute is blocked with -32005
    if let Some(post_ep) = post_ep {
        let post_ep_id = post_ep["endpointId"].as_str().unwrap();
        let remote_post: Value = client
            .post(format!("{base_url}/rpc"))
            .header("Host", "e2e-kafuu-test.trycloudflare.com")
            .header("X-Kafuu-Token", "secret-pin-99")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "http/execute",
                "params": {
                    "endpointId": post_ep_id,
                    "baseUrl": backend.uri()
                }
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(remote_post["error"]["code"], -32005);
    }

    // 7. Local host stops the tunnel cleanly
    let local_stop: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({ "jsonrpc": "2.0", "id": 11, "method": "share/stop", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(local_stop["result"]["stopped"], true);

    let after_stop: Value = client
        .post(format!("{base_url}/rpc"))
        .json(&json!({ "jsonrpc": "2.0", "id": 12, "method": "share/status", "params": {} }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(after_stop["result"]["active"], false);
}
