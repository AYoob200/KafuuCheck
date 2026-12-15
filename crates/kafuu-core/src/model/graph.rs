//! Call-graph node, edge, confidence, and `FunctionMap` domain models.

use crate::model::dataflow::DataFlowGraph;
use crate::model::endpoint::EndpointMeta;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Architectural role assigned to a node in a `FunctionMap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NodeRole {
    /// HTTP controller action or Minimal API entry handler.
    Entry,
    /// CQRS command/query handler or event handler.
    Handler,
    /// Domain or application service method.
    Service,
    /// Repository, DbContext, or ORM data-access method.
    DataAccess,
    /// Guard, filter, interceptor, or pipeline middleware.
    Middleware,
    /// Pure helper or utility function.
    Utility,
    /// External library, SDK, or unresolved boundary call target.
    External,
}

/// Parameter signature descriptor used for overload-safe ID generation and arity matching.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParamInfo {
    /// Parameter identifier name.
    pub name: String,
    /// Normalized parameter type name (or `"any"` when untyped).
    pub type_name: String,
    /// Whether the parameter has a default value or optional marker.
    pub is_optional: bool,
    /// Whether the parameter is variadic (`params` in C#, `...rest` in TS).
    pub is_variadic: bool,
}

/// Node in the static call-graph representing a function, method, or external boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionNode {
    /// Deterministic signature ID (`rel_file::owner::method(param_types)`).
    pub id: String,
    /// Unqualified function or method name.
    pub name: String,
    /// Enclosing class/struct/interface name, if any.
    pub owner_type: Option<String>,
    /// Enclosing namespace or module path, if any.
    pub namespace_or_module: Option<String>,
    /// Workspace-relative forward-slash source file path.
    pub file_path: String,
    /// 1-based start line of the symbol declaration.
    pub line: usize,
    /// 1-based end line of the symbol declaration.
    pub end_line: usize,
    /// Architectural role classification.
    pub role: NodeRole,
    /// `true` for workspace user code; `false` for external/framework symbols.
    pub is_user_code: bool,
    /// Whether the function or method is asynchronous.
    pub is_async: bool,
    /// Declared parameter list in source order.
    pub inputs: Vec<ParamInfo>,
    /// Minimum required argument count (non-optional, non-variadic parameters).
    pub min_arity: usize,
    /// Maximum accepted argument count (`None` if variadic).
    pub max_arity: Option<usize>,
    /// Return type name if declared/extracted.
    pub return_type: Option<String>,
    /// Concrete implementation node IDs when this node is an interface/bus target.
    pub resolved_implementations: Vec<String>,
}

impl FunctionNode {
    /// Builds a deterministic, overload-safe node ID:
    /// `{rel_file}::{owner_or_<module>}::{method_name}({formatted_params})`.
    pub fn build_id(
        rel_file: &str,
        owner: Option<&str>,
        method_name: &str,
        inputs: &[ParamInfo],
    ) -> String {
        let owner_seg = owner.unwrap_or("<module>");
        let params_joined = inputs
            .iter()
            .map(|param| {
                let mut formatted = String::new();
                if param.is_variadic {
                    formatted.push_str("...");
                }
                let ty = param.type_name.trim();
                formatted.push_str(ty);
                if param.is_optional && !ty.ends_with('?') {
                    formatted.push('?');
                }
                formatted
            })
            .collect::<Vec<_>>()
            .join(",");

        format!("{rel_file}::{owner_seg}::{method_name}({params_joined})")
    }

    /// Computes `(min_arity, max_arity)` from a parameter list.
    pub fn compute_arity_bounds(inputs: &[ParamInfo]) -> (usize, Option<usize>) {
        let min_arity = inputs
            .iter()
            .filter(|p| !p.is_optional && !p.is_variadic)
            .count();
        let max_arity = if inputs.iter().any(|p| p.is_variadic) {
            None
        } else {
            Some(inputs.len())
        };
        (min_arity, max_arity)
    }

    /// Returns `true` if `arg_count` falls within `[min_arity, max_arity]`.
    pub fn accepts_arg_count(&self, arg_count: usize) -> bool {
        arg_count >= self.min_arity && self.max_arity.map_or(true, |max| arg_count <= max)
    }
}

/// Resolution mechanism for a call-graph edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DispatchKind {
    /// Direct static or instance call to a concrete function/method.
    Direct,
    /// Polymorphic dispatch through an interface or abstract base type.
    Interface,
    /// Indirect dispatch through an in-process bus (MediatR, `@nestjs/cqrs`).
    FrameworkBus,
    /// Call crossing out of indexed workspace user code into an external boundary.
    ExternalBoundary,
}

/// Confidence tier of a resolved call edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EdgeConfidence {
    /// Uniquely resolved to a single concrete target.
    Exact,
    /// Resolved to multiple candidate implementations or overloads.
    Candidates,
    /// Could not be statically pinned; fell back to external/dynamic placeholder.
    DynamicFallback,
}

/// Directed edge in the endpoint call graph (`from -> to`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CallEdge {
    /// Source `FunctionNode::id`.
    pub from: String,
    /// Target `FunctionNode::id`.
    pub to: String,
    /// 1-based line number of the call expression inside `from`.
    pub call_site_line: usize,
    /// `true` if this edge closes a cycle in the endpoint call graph.
    pub is_cycle: bool,
    /// Dispatch mechanism for this call.
    pub dispatch_kind: DispatchKind,
    /// Static resolution confidence for this edge.
    pub confidence: EdgeConfidence,
}

/// Aggregate edge-confidence metrics for an endpoint's `FunctionMap`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MapConfidenceSummary {
    /// Total number of call edges in the map.
    pub total_edges: usize,
    /// Count of edges with `EdgeConfidence::Exact`.
    pub exact_edges: usize,
    /// Count of edges with `EdgeConfidence::Candidates`.
    pub candidate_edges: usize,
    /// Count of edges with `EdgeConfidence::DynamicFallback`.
    pub dynamic_fallback_edges: usize,
    /// Ratio `exact_edges / total_edges` (`1.0` when `total_edges == 0`).
    pub exact_ratio: f64,
}

impl MapConfidenceSummary {
    /// Computes confidence summary counts and `exact_ratio` from a slice of call edges.
    pub fn from_edges(edges: &[CallEdge]) -> Self {
        let total_edges = edges.len();
        let exact_edges = edges
            .iter()
            .filter(|e| e.confidence == EdgeConfidence::Exact)
            .count();
        let candidate_edges = edges
            .iter()
            .filter(|e| e.confidence == EdgeConfidence::Candidates)
            .count();
        let dynamic_fallback_edges = edges
            .iter()
            .filter(|e| e.confidence == EdgeConfidence::DynamicFallback)
            .count();
        let exact_ratio = if total_edges == 0 {
            1.0
        } else {
            (exact_edges as f64) / (total_edges as f64)
        };

        Self {
            total_edges,
            exact_edges,
            candidate_edges,
            dynamic_fallback_edges,
            exact_ratio,
        }
    }
}

/// Complete reachable call-graph map for a single HTTP endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionMap {
    /// Endpoint metadata for the entry point of this map.
    pub endpoint: EndpointMeta,
    /// All reachable nodes keyed by `FunctionNode::id`.
    pub nodes: HashMap<String, FunctionNode>,
    /// Directed call edges reachable from `endpoint.entry_node_id`.
    pub edges: Vec<CallEdge>,
    /// Aggregate resolution confidence summary.
    pub map_confidence: MapConfidenceSummary,
    /// Cross-function parameter, CQRS, and return-value data-flow lineage.
    #[serde(default)]
    pub data_flow: DataFlowGraph,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::endpoint::HttpMethod;
    use pretty_assertions::assert_eq;

    fn sample_node(inputs: Vec<ParamInfo>) -> FunctionNode {
        let (min_arity, max_arity) = FunctionNode::compute_arity_bounds(&inputs);
        FunctionNode {
            id: FunctionNode::build_id(
                "Services/OrderService.cs",
                Some("OrderService"),
                "GetByIdAsync",
                &inputs,
            ),
            name: "GetByIdAsync".to_string(),
            owner_type: Some("OrderService".to_string()),
            namespace_or_module: Some("App.Services".to_string()),
            file_path: "Services/OrderService.cs".to_string(),
            line: 10,
            end_line: 25,
            role: NodeRole::Service,
            is_user_code: true,
            is_async: true,
            inputs,
            min_arity,
            max_arity,
            return_type: Some("Task<OrderDto>".to_string()),
            resolved_implementations: vec![],
        }
    }

    #[test]
    fn overload_safe_build_id_and_arity_bounds() {
        let id_int = FunctionNode::build_id(
            "Services/OrderService.cs",
            Some("OrderService"),
            "GetById",
            &[ParamInfo {
                name: "id".to_string(),
                type_name: "int".to_string(),
                is_optional: false,
                is_variadic: false,
            }],
        );
        let id_guid = FunctionNode::build_id(
            "Services/OrderService.cs",
            Some("OrderService"),
            "GetById",
            &[ParamInfo {
                name: "id".to_string(),
                type_name: "Guid".to_string(),
                is_optional: false,
                is_variadic: false,
            }],
        );
        assert_ne!(id_int, id_guid);

        let optional_node = sample_node(vec![
            ParamInfo {
                name: "id".to_string(),
                type_name: "Guid".to_string(),
                is_optional: false,
                is_variadic: false,
            },
            ParamInfo {
                name: "ct".to_string(),
                type_name: "CancellationToken".to_string(),
                is_optional: true,
                is_variadic: false,
            },
        ]);
        assert_eq!(
            optional_node.id,
            "Services/OrderService.cs::OrderService::GetByIdAsync(Guid,CancellationToken?)"
        );
        assert_eq!(optional_node.min_arity, 1);
        assert_eq!(optional_node.max_arity, Some(2));
        assert!(!optional_node.accepts_arg_count(0));
        assert!(optional_node.accepts_arg_count(1));
        assert!(optional_node.accepts_arg_count(2));
        assert!(!optional_node.accepts_arg_count(3));

        let variadic_node = sample_node(vec![
            ParamInfo {
                name: "id".to_string(),
                type_name: "Guid".to_string(),
                is_optional: false,
                is_variadic: false,
            },
            ParamInfo {
                name: "tags".to_string(),
                type_name: "string[]".to_string(),
                is_optional: false,
                is_variadic: true,
            },
        ]);
        assert_eq!(
            variadic_node.id,
            "Services/OrderService.cs::OrderService::GetByIdAsync(Guid,...string[])"
        );
        assert_eq!(variadic_node.min_arity, 1);
        assert_eq!(variadic_node.max_arity, None);
        assert!(!variadic_node.accepts_arg_count(0));
        assert!(variadic_node.accepts_arg_count(1));
        assert!(variadic_node.accepts_arg_count(5));
    }

    #[test]
    fn map_confidence_summary_handles_empty_and_mixed_edges() {
        let empty = MapConfidenceSummary::from_edges(&[]);
        assert_eq!(empty.total_edges, 0);
        assert_eq!(empty.exact_ratio, 1.0);

        let mk_edge = |confidence: EdgeConfidence| CallEdge {
            from: "a".to_string(),
            to: "b".to_string(),
            call_site_line: 1,
            is_cycle: false,
            dispatch_kind: DispatchKind::Direct,
            confidence,
        };
        let mixed = MapConfidenceSummary::from_edges(&[
            mk_edge(EdgeConfidence::Exact),
            mk_edge(EdgeConfidence::Exact),
            mk_edge(EdgeConfidence::Exact),
            mk_edge(EdgeConfidence::Candidates),
        ]);
        assert_eq!(mixed.total_edges, 4);
        assert_eq!(mixed.exact_edges, 3);
        assert_eq!(mixed.candidate_edges, 1);
        assert_eq!(mixed.dynamic_fallback_edges, 0);
        assert_eq!(mixed.exact_ratio, 0.75);
    }

    #[test]
    fn function_map_json_round_trip_uses_camel_case() {
        let node = sample_node(vec![]);
        let mut nodes = HashMap::new();
        nodes.insert(node.id.clone(), node.clone());

        let map = FunctionMap {
            endpoint: EndpointMeta {
                endpoint_id: EndpointMeta::build_endpoint_id(HttpMethod::Get, "/api/orders/{}"),
                http_method: HttpMethod::Get,
                route_template: "/api/orders/{id}".to_string(),
                canonical_route: "/api/orders/{}".to_string(),
                framework: "aspnet_core".to_string(),
                language: "csharp".to_string(),
                entry_node_id: node.id,
                guards_and_middlewares: vec![],
                file_path: "Controllers/OrdersController.cs".to_string(),
                line: 12,
                tag: String::new(),
                summary: None,
                description: None,
                deprecated: false,
                requires_auth: false,
                parameters: vec![],
                request_body: None,
                response_type: None,
            },
            nodes,
            edges: vec![],
            map_confidence: MapConfidenceSummary::from_edges(&[]),
            data_flow: DataFlowGraph::default(),
        };

        let val = serde_json::to_value(&map).unwrap();
        assert!(val.get("endpoint").unwrap().get("endpointId").is_some());
        assert_eq!(
            val.get("endpoint").unwrap().get("httpMethod").unwrap(),
            "GET"
        );
        assert!(val.get("mapConfidence").is_some());

        let decoded: FunctionMap = serde_json::from_value(val).unwrap();
        assert_eq!(decoded, map);
    }
}
