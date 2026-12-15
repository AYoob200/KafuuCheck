use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn frame_message(json: &str) -> Vec<u8> {
    let bytes = json.as_bytes();
    let mut out = format!("Content-Length: {}\r\n\r\n", bytes.len()).into_bytes();
    out.extend_from_slice(bytes);
    out
}

fn parse_all_frames(mut bytes: &[u8]) -> Vec<serde_json::Value> {
    let mut frames = Vec::new();
    while !bytes.is_empty() {
        let header_end = bytes
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("stdout must contain only valid LSP Content-Length frames");
        let header_str = std::str::from_utf8(&bytes[..header_end]).unwrap();
        let len: usize = header_str
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("content-length") {
                    v.trim().parse::<usize>().ok()
                } else {
                    None
                }
            })
            .expect("frame missing Content-Length");

        let body_start = header_end + 4;
        let body_end = body_start + len;
        let body = &bytes[body_start..body_end];
        let parsed: serde_json::Value = serde_json::from_slice(body).unwrap();
        frames.push(parsed);
        bytes = &bytes[body_end..];
    }
    frames
}

#[test]
fn stdio_rpc_handles_ping_unknown_method_and_parse_error_with_pure_stdout() {
    let bin = assert_cmd::cargo::cargo_bin!("kafuu");
    let mut child = Command::new(bin)
        .arg("--stdio")
        .env("RUST_LOG", "debug")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn kafuucheck --stdio");

    {
        let stdin = child.stdin.as_mut().unwrap();
        stdin
            .write_all(&frame_message(
                r#"{"jsonrpc":"2.0","id":1,"method":"engine/ping","params":{}}"#,
            ))
            .unwrap();
        stdin
            .write_all(&frame_message(
                r#"{"jsonrpc":"2.0","id":2,"method":"foo/bar"}"#,
            ))
            .unwrap();
        stdin.write_all(&frame_message("{bad")).unwrap();
        stdin.flush().unwrap();
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "process exited with {:?}, stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    let frames = parse_all_frames(&output.stdout);
    assert_eq!(frames.len(), 3);

    assert_eq!(frames[0]["id"], 1);
    assert_eq!(frames[0]["result"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(frames[0]["result"]["indexedFiles"], 0);

    assert_eq!(frames[1]["id"], 2);
    assert_eq!(frames[1]["error"]["code"], -32601);

    assert!(frames[2]["id"].is_null());
    assert_eq!(frames[2]["error"]["code"], -32700);
}

#[test]
fn stdio_rpc_indexes_workspace_and_serves_map_queries() {
    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("kafuu-core")
        .join("tests")
        .join("fixtures")
        .join("aspnet_sample");
    let fixture_str = fixture_root.to_string_lossy().replace('\\', "/");

    let bin = assert_cmd::cargo::cargo_bin!("kafuu");
    let mut child = Command::new(bin)
        .arg("--stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn kafuucheck --stdio");

    {
        let stdin = child.stdin.as_mut().unwrap();
        stdin
            .write_all(&frame_message(
                r#"{"jsonrpc":"2.0","id":1,"method":"map/listEndpoints","params":{}}"#,
            ))
            .unwrap();

        let index_req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "workspace/index",
            "params": { "workspacePath": fixture_str }
        });
        stdin
            .write_all(&frame_message(&index_req.to_string()))
            .unwrap();

        stdin
            .write_all(&frame_message(
                r#"{"jsonrpc":"2.0","id":3,"method":"map/listEndpoints","params":{}}"#,
            ))
            .unwrap();

        stdin
            .write_all(&frame_message(
                r#"{"jsonrpc":"2.0","id":4,"method":"map/buildFunctionMap","params":{"endpointId":"GET:/api/orders/{}"}}"#,
            ))
            .unwrap();

        stdin
            .write_all(&frame_message(
                r#"{"jsonrpc":"2.0","id":5,"method":"map/affectedEndpoints","params":{"filePath":"Data/OrderRepository.cs","line":42}}"#,
            ))
            .unwrap();

        stdin.flush().unwrap();
    }

    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());

    let frames = parse_all_frames(&output.stdout);
    assert_eq!(frames.len(), 5);

    // 1. Before indexing -> -32001 WORKSPACE_NOT_INDEXED
    assert_eq!(frames[0]["error"]["code"], -32001);

    // 2. workspace/index -> IndexSummary
    assert_eq!(frames[1]["result"]["filesScanned"], 5);
    assert_eq!(frames[1]["result"]["endpointsFound"], 3);

    // 3. map/listEndpoints -> 3 endpoints
    assert_eq!(frames[2]["result"].as_array().unwrap().len(), 3);

    // 4. map/buildFunctionMap -> FunctionMap for GET:/api/orders/{}
    assert_eq!(
        frames[3]["result"]["endpoint"]["endpointId"],
        "GET:/api/orders/{}"
    );
    assert!(frames[3]["result"]["edges"].as_array().unwrap().len() >= 3);

    // 5. map/affectedEndpoints -> GET:/api/orders/{}
    let affected = frames[4]["result"].as_array().unwrap();
    assert_eq!(affected.len(), 1);
    assert_eq!(affected[0]["endpointId"], "GET:/api/orders/{}");
}

