//! Cross-function data-flow lineage, runtime value projection, and failure pinpointing models.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Origin of a data value flowing into a function parameter, field, or return value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "sourceKind", rename_all = "camelCase")]
pub enum DataFlowOrigin {
    /// Value bound from an HTTP route path parameter (`{id}`).
    HttpPath {
        /// Path parameter name.
        param: String,
    },
    /// Value bound from an HTTP query string parameter.
    HttpQuery {
        /// Query parameter name.
        param: String,
    },
    /// Value bound from an HTTP request header.
    HttpHeader {
        /// Header name.
        header: String,
    },
    /// Value bound from the HTTP request body (whole DTO or nested field path).
    HttpBody {
        /// Dot-separated field path inside the JSON body, or `None` for the root body.
        field_path: Option<String>,
    },
    /// Value extracted from the authenticated user principal / JWT claims.
    AuthClaim {
        /// Source expression (e.g., `"User.GetUserId()"` or `"req.user.sub"`).
        expression: String,
    },
    /// Value originating from an enclosing function parameter.
    NodeParam {
        /// Parameter identifier.
        param_name: String,
    },
    /// Value returned by another function call inside the caller.
    CallReturn {
        /// Callee `FunctionNode::id`.
        from_node_id: String,
        /// 1-based line number of the call site.
        call_site_line: usize,
    },
    /// Value constructed inline as a DTO/command/query (`new GetOrderQuery(id)`).
    ConstructedDto {
        /// Constructed DTO/command/query type name.
        dto_name: String,
        /// Ordered `(field_name, origin)` pairs for constructor arguments.
        field_origins: Vec<(String, DataFlowOrigin)>,
    },
    /// Compile-time literal value.
    Literal {
        /// Literal text preview.
        preview: String,
    },
    /// Unresolved expression origin.
    Unknown {
        /// Raw source expression.
        expression: String,
    },
}

/// Parameter-to-argument data-flow binding attached to a `CallEdge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArgFlowBinding {
    /// Calling `FunctionNode::id`.
    pub from_node_id: String,
    /// Target `FunctionNode::id`.
    pub to_node_id: String,
    /// 1-based line number of the call site.
    pub call_site_line: usize,
    /// 0-based argument position at the call site.
    pub arg_index: usize,
    /// Raw expression passed at the call site (e.g., `"dto.Number"`).
    pub caller_expression: String,
    /// Target parameter name in the callee, if known.
    pub callee_param_name: Option<String>,
    /// Target parameter type in the callee, if known.
    pub callee_param_type: Option<String>,
    /// Traced root origins back to HTTP request inputs or literals.
    pub root_origins: Vec<DataFlowOrigin>,
}

/// Per-node data-flow summary (incoming parameters, return origins, and transformations).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeDataFlow {
    /// `FunctionNode::id` described by this summary.
    pub node_id: String,
    /// `(param_name, root_origins)` for each incoming parameter.
    pub incoming_param_origins: Vec<(String, Vec<DataFlowOrigin>)>,
    /// Origins of values returned by this function.
    pub return_origins: Vec<DataFlowOrigin>,
    /// Concise human-readable data transformation summaries.
    pub transformations: Vec<String>,
}

/// Complete cross-function data-flow graph for a single HTTP endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataFlowGraph {
    /// `(entry_param_name, http_origin)` bindings at the HTTP entry boundary.
    pub entry_bindings: Vec<(String, DataFlowOrigin)>,
    /// Argument bindings along every resolved `CallEdge`.
    pub edge_bindings: Vec<ArgFlowBinding>,
    /// Per-node incoming/return data-flow summaries keyed by `FunctionNode::id`.
    pub node_flows: HashMap<String, NodeDataFlow>,
    /// Origins contributing to the final HTTP response.
    pub response_origins: Vec<DataFlowOrigin>,
}

