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
    assert_eq!(frames[0]["result"]["version"], "0.1.0");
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