#[tokio::test]
async fn stdio_rpc_runs_snapshot_probe_and_evaluate_end_to_end() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/orders/00000000-0000-0000-0000-000000000001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "id": "00000000-0000-0000-0000-000000000001",
            "number": "ORD-100"
        })))
        .mount(&server)
        .await;

    let temp = tempfile::TempDir::new().unwrap();
    let controller_dir = temp.path().join("Controllers");
    std::fs::create_dir_all(&controller_dir).unwrap();
    std::fs::write(
        controller_dir.join("OrdersController.cs"),
        r#"
using Microsoft.AspNetCore.Mvc;
[ApiController]
[Route("api/[controller]")]
public class OrdersController : ControllerBase
{
    [HttpGet("{id:guid}")]
    public void GetById(Guid id) {}
}
"#,
    )
    .unwrap();

    let workspace_str = temp.path().to_string_lossy().replace('\\', "/");
    let bin = assert_cmd::cargo::cargo_bin!("kafuu");
    let mut child = Command::new(bin)
        .arg("--stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn kafuucheck --stdio");

    {
        let stdin = child.stdin.as_mut().unwrap();
        let req1 = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "workspace/index",
            "params": { "workspacePath": workspace_str }
        });
        let req2 = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "contract/saveSnapshot",
            "params": {
                "endpointId": "GET:/api/orders/{}",
                "statusCode": 200,
                "responseBody": {
                    "id": "00000000-0000-0000-0000-000000000001",
                    "number": "ORD-100"
                }
            }
        });
        let req3 = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "test/runEndpoint",
            "params": {
                "endpointId": "GET:/api/orders/{}",
                "requestOverrides": { "baseUrl": server.uri() }
            }
        });
        let req4 = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "test/evaluate",
            "params": {
                "endpointId": "GET:/api/orders/{}",
                "requestOverrides": { "baseUrl": server.uri() },
                "includeEdgeFuzz": false
            }
        });

        for req in [req1, req2, req3, req4] {
            stdin.write_all(&frame_message(&req.to_string())).unwrap();
        }
        stdin.flush().unwrap();
    }

    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());

    let frames = parse_all_frames(&output.stdout);
    assert_eq!(frames.len(), 4);
    assert_eq!(frames[0]["result"]["endpointsFound"], 1);
    assert_eq!(frames[1]["result"]["endpointId"], "GET:/api/orders/{}");
    assert_eq!(frames[2]["result"]["statusCode"], 200);
    assert_eq!(frames[3]["result"]["overallVerdict"], "pass");
}