/// Runtime execution status projected or observed on a `FunctionNode` after `http/execute`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FlowStepStatus {
    /// Confirmed executed via runtime telemetry (OTLP or Server-Timing).
    ExecutedExact,
    /// Request data is projected to have reached this node cleanly.
    ReachedProjected,
    /// Request was blocked at an auth guard before entering this node.
    BlockedAtGuard,
    /// Execution failed at this node (`4xx` validation or `5xx` error).
    FailedHere,
    /// Node was not reached due to an earlier failure, guard block, or untaken branch.
    NotReached,
}

/// Fidelity tier of the execution path and per-function timing data.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TraceMode {
    /// Zero-injection heuristic reachability and status-aware branch pruning.
    #[default]
    Projected,
    /// Per-function durations parsed from HTTP `Server-Timing` / `X-Kafuu-Trace` headers.
    ServerTiming,
    /// Exact runtime spans ingested via OTLP/HTTP JSON (`POST /v1/traces`) or `/telemetry/spans`.
    ExactTelemetry,
}

/// Source of timing data attached to an individual `LiveFlowStep`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimingSource {
    /// Measured from an OTLP / custom runtime telemetry span.
    ExactTelemetry,
    /// Measured from an HTTP `Server-Timing` response header.
    ServerTiming,
    /// Upper-bound / projected estimate from total HTTP duration.
    Projected,
}

/// Canonical runtime telemetry span ingested from OTLP/HTTP JSON or custom `/telemetry/spans`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSpan {
    /// Lowercase hex W3C trace ID.
    pub trace_id: String,
    /// Span identifier.
    pub span_id: String,
    /// Optional parent span identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_span_id: Option<String>,
    /// Span operation name (e.g., `"OrdersController.GetById"` or `"FindByIdAsync"`).
    pub name: String,
    /// Optional `code.namespace` semantic attribute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_namespace: Option<String>,
    /// Optional `code.function` semantic attribute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_function: Option<String>,
    /// Optional `code.filepath` semantic attribute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_filepath: Option<String>,
    /// Optional 1-based `code.lineno` semantic attribute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code_lineno: Option<usize>,
    /// Span start timestamp in Unix nanoseconds.
    pub start_time_ns: u64,
    /// Span end timestamp in Unix nanoseconds.
    pub end_time_ns: u64,
    /// Whether the span recorded an error status.
    #[serde(default)]
    pub is_error: bool,
    /// Optional branch/outcome label (e.g., `"Success"`, `"NotFound"`, `"Exception"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
}

/// Runtime projected or observed input/output values and timing for a single `FunctionNode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveFlowStep {
    /// `FunctionNode::id`.
    pub node_id: String,
    /// Concrete parameter values projected from the executed HTTP request.
    pub resolved_inputs: BTreeMap<String, serde_json::Value>,
    /// Projected output value (populated on the entry/response boundary).
    pub projected_output: Option<serde_json::Value>,
    /// Execution status for this node.
    pub status: FlowStepStatus,
    /// 1-based execution order (`#1`, `#2`, `#3`...) for reached/executed nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_order: Option<u32>,
    /// Inclusive wall duration in milliseconds (includes child calls).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inclusive_duration_ms: Option<f64>,
    /// Self wall duration in milliseconds (excludes direct child spans).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub self_duration_ms: Option<f64>,
    /// Percentage of the total HTTP request duration (`0.0..=100.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pct_of_total: Option<f64>,
    /// Branch or return outcome label (e.g., `"Success"`, `"NotFound"`, `"Failure"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_outcome: Option<String>,
    /// Source of timing data for this node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing_source: Option<TimingSource>,
}

/// Diagnostic pinpoint identifying where a `4xx` or `5xx` failure occurred.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailurePinpoint {
    /// Failure stage (`"authGuard"`, `"validation"`, `"handlerOrService"`, `"dataAccess"`, `"external"`).
    pub stage: String,
    /// Suspected `FunctionNode::id`, if localized.
    pub suspected_node_id: Option<String>,
    /// Guard/filter name if blocked by a guard or validation pipe.
    pub guard_name: Option<String>,
    /// Workspace-relative file path, if localized.
    pub file_path: Option<String>,
    /// 1-based line number, if localized.
    pub line: Option<usize>,
    /// Human-readable explanation of the failure localization.
    pub reason: String,
}

