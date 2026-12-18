use crate::rpc::protocol::{
    RpcId, RpcRequest, RpcResponse, INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST,
    METHOD_NOT_FOUND, PARSE_ERROR, SECURITY_ERROR,
};
use crate::rpc::share_guard::{generate_share_token, RequestOrigin, SharePolicy};
use crate::rpc::telemetry::TraceSpanStore;
use crate::tunnel::{TunnelLaunchSpec, TunnelManager};
use kafuu_core::model::{
    HttpExecutionResult, InteractiveRequest, ShareStartOptions, ShareTarget, TunnelStatus,
};
use kafuu_core::tester::fixtures::RequestOverrides;
use kafuu_core::tester::span_matcher::apply_runtime_spans_to_trace;
use kafuu_core::{KafuuError, WorkspaceEngine};
use serde::Deserialize;
use serde_json::json;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

const MAX_HISTORY_ENTRIES: usize = 50;

#[derive(Debug, Default)]
pub struct SessionState {
    pub engine: Option<WorkspaceEngine>,
    pub history: VecDeque<HttpExecutionResult>,
    pub next_execution_id: u64,
}

#[derive(Debug, Default)]
pub struct RpcSession {
    state: RwLock<SessionState>,
    share_policy: Arc<RwLock<SharePolicy>>,
    tunnel_manager: TunnelManager,
    local_studio_url: RwLock<Option<String>>,
    cloudflared_bin_override: RwLock<Option<PathBuf>>,
    telemetry_store: Arc<TraceSpanStore>,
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EndpointIdParams {
    endpoint_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportOpenApiParams {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpHistoryParams {
    #[serde(default)]
    endpoint_id: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

fn default_context_lines() -> usize {
    12
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceSnippetParams {
    file_path: String,
    line: usize,
    #[serde(default = "default_context_lines")]
    context_lines: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TelemetryGetTraceParams {
    trace_id: String,
}

impl RpcSession {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn telemetry_store(&self) -> Arc<TraceSpanStore> {
        Arc::clone(&self.telemetry_store)
    }

    pub async fn set_engine(&self, engine: WorkspaceEngine) {
        let max_traces = engine.config().telemetry.max_retained_traces;
        self.telemetry_store.set_max_traces(max_traces).await;
        let mut guard = self.state.write().await;
        guard.engine = Some(engine);
    }

    pub fn share_policy(&self) -> Arc<RwLock<SharePolicy>> {
        Arc::clone(&self.share_policy)
    }

    pub async fn set_share_policy(&self, policy: SharePolicy) {
        let mut guard = self.share_policy.write().await;
        *guard = policy;
    }

    pub async fn set_local_studio_url(&self, url: String) {
        let mut guard = self.local_studio_url.write().await;
        *guard = Some(url);
    }

    pub async fn set_cloudflared_bin(&self, bin: Option<PathBuf>) {
        let mut guard = self.cloudflared_bin_override.write().await;
        *guard = bin;
    }

    pub async fn share_status(&self) -> TunnelStatus {
        self.tunnel_manager.status().await
    }

    pub async fn start_share_tunnel(
        &self,
        opts: ShareStartOptions,
    ) -> anyhow::Result<TunnelStatus> {
        let (share_cfg, api_base_url) = {
            let guard = self.state.read().await;
            match &guard.engine {
                Some(engine) => (
                    engine.config().share.clone(),
                    Some(engine.config().server.base_url.clone()),
                ),
                None => (Default::default(), None),
            }
        };

        let target = opts.target.unwrap_or(ShareTarget::Studio);
        let protocol = opts.protocol.unwrap_or(share_cfg.protocol);
        let target_url = match target {
            ShareTarget::Studio => self
                .local_studio_url
                .read()
                .await
                .clone()
                .unwrap_or_else(|| "http://127.0.0.1:7070".to_string()),
            ShareTarget::Api => api_base_url.unwrap_or_else(|| "http://127.0.0.1:5000".to_string()),
        };

        let read_only = opts.read_only.unwrap_or(share_cfg.default_read_only);
        let auth_enabled = opts.require_token.unwrap_or(share_cfg.require_token);
        let share_token = if auth_enabled {
            let explicit = opts.token.filter(|t| !t.trim().is_empty());
            Some(explicit.unwrap_or_else(generate_share_token))
        } else {
            None
        };

        let bin_override = self.cloudflared_bin_override.read().await.clone();
        let cloudflared_bin =
            bin_override.or_else(|| share_cfg.cloudflared_path.map(PathBuf::from));

        self.set_share_policy(SharePolicy {
            token: share_token.clone(),
            read_only,
        })
        .await;

        let launch_res = self
            .tunnel_manager
            .start(TunnelLaunchSpec {
                target,
                protocol,
                target_url,
                cloudflared_bin,
                startup_timeout: Duration::from_secs(share_cfg.startup_timeout_secs),
                read_only,
                auth_enabled,
                share_token,
            })
            .await;

        if launch_res.is_err() {
            self.set_share_policy(SharePolicy::default()).await;
        }
        launch_res
    }

    pub async fn stop_share_tunnel(&self) -> bool {
        let stopped = self.tunnel_manager.stop().await;
        self.set_share_policy(SharePolicy::default()).await;
        stopped
    }

    pub async fn dispatch(&self, raw_json: &str) -> Option<String> {
        self.dispatch_with_origin(raw_json, RequestOrigin::Local)
            .await
    }

    pub async fn dispatch_with_origin(
        &self,
        raw_json: &str,
        origin: RequestOrigin,
    ) -> Option<String> {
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

        if origin == RequestOrigin::Remote {
            let policy = self.share_policy.read().await.clone();
            if matches!(
                request.method.as_str(),
                "share/start" | "share/stop" | "workspace/index" | "contract/saveSnapshot"
            ) {
                let resp = RpcResponse::error(
                    id,
                    SECURITY_ERROR,
                    format!(
                        "method '{}' is restricted to the local host",
                        request.method
                    ),
                );
                return serde_json::to_string(&resp).ok();
            }
            if policy.read_only && request.method == "source/getSnippet" {
                let resp = RpcResponse::error(
                    id,
                    SECURITY_ERROR,
                    "source/getSnippet is disabled in read-only share mode",
                );
                return serde_json::to_string(&resp).ok();
            }
        }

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
            "api/getEndpointSpec" => {
                let params: EndpointIdParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid api/getEndpointSpec params: {e}"),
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
                    Some(engine) => match engine.get_endpoint_spec(&params.endpoint_id).await {
                        Ok(spec) => match serde_json::to_value(spec) {
                            Ok(val) => RpcResponse::success(id, val),
                            Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                        },
                        Err(err) => RpcResponse::from_kafuu_error(id, err),
                    },
                }
            }
            "api/listSchemas" => {
                let guard = self.state.read().await;
                match &guard.engine {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => match serde_json::to_value(engine.list_dto_schemas()) {
                        Ok(val) => RpcResponse::success(id, val),
                        Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                    },
                }
            }
            "contract/exportOpenApi" => {
                let params: ExportOpenApiParams = if request.params.is_null() {
                    ExportOpenApiParams {
                        title: None,
                        version: None,
                    }
                } else {
                    match serde_json::from_value(request.params) {
                        Ok(p) => p,
                        Err(e) => {
                            return serde_json::to_string(&RpcResponse::error(
                                id,
                                INVALID_PARAMS,
                                format!("invalid contract/exportOpenApi params: {e}"),
                            ))
                            .ok();
                        }
                    }
                };
                let guard = self.state.read().await;
                match &guard.engine {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => RpcResponse::success(
                        id,
                        engine
                            .export_openapi_31(params.title.as_deref(), params.version.as_deref()),
                    ),
                }
            }
            "http/execute" => {
                let req: InteractiveRequest = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid http/execute params: {e}"),
                        ))
                        .ok();
                    }
                };
                let (engine_opt, exec_id) = {
                    let mut guard = self.state.write().await;
                    guard.next_execution_id += 1;
                    let eid = guard.next_execution_id;
                    (guard.engine.clone(), eid)
                };
                match engine_opt {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => {
                        if origin == RequestOrigin::Remote
                            && self.share_policy.read().await.read_only
                        {
                            if let Ok(spec) = engine.get_endpoint_spec(&req.endpoint_id).await {
                                if spec.endpoint.http_method.is_mutating() {
                                    return serde_json::to_string(&RpcResponse::error(
                                        id,
                                        SECURITY_ERROR,
                                        "mutating HTTP methods are disabled in read-only share mode",
                                    ))
                                    .ok();
                                }
                            }
                        }
                        match engine.execute_interactive(exec_id, &req).await {
                            Ok(mut result) => {
                                let tel_cfg = engine.config().telemetry.clone();
                                if tel_cfg.enabled {
                                    if let Some(ref mut flow_trace) = result.flow_trace {
                                        if let Some(tid) = flow_trace.trace_id.clone() {
                                            let spans = self
                                                .telemetry_store
                                                .wait_for_trace(
                                                    &tid,
                                                    Duration::from_millis(tel_cfg.span_wait_ms),
                                                )
                                                .await;
                                            if !spans.is_empty() {
                                                if let Ok(map) =
                                                    engine.build_function_map(&req.endpoint_id)
                                                {
                                                    apply_runtime_spans_to_trace(
                                                        flow_trace,
                                                        &map,
                                                        &spans,
                                                        result.duration_ms,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                                {
                                    let mut guard = self.state.write().await;
                                    guard.history.push_front(result.clone());
                                    while guard.history.len() > MAX_HISTORY_ENTRIES {
                                        guard.history.pop_back();
                                    }
                                }
                                match serde_json::to_value(result) {
                                    Ok(val) => RpcResponse::success(id, val),
                                    Err(e) => {
                                        RpcResponse::from_kafuu_error(id, KafuuError::Json(e))
                                    }
                                }
                            }
                            Err(err) => RpcResponse::from_kafuu_error(id, err),
                        }
                    }
                }
            }
            "http/history" => {
                let params: HttpHistoryParams = if request.params.is_null() {
                    HttpHistoryParams {
                        endpoint_id: None,
                        limit: None,
                    }
                } else {
                    match serde_json::from_value(request.params) {
                        Ok(p) => p,
                        Err(e) => {
                            return serde_json::to_string(&RpcResponse::error(
                                id,
                                INVALID_PARAMS,
                                format!("invalid http/history params: {e}"),
                            ))
                            .ok();
                        }
                    }
                };
                let guard = self.state.read().await;
                let limit = params.limit.unwrap_or(MAX_HISTORY_ENTRIES);
                let items: Vec<HttpExecutionResult> = guard
                    .history
                    .iter()
                    .filter(|h| match params.endpoint_id.as_deref() {
                        None => true,
                        Some(eid) => h.endpoint_id == eid,
                    })
                    .take(limit)
                    .cloned()
                    .collect();
                match serde_json::to_value(items) {
                    Ok(val) => RpcResponse::success(id, val),
                    Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                }
            }
            "flow/getDataFlow" => {
                let params: EndpointIdParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid flow/getDataFlow params: {e}"),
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
            "source/getSnippet" => {
                let params: SourceSnippetParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid source/getSnippet params: {e}"),
                        ))
                        .ok();
                    }
                };
                let guard = self.state.read().await;
                match &guard.engine {
                    None => RpcResponse::from_kafuu_error(id, KafuuError::WorkspaceNotIndexed),
                    Some(engine) => match engine.get_source_snippet(
                        &params.file_path,
                        params.line,
                        params.context_lines,
                    ) {
                        Ok(snippet) => match serde_json::to_value(snippet) {
                            Ok(val) => RpcResponse::success(id, val),
                            Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                        },
                        Err(err) => RpcResponse::from_kafuu_error(id, err),
                    },
                }
            }
            "share/status" => {
                let status = self.share_status().await;
                let payload = if origin == RequestOrigin::Remote {
                    status.redacted_for_remote()
                } else {
                    status
                };
                match serde_json::to_value(payload) {
                    Ok(val) => RpcResponse::success(id, val),
                    Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                }
            }
            "share/start" => {
                let params: ShareStartOptions = if request.params.is_null() {
                    ShareStartOptions::default()
                } else {
                    match serde_json::from_value(request.params) {
                        Ok(p) => p,
                        Err(e) => {
                            return serde_json::to_string(&RpcResponse::error(
                                id,
                                INVALID_PARAMS,
                                format!("invalid share/start params: {e}"),
                            ))
                            .ok();
                        }
                    }
                };
                match self.start_share_tunnel(params).await {
                    Ok(status) => match serde_json::to_value(status) {
                        Ok(val) => RpcResponse::success(id, val),
                        Err(e) => RpcResponse::from_kafuu_error(id, KafuuError::Json(e)),
                    },
                    Err(err) => RpcResponse::error(id, INTERNAL_ERROR, err.to_string()),
                }
            }
            "share/stop" => {
                let stopped = self.stop_share_tunnel().await;
                RpcResponse::success(id, json!({ "stopped": stopped }))
            }
            "telemetry/status" => {
                let (retained_traces, total_spans_ingested) = self.telemetry_store.stats().await;
                let enabled = {
                    let guard = self.state.read().await;
                    guard
                        .engine
                        .as_ref()
                        .map_or(true, |e| e.config().telemetry.enabled)
                };
                let studio_base = self
                    .local_studio_url
                    .read()
                    .await
                    .clone()
                    .unwrap_or_else(|| "http://127.0.0.1:7070".to_string());
                RpcResponse::success(
                    id,
                    json!({
                        "enabled": enabled,
                        "otlpEndpoint": format!("{studio_base}/v1/traces"),
                        "customEndpoint": format!("{studio_base}/telemetry/spans"),
                        "retainedTraces": retained_traces,
                        "totalSpansIngested": total_spans_ingested,
                    }),
                )
            }
            "telemetry/getTrace" => {
                let params: TelemetryGetTraceParams = match serde_json::from_value(request.params) {
                    Ok(p) => p,
                    Err(e) => {
                        return serde_json::to_string(&RpcResponse::error(
                            id,
                            INVALID_PARAMS,
                            format!("invalid telemetry/getTrace params: {e}"),
                        ))
                        .ok();
                    }
                };
                let spans = self.telemetry_store.get_trace(&params.trace_id).await;
                RpcResponse::success(
                    id,
                    json!({
                        "traceId": params.trace_id.to_ascii_lowercase(),
                        "spans": spans,
                    }),
                )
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
