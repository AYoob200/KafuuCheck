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

/// Runtime execution status projected onto a `FunctionNode` after `http/execute`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FlowStepStatus {
    /// Request data is projected to have reached this node cleanly.
    ReachedProjected,
    /// Request was blocked at an auth guard before entering this node.
    BlockedAtGuard,
    /// Execution failed at this node (`4xx` validation or `5xx` error).
    FailedHere,
    /// Node was not reached due to an earlier failure or guard block.
    NotReached,
}

/// Runtime projected input/output values for a single `FunctionNode`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveFlowStep {
    /// `FunctionNode::id`.
    pub node_id: String,
    /// Concrete parameter values projected from the executed HTTP request.
    pub resolved_inputs: BTreeMap<String, serde_json::Value>,
    /// Projected output value (populated on the entry/response boundary).
    pub projected_output: Option<serde_json::Value>,
    /// Projected execution status for this node.
    pub status: FlowStepStatus,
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

/// Live runtime data-flow overlay projected onto an endpoint's `DataFlowGraph`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveFlowTrace {
    /// Per-node projected values and status steps.
    pub steps: Vec<LiveFlowStep>,
    /// Failure stage pinpoint when HTTP status >= 400.
    pub failure_pinpoint: Option<FailurePinpoint>,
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
            }],
            failure_pinpoint: None,
        };
        let trace_val = serde_json::to_value(&trace).unwrap();
        assert_eq!(trace_val["steps"][0]["status"], "reachedProjected");
        let trace_decoded: LiveFlowTrace = serde_json::from_value(trace_val).unwrap();
        assert_eq!(trace_decoded, trace);
    }
}
