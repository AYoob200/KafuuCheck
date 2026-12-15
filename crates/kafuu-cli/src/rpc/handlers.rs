use crate::rpc::protocol::{
    RpcId, RpcRequest, RpcResponse, INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST,
    METHOD_NOT_FOUND, PARSE_ERROR,
};
use kafuu_core::tester::fixtures::RequestOverrides;
use kafuu_core::{KafuuError, WorkspaceEngine};
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use tokio::sync::RwLock;

#[derive(Debug, Default)]
pub struct SessionState {
    pub engine: Option<WorkspaceEngine>,
}

#[derive(Debug, Default)]
pub struct RpcSession {
    state: RwLock<SessionState>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceIndexParams {
    workspace_path: String,
    #[serde(default)]
    config_path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BuildFunctionMapParams {
    endpoint_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AffectedEndpointsParams {
    file_path: String,
    line: usize,
}

fn default_status_code() -> u16 {
    200
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveSnapshotParams {
    endpoint_id: String,
    #[serde(default = "default_status_code")]
    status_code: u16,
    response_body: serde_json::Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunEndpointParams {
    endpoint_id: String,
    #[serde(default)]
    request_overrides: Option<RequestOverrides>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvaluateEndpointParams {
    endpoint_id: String,
    #[serde(default)]
    request_overrides: Option<RequestOverrides>,
    #[serde(default)]
    include_edge_fuzz: Option<bool>,
}

impl RpcSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn set_engine(&self, engine: WorkspaceEngine) {
        let mut guard = self.state.write().await;
        guard.engine = Some(engine);
    }

    pub async fn dispatch(&self, raw_json: &str) -> Option<String> {
        let value: serde_json::Value = match serde_json::from_str(raw_json) {
            Ok(v) => v,
            Err(e) => {
                let resp =
                    RpcResponse::error(RpcId::Null, PARSE_ERROR, format!("parse error: {e}"));
                return serde_json::to_string(&resp).ok();
            }
        };

        let request: RpcRequest = match serde_json::from_value(value.clone()) {
            Ok(req) => req,
            Err(e) => {
                let id = value
                    .get("id")
                    .and_then(|v| serde_json::from_value::<RpcId>(v.clone()).ok())
                    .unwrap_or(RpcId::Null);
                let resp = RpcResponse::error(id, INVALID_REQUEST, format!("invalid request: {e}"));
                return serde_json::to_string(&resp).ok();
            }
        };

        if request.jsonrpc != "2.0" || request.method.trim().is_empty() {
            let id = request.id.unwrap_or(RpcId::Null);
            let resp = RpcResponse::error(id, INVALID_REQUEST, "invalid JSON-RPC 2.0 envelope");
            return serde_json::to_string(&resp).ok();
        }

        let Some(id) = request.id else {
            tracing::debug!(method = %request.method, "received JSON-RPC notification");
            return None;
        };

        let response = match request.method.as_str() {
            "engine/ping" => {
                let guard = self.state.read().await;
                let (frameworks, indexed_files) = match &guard.engine {
                    Some(engine) => (
                        engine.detected_frameworks().to_vec(),
                        engine.indexed_files(),
                    ),
                    None => (Vec::new(), 0),
                };
                RpcResponse::success(
                    id,
                    json!({
                        "version": env!("CARGO_PKG_VERSION"),
                        "detectedFrameworks": frameworks,
                        "indexedFiles": indexed_files,
                    }),
                )
            }
            "workspace/index" => {
                let params: WorkspaceIndexParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid workspace/index params: {e}"),
                        ))
                        .ok();
                    }
                };
                let workspace_root = PathBuf::from(params.workspace_path);
                let explicit_config = params.config_path.map(PathBuf::from);
                let join_res = tokio::task::spawn_blocking(move || {
                    WorkspaceEngine::index(workspace_root, explicit_config)
                })
                .await;

                match join_res {
                    Ok(Ok((engine, summary))) => {
                        let mut guard = self.state.write().await;
                        guard.engine = Some(engine);
                        match serde_json::to_value(summary) {
                            Ok(val) => RpcResponse::success(id, val),
                            Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                        }
                    }
                    Ok(Err(err)) => RpcResponse::from_kafuu_error(id, err),
                    Err(join_err) => RpcResponse::error(
                        id,
                        INTERNAL_ERROR,
                        format!("workspace/index task panicked: {join_err}"),
                    ),
                }
            }
            "map/listEndpoints" => {
                let guard = self.state.read().await;
                match &guard.engine {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => match serde_json::to_value(engine.list_endpoints()) {
                        Ok(val) => RpcResponse::success(id, val),
                        Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                    },
                }
            }
            "map/buildFunctionMap" => {
                let params: BuildFunctionMapParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid map/buildFunctionMap params: {e}"),
                        ))
                        .ok();
                    }
                };
                let guard = self.state.read().await;
                match &guard.engine {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => match engine.build_function_map(&params.endpoint_id) {
                        Ok(map) => match serde_json::to_value(map) {
                            Ok(val) => RpcResponse::success(id, val),
                            Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                        },
                        Err(err) => RpcResponse::from_kafuu_error(id, err),
                    },
                }
            }
            "map/affectedEndpoints" => {
                let params: AffectedEndpointsParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid map/affectedEndpoints params: {e}"),
                        ))
                        .ok();
                    }
                };
                let guard = self.state.read().await;
                match &guard.engine {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => {
                        let affected = engine.affected_endpoints(&params.file_path, params.line);
                        match serde_json::to_value(affected) {
                            Ok(val) => RpcResponse::success(id, val),
                            Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                        }
                    }
                }
            }
            "map/lintArchitecture" => {
                let guard = self.state.read().await;
                match &guard.engine {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => match engine.lint_architecture() {
                        Ok(violations) => match serde_json::to_value(violations) {
                            Ok(val) => RpcResponse::success(id, val),
                            Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                        },
                        Err(err) => RpcResponse::from_kafuu_error(id, err),
                    },
                }
            }
            "contract/saveSnapshot" => {
                let params: SaveSnapshotParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid contract/saveSnapshot params: {e}"),
                        ))
                        .ok();
                    }
                };
                let guard = self.state.read().await;
                match &guard.engine {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => {
                        match engine.save_snapshot(
                            &params.endpoint_id,
                            params.status_code,
                            &params.response_body,
                        ) {
                            Ok(contract) => match serde_json::to_value(contract) {
                                Ok(val) => RpcResponse::success(id, val),
                                Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                            },
                            Err(err) => RpcResponse::from_kafuu_error(id, err),
                        }
                    }
                }
            }
            "test/runEndpoint" => {
                let params: RunEndpointParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid test/runEndpoint params: {e}"),
                        ))
                        .ok();
                    }
                };
                let engine_opt = {
                    let guard = self.state.read().await;
                    guard.engine.clone()
                };
                match engine_opt {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => {
                        match engine
                            .run_endpoint(&params.endpoint_id, params.request_overrides.as_ref())
                            .await
                        {
                            Ok(metrics) => match serde_json::to_value(metrics) {
                                Ok(val) => RpcResponse::success(id, val),
                                Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                            },
                            Err(err) => RpcResponse::from_kafuu_error(id, err),
                        }
                    }
                }
            }
            "test/evaluate" => {
                let params: EvaluateEndpointParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid test/evaluate params: {e}"),
                        ))
                        .ok();
                    }
                };
                let engine_opt = {
                    let guard = self.state.read().await;
                    guard.engine.clone()
                };
                match engine_opt {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => {
                        match engine
                            .evaluate_endpoint(
                                &params.endpoint_id,
                                params.request_overrides.as_ref(),
                                params.include_edge_fuzz,
                            )
                            .await
                        {
                            Ok(scorecard) => match serde_json::to_value(scorecard) {
                                Ok(val) => RpcResponse::success(id, val),
                                Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                            },
                            Err(err) => RpcResponse::from_kafuu_error(id, err),
                        }
                    }
                }
            }
            unknown => RpcResponse::error(
                id,
                METHOD_NOT_FOUND,
                format!("method not found: '{unknown}'"),
            ),
        };

        serde_json::to_string(&response).ok()
    }
}