/// Live runtime data-flow overlay projected or observed onto an endpoint's `DataFlowGraph`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveFlowTrace {
    /// Per-node projected/observed values, status, and timing steps.
    pub steps: Vec<LiveFlowStep>,
    /// Failure stage pinpoint when HTTP status >= 400.
    pub failure_pinpoint: Option<FailurePinpoint>,
    /// Fidelity tier of this trace (`projected`, `serverTiming`, or `exactTelemetry`).
    #[serde(default)]
    pub trace_mode: TraceMode,
    /// Correlated W3C trace ID injected on the HTTP request, if enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
    /// Total measured HTTP request duration in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_duration_ms: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::json;

    #[test]
    fn dataflow_graph_and_live_trace_round_trip() {
        let graph = DataFlowGraph {
            entry_bindings: vec![(
                "id".to_string(),
                DataFlowOrigin::HttpPath {
                    param: "id".to_string(),
                },
            )],
            edge_bindings: vec![ArgFlowBinding {
                from_node_id: "A".to_string(),
                to_node_id: "B".to_string(),
                call_site_line: 25,
                arg_index: 0,
                caller_expression: "new GetOrderQuery(id)".to_string(),
                callee_param_name: Some("request".to_string()),
                callee_param_type: Some("GetOrderQuery".to_string()),
                root_origins: vec![DataFlowOrigin::ConstructedDto {
                    dto_name: "GetOrderQuery".to_string(),
                    field_origins: vec![(
                        "Id".to_string(),
                        DataFlowOrigin::HttpPath {
                            param: "id".to_string(),
                        },
                    )],
                }],
            }],
            node_flows: HashMap::new(),
            response_origins: vec![],
        };

        let val = serde_json::to_value(&graph).unwrap();
        assert_eq!(val["entryBindings"][0][1]["sourceKind"], "httpPath");
        assert_eq!(
            val["edgeBindings"][0]["rootOrigins"][0]["sourceKind"],
            "constructedDto"
        );
        let decoded: DataFlowGraph = serde_json::from_value(val).unwrap();
        assert_eq!(decoded, graph);

        let trace = LiveFlowTrace {
            steps: vec![LiveFlowStep {
                node_id: "A".to_string(),
                resolved_inputs: BTreeMap::from([("id".to_string(), json!("42"))]),
                projected_output: Some(json!({ "id": "42" })),
                status: FlowStepStatus::ReachedProjected,
                execution_order: Some(1),
                inclusive_duration_ms: Some(12.5),
                self_duration_ms: Some(4.0),
                pct_of_total: Some(100.0),
                branch_outcome: Some("Success".to_string()),
                timing_source: Some(TimingSource::ExactTelemetry),
            }],
            failure_pinpoint: None,
            trace_mode: TraceMode::ExactTelemetry,
            trace_id: Some("0123456789abcdef0123456789abcdef".to_string()),
            total_duration_ms: Some(12.5),
        };
        let trace_val = serde_json::to_value(&trace).unwrap();
        assert_eq!(trace_val["steps"][0]["status"], "reachedProjected");
        assert_eq!(trace_val["traceMode"], "exactTelemetry");
        let trace_decoded: LiveFlowTrace = serde_json::from_value(trace_val).unwrap();
        assert_eq!(trace_decoded, trace);

        // Legacy v2.3.x JSON without new fields still deserializes cleanly
        let legacy_val = json!({
            "steps": [{
                "nodeId": "A",
                "resolvedInputs": {},
                "projectedOutput": null,
                "status": "reachedProjected"
            }],
            "failurePinpoint": null
        });
        let legacy_decoded: LiveFlowTrace = serde_json::from_value(legacy_val).unwrap();
        assert_eq!(legacy_decoded.trace_mode, TraceMode::Projected);
        assert!(legacy_decoded.steps[0].execution_order.is_none());
    }
}
