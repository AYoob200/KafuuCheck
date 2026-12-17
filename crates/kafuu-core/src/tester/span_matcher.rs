//! OTLP/HTTP JSON trace parser, span-to-`FunctionNode` matcher, and Self/Inclusive timing merger.

use crate::model::{
    FlowStepStatus, FunctionMap, LiveFlowTrace, RuntimeSpan, TimingSource, TraceMode,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Parses an OTLP/HTTP JSON `ExportTraceServiceRequest` (`POST /v1/traces`) into `RuntimeSpan`s.
pub fn parse_otlp_json_traces(payload: &Value) -> Vec<RuntimeSpan> {
    let mut out = Vec::new();
    let Some(resource_spans) = payload.get("resourceSpans").and_then(Value::as_array) else {
        return out;
    };

    for rs in resource_spans {
        let Some(scope_spans) = rs.get("scopeSpans").and_then(Value::as_array) else {
            continue;
        };
        for ss in scope_spans {
            let Some(spans) = ss.get("spans").and_then(Value::as_array) else {
                continue;
            };
            for raw in spans {
                if let Some(span) = parse_single_otlp_span(raw) {
                    out.push(span);
                }
            }
        }
    }
    out
}

fn parse_single_otlp_span(raw: &Value) -> Option<RuntimeSpan> {
    let trace_id = raw
        .get("traceId")
        .and_then(Value::as_str)?
        .trim()
        .to_ascii_lowercase();
    let span_id = raw
        .get("spanId")
        .and_then(Value::as_str)?
        .trim()
        .to_ascii_lowercase();
    if trace_id.is_empty() || span_id.is_empty() {
        return None;
    }

    let parent_span_id = raw
        .get("parentSpanId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let name = raw
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let start_time_ns = parse_u64_nanos(raw.get("startTimeUnixNano")).unwrap_or(0);
    let end_time_ns = parse_u64_nanos(raw.get("endTimeUnixNano")).unwrap_or(start_time_ns);

    let mut code_namespace = None;
    let mut code_function = None;
    let mut code_filepath = None;
    let mut code_lineno = None;
    let mut outcome = None;

    if let Some(attrs) = raw.get("attributes").and_then(Value::as_array) {
        for attr in attrs {
            let Some(key) = attr.get("key").and_then(Value::as_str) else {
                continue;
            };
            let val = attr.get("value");
            match key {
                "code.namespace" => code_namespace = extract_otlp_string(val),
                "code.function" => code_function = extract_otlp_string(val),
                "code.filepath" => code_filepath = extract_otlp_string(val),
                "code.lineno" => {
                    code_lineno = extract_otlp_u64(val).and_then(|v| usize::try_from(v).ok())
                }
                "kafuu.outcome" => outcome = extract_otlp_string(val),
                _ => {}
            }
        }
    }

    let is_error = raw
        .get("status")
        .and_then(|s| s.get("code"))
        .is_some_and(|c| {
            c.as_i64() == Some(2)
                || c.as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case("STATUS_CODE_ERROR"))
        });

    Some(RuntimeSpan {
        trace_id,
        span_id,
        parent_span_id,
        name,
        code_namespace,
        code_function,
        code_filepath,
        code_lineno,
        start_time_ns,
        end_time_ns,
        is_error,
        outcome,
    })
}

fn parse_u64_nanos(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    if let Some(n) = v.as_u64() {
        return Some(n);
    }
    v.as_str()?.trim().parse::<u64>().ok()
}

fn extract_otlp_string(val: Option<&Value>) -> Option<String> {
    val?.get("stringValue")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn extract_otlp_u64(val: Option<&Value>) -> Option<u64> {
    let v = val?;
    if let Some(int_val) = v.get("intValue") {
        return parse_u64_nanos(Some(int_val));
    }
    None
}

/// Matches a `RuntimeSpan` to a `FunctionNode::id` in `map` by priority:
/// 1. `code.filepath` suffix + `code.lineno` range
/// 2. Qualified `Owner.Method`
/// 3. Method name (preferring user code)
pub fn match_span_to_node(span: &RuntimeSpan, map: &FunctionMap) -> Option<String> {
    // 1. File + line match
    if let (Some(fp), Some(line)) = (span.code_filepath.as_deref(), span.code_lineno) {
        let norm_fp = fp.replace('\\', "/").to_ascii_lowercase();
        if let Some(node) = map.nodes.values().find(|n| {
            let norm_node = n.file_path.replace('\\', "/").to_ascii_lowercase();
            (norm_fp.ends_with(&norm_node) || norm_node.ends_with(&norm_fp))
                && line >= n.line
                && line <= n.end_line.max(n.line)
        }) {
            return Some(node.id.clone());
        }
    }

    // 2. Qualified Owner.Method match
    let qualified_candidate = match (&span.code_namespace, &span.code_function) {
        (Some(ns), Some(fn_name)) => {
            let owner = ns.rsplit(['.', ':', '/']).next().unwrap_or(ns);
            Some(format!("{owner}.{fn_name}").to_ascii_lowercase())
        }
        _ => {
            if span.name.contains('.') {
                Some(span.name.to_ascii_lowercase())
            } else {
                None
            }
        }
    };

    if let Some(ref q) = qualified_candidate {
        if let Some(node) = map.nodes.values().find(|n| {
            n.owner_type
                .as_deref()
                .map(|o| format!("{o}.{}", n.name).to_ascii_lowercase())
                .as_deref()
                == Some(q.as_str())
        }) {
            return Some(node.id.clone());
        }
    }

    // 3. Bare method name match (preferring user code)
    let method_name = span
        .code_function
        .as_deref()
        .unwrap_or_else(|| span.name.rsplit(['.', ':']).next().unwrap_or(&span.name))
        .trim()
        .to_ascii_lowercase();

    if method_name.is_empty() {
        return None;
    }

    let mut candidates: Vec<_> = map
        .nodes
        .values()
        .filter(|n| n.name.to_ascii_lowercase() == method_name)
        .collect();
    candidates.sort_by_key(|n| (!n.is_user_code, n.id.as_str()));
    candidates.first().map(|n| n.id.clone())
}

/// Merges exact runtime telemetry spans into `trace`, computing inclusive ms, self ms,
/// `%` of total duration, chronological execution order, and pruning unreached nodes.
pub fn apply_runtime_spans_to_trace(
    trace: &mut LiveFlowTrace,
    map: &FunctionMap,
    spans: &[RuntimeSpan],
    total_duration_ms: f64,
) -> bool {
    if spans.is_empty() {
        return false;
    }

    let mut sorted_spans: Vec<&RuntimeSpan> = spans.iter().collect();
    sorted_spans.sort_by_key(|s| (s.start_time_ns, s.end_time_ns));

    let inclusive_by_span: HashMap<&str, f64> = sorted_spans
        .iter()
        .map(|s| {
            let ms = (s.end_time_ns.saturating_sub(s.start_time_ns) as f64) / 1_000_000.0;
            (s.span_id.as_str(), ms)
        })
        .collect();

    let mut children_sum: HashMap<&str, f64> = HashMap::new();
    for s in &sorted_spans {
        if let Some(parent_id) = s.parent_span_id.as_deref() {
            let dur = inclusive_by_span
                .get(s.span_id.as_str())
                .copied()
                .unwrap_or(0.0);
            *children_sum.entry(parent_id).or_insert(0.0) += dur;
        }
    }

    let effective_total = if total_duration_ms > 0.0 {
        total_duration_ms
    } else {
        inclusive_by_span
            .values()
            .copied()
            .fold(0.0f64, f64::max)
            .max(0.001)
    };

    let mut matched_nodes: HashSet<String> = HashSet::new();
    let mut rank = 1u32;

    for span in &sorted_spans {
        let Some(node_id) = match_span_to_node(span, map) else {
            continue;
        };
        let Some(step) = trace.steps.iter_mut().find(|st| st.node_id == node_id) else {
            continue;
        };

        let inc_ms = inclusive_by_span
            .get(span.span_id.as_str())
            .copied()
            .unwrap_or(0.0);
        let child_ms = children_sum
            .get(span.span_id.as_str())
            .copied()
            .unwrap_or(0.0);
        let self_ms = (inc_ms - child_ms).max(0.0);

        if matched_nodes.insert(node_id) {
            step.execution_order = Some(rank);
            rank += 1;
            step.inclusive_duration_ms = Some(inc_ms);
            step.self_duration_ms = Some(self_ms);
            step.pct_of_total = Some(((inc_ms / effective_total) * 100.0).min(100.0));
            step.timing_source = Some(TimingSource::ExactTelemetry);
            step.status = if span.is_error {
                FlowStepStatus::FailedHere
            } else {
                FlowStepStatus::ExecutedExact
            };
            if let Some(ref outcome) = span.outcome {
                step.branch_outcome = Some(outcome.clone());
            } else if span.is_error {
                step.branch_outcome = Some("Exception".to_string());
            }
        } else {
            // Multiple invocations of the same function in one request: accumulate durations.
            let prev_inc = step.inclusive_duration_ms.unwrap_or(0.0) + inc_ms;
            let prev_self = step.self_duration_ms.unwrap_or(0.0) + self_ms;
            step.inclusive_duration_ms = Some(prev_inc);
            step.self_duration_ms = Some(prev_self);
            step.pct_of_total = Some(((prev_inc / effective_total) * 100.0).min(100.0));
            if span.is_error {
                step.status = FlowStepStatus::FailedHere;
            }
        }
    }

    if matched_nodes.is_empty() {
        return false;
    }

    // Mark any static node that had no matching runtime span as NotReached.
    for step in &mut trace.steps {
        if !matched_nodes.contains(&step.node_id) {
            step.status = FlowStepStatus::NotReached;
            step.execution_order = None;
            step.inclusive_duration_ms = None;
            step.self_duration_ms = None;
            step.pct_of_total = None;
            step.timing_source = None;
        }
    }

    trace.trace_mode = TraceMode::ExactTelemetry;
    trace.total_duration_ms = Some(total_duration_ms);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        CallEdge, DataFlowGraph, DispatchKind, EdgeConfidence, EndpointMeta, FunctionNode,
        HttpMethod, LiveFlowStep, MapConfidenceSummary, NodeRole,
    };
    use serde_json::json;
    use std::collections::BTreeMap;

    fn sample_map() -> FunctionMap {
        let mut nodes = HashMap::new();
        let mk = |id: &str, owner: &str, name: &str, role: NodeRole, file: &str, line: usize| {
            FunctionNode {
                id: id.to_string(),
                name: name.to_string(),
                owner_type: Some(owner.to_string()),
                namespace_or_module: None,
                role,
                file_path: file.to_string(),
                line,
                end_line: line + 15,
                inputs: vec![],
                min_arity: 0,
                max_arity: Some(1),
                return_type: None,
                is_async: true,
                is_user_code: true,
                resolved_implementations: vec![],
            }
        };
        nodes.insert(
            "ctrl".into(),
            mk(
                "ctrl",
                "OrdersController",
                "GetById",
                NodeRole::Entry,
                "Controllers/OrdersController.cs",
                20,
            ),
        );
        nodes.insert(
            "repo".into(),
            mk(
                "repo",
                "OrderRepository",
                "FindByIdAsync",
                NodeRole::DataAccess,
                "Data/OrderRepository.cs",
                40,
            ),
        );
        nodes.insert(
            "unused".into(),
            mk(
                "unused",
                "OrdersController",
                "NotFound",
                NodeRole::External,
                "Controllers/OrdersController.cs",
                28,
            ),
        );

        let edges = vec![CallEdge {
            from: "ctrl".into(),
            to: "repo".into(),
            call_site_line: 24,
            dispatch_kind: DispatchKind::Direct,
            confidence: EdgeConfidence::Exact,
            is_cycle: false,
        }];

        FunctionMap {
            endpoint: EndpointMeta {
                endpoint_id: "GET:/api/orders/{}".into(),
                http_method: HttpMethod::Get,
                route_template: "/api/orders/{id}".into(),
                canonical_route: "/api/orders/{}".into(),
                entry_node_id: "ctrl".into(),
                framework: "aspnet-core".into(),
                language: "csharp".into(),
                file_path: "Controllers/OrdersController.cs".into(),
                line: 20,
                requires_auth: false,
                guards_and_middlewares: vec![],
                tag: "Orders".into(),
                summary: None,
                description: None,
                deprecated: false,
                parameters: vec![],
                request_body: None,
                response_type: None,
            },
            nodes,
            map_confidence: MapConfidenceSummary::from_edges(&edges),
            edges,
            data_flow: DataFlowGraph::default(),
        }
    }

    #[test]
    fn parses_otlp_json_and_computes_self_inclusive_timing() {
        let otlp = json!({
            "resourceSpans": [{
                "scopeSpans": [{
                    "spans": [
                        {
                            "traceId": "AABBCCDD00112233445566778899AABB",
                            "spanId": "1111111111111111",
                            "name": "OrdersController.GetById",
                            "startTimeUnixNano": "1000000000",
                            "endTimeUnixNano": "1020000000",
                            "attributes": [
                                { "key": "kafuu.outcome", "value": { "stringValue": "Success" } }
                            ]
                        },
                        {
                            "traceId": "aabbccdd00112233445566778899aabb",
                            "spanId": "2222222222222222",
                            "parentSpanId": "1111111111111111",
                            "name": "FindByIdAsync",
                            "startTimeUnixNano": 1004000000u64,
                            "endTimeUnixNano": 1018000000u64,
                            "attributes": [
                                { "key": "code.filepath", "value": { "stringValue": "Data/OrderRepository.cs" } },
                                { "key": "code.lineno", "value": { "intValue": "42" } }
                            ]
                        }
                    ]
                }]
            }]
        });

        let spans = parse_otlp_json_traces(&otlp);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].trace_id, "aabbccdd00112233445566778899aabb");

        let map = sample_map();
        let mk_step = |id: &str| LiveFlowStep {
            node_id: id.into(),
            resolved_inputs: BTreeMap::new(),
            projected_output: None,
            status: FlowStepStatus::ReachedProjected,
            execution_order: None,
            inclusive_duration_ms: None,
            self_duration_ms: None,
            pct_of_total: None,
            branch_outcome: None,
            timing_source: None,
        };
        let mut trace = LiveFlowTrace {
            steps: vec![mk_step("ctrl"), mk_step("repo"), mk_step("unused")],
            failure_pinpoint: None,
            trace_mode: TraceMode::Projected,
            trace_id: Some("aabbccdd00112233445566778899aabb".into()),
            total_duration_ms: Some(20.0),
        };

        assert!(apply_runtime_spans_to_trace(&mut trace, &map, &spans, 20.0));
        assert_eq!(trace.trace_mode, TraceMode::ExactTelemetry);

        let ctrl = trace.steps.iter().find(|s| s.node_id == "ctrl").unwrap();
        assert_eq!(ctrl.status, FlowStepStatus::ExecutedExact);
        assert_eq!(ctrl.execution_order, Some(1));
        assert_eq!(ctrl.inclusive_duration_ms, Some(20.0));
        assert_eq!(ctrl.self_duration_ms, Some(6.0));
        assert_eq!(ctrl.pct_of_total, Some(100.0));
        assert_eq!(ctrl.branch_outcome.as_deref(), Some("Success"));

        let repo = trace.steps.iter().find(|s| s.node_id == "repo").unwrap();
        assert_eq!(repo.status, FlowStepStatus::ExecutedExact);
        assert_eq!(repo.execution_order, Some(2));
        assert_eq!(repo.inclusive_duration_ms, Some(14.0));
        assert_eq!(repo.self_duration_ms, Some(14.0));
        assert_eq!(repo.pct_of_total, Some(70.0));

        let unused = trace.steps.iter().find(|s| s.node_id == "unused").unwrap();
        assert_eq!(unused.status, FlowStepStatus::NotReached);
        assert_eq!(unused.execution_order, None);
    }
}
