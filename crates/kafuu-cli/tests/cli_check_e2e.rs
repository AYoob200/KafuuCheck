use assert_cmd::Command;
use serde_json::{json, Value};
use std::path::PathBuf;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn core_fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("kafuu-core")
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[test]
fn check_static_only_json_works_on_aspnet_and_nestjs() {
    let aspnet = core_fixture("aspnet_sample");
    let out = Command::cargo_bin("kafuu")
        .unwrap()
        .args(["check", "--workspace"])
        .arg(&aspnet)
        .args(["--static-only", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["staticOnly"], true);
    let endpoints = report["endpoints"].as_array().unwrap();
    assert_eq!(endpoints.len(), 3);
    let get_orders = endpoints
        .iter()
        .find(|e| e["endpoint"]["endpointId"] == "GET:/api/orders/{}")
        .unwrap();
    assert!(get_orders["nodeCount"].as_u64().unwrap() >= 3);

    let nest = core_fixture("nestjs_sample");
    let nest_out = Command::cargo_bin("kafuu")
        .unwrap()
        .args(["check", "--workspace"])
        .arg(&nest)
        .args(["--static-only", "--format", "json"])
        .output()
        .unwrap();
    assert!(nest_out.status.success());
    let nest_report: Value = serde_json::from_slice(&nest_out.stdout).unwrap();
    assert_eq!(nest_report["endpoints"].as_array().unwrap().len(), 3);
}

#[tokio::test]
async fn check_live_healthy_backend_writes_empty_sarif_results() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/00000000-0000-0000-0000-000000000001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "number": "ORD-1",
            "notes": null,
            "customer": { "email": "user@example.com" }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/orders"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/health/live"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "ok" })))
        .mount(&server)
        .await;

    let temp = TempDir::new().unwrap();
    let sarif_path = temp.path().join("report.sarif");
    let openapi_path = core_fixture("openapi_samples").join("orders_v30.json");
    let aspnet = core_fixture("aspnet_sample");

    let out = Command::cargo_bin("kafuu")
        .unwrap()
        .args(["check", "--workspace"])
        .arg(&aspnet)
        .args(["--base-url", &server.uri(), "--openapi"])
        .arg(&openapi_path)
        .args([
            "--endpoint",
            "GET:/api/orders/{}",
            "--format",
            "sarif",
            "--output",
        ])
        .arg(&sarif_path)
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(0));
    let sarif: Value =
        serde_json::from_str(&std::fs::read_to_string(&sarif_path).unwrap()).unwrap();
    assert_eq!(sarif["version"], "2.1.0");
    assert_eq!(sarif["runs"][0]["results"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn check_broken_backend_with_fuzz_emits_exit_1_and_sarif_errors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/00000000-0000-0000-0000-000000000001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "00000000-0000-0000-0000-000000000001"
            // missing required "number"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/orders/__kafuu_invalid_type__"))
        .respond_with(ResponseTemplate::new(500).set_body_string(
            "System.NullReferenceException\n   at OrdersController.GetById(Guid id) in Controllers/OrdersController.cs:line 24",
        ))
        .mount(&server)
        .await;

    let openapi_path = core_fixture("openapi_samples").join("orders_v30.json");
    let aspnet = core_fixture("aspnet_sample");

    let out = Command::cargo_bin("kafuu")
        .unwrap()
        .args(["check", "--workspace"])
        .arg(&aspnet)
        .args(["--base-url", &server.uri(), "--openapi"])
        .arg(&openapi_path)
        .args([
            "--endpoint",
            "GET:/api/orders/{}",
            "--fuzz",
            "--format",
            "sarif",
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    let sarif: Value = serde_json::from_slice(&out.stdout).unwrap();
    let results = sarif["runs"][0]["results"].as_array().unwrap();
    assert!(results.iter().any(|r| r["ruleId"] == "KAFUU001"
        && r["level"] == "error"
        && r["locations"][0]["physicalLocation"]["artifactLocation"]["uri"]
            == "Controllers/OrdersController.cs"));
    assert!(results
        .iter()
        .any(|r| r["ruleId"] == "KAFUU004" && r["level"] == "error"));
}

#[tokio::test]
async fn check_fail_on_warn_escalates_undocumented_extra_field() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/00000000-0000-0000-0000-000000000001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "number": "ORD-1",
            "secretInternalFlag": true
        })))
        .mount(&server)
        .await;

    let openapi_path = core_fixture("openapi_samples").join("orders_v30.json");
    let aspnet = core_fixture("aspnet_sample");

    let warn_out = Command::cargo_bin("kafuu")
        .unwrap()
        .args(["check", "--workspace"])
        .arg(&aspnet)
        .args(["--base-url", &server.uri(), "--openapi"])
        .arg(&openapi_path)
        .args(["--endpoint", "GET:/api/orders/{}"])
        .output()
        .unwrap();
    assert_eq!(warn_out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&warn_out.stdout).contains("WARN"));

    let fail_out = Command::cargo_bin("kafuu")
        .unwrap()
        .args(["check", "--workspace"])
        .arg(&aspnet)
        .args(["--base-url", &server.uri(), "--openapi"])
        .arg(&openapi_path)
        .args(["--endpoint", "GET:/api/orders/{}", "--fail-on-warn"])
        .output()
        .unwrap();
    assert_eq!(fail_out.status.code(), Some(1));
}

#[test]
fn check_unreachable_server_returns_exit_code_2() {
    let aspnet = core_fixture("aspnet_sample");
    let out = Command::cargo_bin("kafuu")
        .unwrap()
        .args(["check", "--workspace"])
        .arg(&aspnet)
        .args(["--base-url", "http://127.0.0.1:1"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}