#[tokio::test]
async fn stdio_rpc_serves_v2_swagger_openapi_execute_history_dataflow_and_path_jailed_snippet() {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/orders"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "id": 1, "number": "ORD-9" })),
        )
        .mount(&server)
        .await;

    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("kafuu-core")
        .join("tests")
        .join("fixtures")
        .join("aspnet_sample");
    let workspace_str = fixture_root.to_string_lossy().replace('\\', "/");

    let mut payload = Vec::new();
    payload.extend_from_slice(&frame_message(&format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"workspace/index","params":{{"workspacePath":"{workspace_str}"}}}}"#
    )));
    payload.extend_from_slice(&frame_message(
        r#"{"jsonrpc":"2.0","id":2,"method":"swagger/listSchemas","params":{}}"#,
    ));
    payload.extend_from_slice(&frame_message(
        r#"{"jsonrpc":"2.0","id":3,"method":"swagger/getEndpointSpec","params":{"endpointId":"POST:/api/orders"}}"#,
    ));
    payload.extend_from_slice(&frame_message(
        r#"{"jsonrpc":"2.0","id":4,"method":"contract/exportOpenApi","params":{"title":"Test","version":"2.0.0"}}"#,
    ));
    payload.extend_from_slice(&frame_message(&format!(
        r#"{{"jsonrpc":"2.0","id":5,"method":"http/execute","params":{{"endpointId":"POST:/api/orders","baseUrl":"{}","body":{{"kind":"json","value":{{"Number":"ORD-9"}}}}}}}}"#,
        server.uri()
    )));
    payload.extend_from_slice(&frame_message(
        r#"{"jsonrpc":"2.0","id":6,"method":"http/history","params":{"endpointId":"POST:/api/orders"}}"#,
    ));
    payload.extend_from_slice(&frame_message(
        r#"{"jsonrpc":"2.0","id":7,"method":"flow/getDataFlow","params":{"endpointId":"POST:/api/orders"}}"#,
    ));
    payload.extend_from_slice(&frame_message(
        r#"{"jsonrpc":"2.0","id":8,"method":"source/getSnippet","params":{"filePath":"Controllers/OrdersController.cs","line":31,"contextLines":3}}"#,
    ));
    payload.extend_from_slice(&frame_message(
        r#"{"jsonrpc":"2.0","id":9,"method":"source/getSnippet","params":{"filePath":"../secrets.txt","line":1}}"#,
    ));
    payload.extend_from_slice(&frame_message(
        r#"{"jsonrpc":"2.0","id":10,"method":"source/getSnippet","params":{"filePath":".env","line":1}}"#,
    ));

    let bin = env!("CARGO_BIN_EXE_kafuu");
    let mut child = Command::new(bin)
        .arg("--stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn kafuu --stdio");

    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(&payload).unwrap();
    }

    let output = child.wait_with_output().expect("wait_with_output");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let frames = parse_all_frames(&output.stdout);
    assert_eq!(frames.len(), 10);

    // 2: swagger/listSchemas
    assert!(frames[1]["result"]
        .as_array()
        .is_some_and(|a| !a.is_empty()));
    // 3: swagger/getEndpointSpec
    assert_eq!(
        frames[2]["result"]["endpoint"]["endpointId"],
        "POST:/api/orders"
    );
    assert!(frames[2]["result"]["sampleRequestBody"].is_object());
    // 4: contract/exportOpenApi
    assert_eq!(frames[3]["result"]["openapi"], "3.1.0");
    // 5: http/execute
    assert_eq!(frames[4]["result"]["statusCode"], 200);
    // 6: http/history
    assert_eq!(frames[5]["result"].as_array().unwrap().len(), 1);
    // 7: flow/getDataFlow
    assert!(!frames[6]["result"]["dataFlow"]["entryBindings"]
        .as_array()
        .unwrap()
        .is_empty());
    // 8: source/getSnippet valid
    assert_eq!(frames[7]["result"]["language"], "csharp");
    assert!(frames[7]["result"]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["isTarget"] == true));
    // 9 & 10: path traversal & .env -> SECURITY_ERROR (-32005)
    assert_eq!(frames[8]["error"]["code"], -32005);
    assert_eq!(frames[9]["error"]["code"], -32005);
}
