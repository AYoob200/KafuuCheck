//! Live runtime data-flow projection and `4xx`/`5xx` failure pinpointing.

use crate::model::{
    AuthPreset, BodyPayload, DataFlowOrigin, FailurePinpoint, FlowStepStatus, FunctionMap,
    GuardKind, InteractiveRequest, LiveFlowStep, LiveFlowTrace, NodeRole, TimingSource, TraceMode,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// Parsed entry from an HTTP W3C `Server-Timing` response header.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerTimingEntry {
    /// Metric token (often method name or `Owner.Method`).
    pub metric: String,
    /// Optional duration in milliseconds (`dur=...`).
    pub duration_ms: Option<f64>,
    /// Optional description (`desc="..."`).
    pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutcomeKind {
    Success,
    NotFound,
    ClientError,
    AuthError,
}

fn classify_outcome_node(name: &str) -> Option<OutcomeKind> {
    let lower = name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "ok" | "created" | "createdataction" | "nocontent" | "accepted" | "success"
        | "succeeded" => Some(OutcomeKind::Success),
        "notfound" | "notfoundexception" => Some(OutcomeKind::NotFound),
        "badrequest"
        | "unprocessableentity"
        | "conflict"
        | "problem"
        | "failure"
        | "fail"
        | "validationproblem" => Some(OutcomeKind::ClientError),
        "unauthorized" | "forbid" | "forbidden" => Some(OutcomeKind::AuthError),
        _ => None,
    }
}

/// Parses a W3C `Server-Timing` header value into structured entries.
pub fn parse_server_timing_header(header_value: &str) -> Vec<ServerTimingEntry> {
    let mut entries = Vec::new();
    for part in header_value.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut segments = trimmed.split(';');
        let Some(metric_raw) = segments.next() else {
            continue;
        };
        let metric = metric_raw.trim();
        if metric.is_empty() {
            continue;
        }
        let mut duration_ms = None;
        let mut description = None;
        for param in segments {
            let p = param.trim();
            if let Some((k, v)) = p.split_once('=') {
                let key = k.trim().to_ascii_lowercase();
                let val = v.trim().trim_matches('"');
                if key == "dur" {
                    if let Ok(ms) = val.parse::<f64>() {
                        if ms.is_finite() && ms >= 0.0 {
                            duration_ms = Some(ms);
                        }
                    }
                } else if key == "desc" && !val.is_empty() {
                    description = Some(val.to_string());
                }
            }
        }
        entries.push(ServerTimingEntry {
            metric: metric.to_string(),
            duration_ms,
            description,
        });
    }
    entries
}

/// Projects live request/response values onto `map.data_flow` and localizes `4xx`/`5xx` failures.
pub fn project_live_flow_trace(
    req: &InteractiveRequest,
    status_code: u16,
    response_body: &Value,
    raw_body_preview: &str,
    map: &FunctionMap,
) -> LiveFlowTrace {
    project_live_flow_trace_with_headers(
        req,
        status_code,
        response_body,
        raw_body_preview,
        map,
        None,
        &BTreeMap::new(),
    )
}

/// Projects live request/response values with ancestor-preserving branch pruning, deterministic
/// step order, and optional W3C `Server-Timing` response header timing.
pub fn project_live_flow_trace_with_headers(
    req: &InteractiveRequest,
    status_code: u16,
    response_body: &Value,
    raw_body_preview: &str,
    map: &FunctionMap,
    total_duration_ms: Option<f64>,
    response_headers: &BTreeMap<String, String>,
) -> LiveFlowTrace {
    let failure_pinpoint = if status_code >= 400 {
        Some(localize_failure(status_code, raw_body_preview, map))
    } else {
        None
    };

    let visit_order = compute_dfs_visit_order(map);
    let entry_id = &map.endpoint.entry_node_id;

    // Determine primary failure/outcome target for 4xx/5xx ancestor preservation.
    let failure_target: Option<String> = if status_code == 401 || status_code == 403 {
        Some(entry_id.clone())
    } else if status_code == 404 {
        find_reachable_outcome_node(map, &visit_order, OutcomeKind::NotFound).or_else(|| {
            failure_pinpoint
                .as_ref()
                .and_then(|f| f.suspected_node_id.clone())
        })
    } else if matches!(status_code, 400 | 409 | 422) {
        find_reachable_outcome_node(map, &visit_order, OutcomeKind::ClientError).or_else(|| {
            failure_pinpoint
                .as_ref()
                .and_then(|f| f.suspected_node_id.clone())
        })
    } else if status_code >= 400 {
        failure_pinpoint
            .as_ref()
            .and_then(|f| f.suspected_node_id.clone())
    } else {
        None
    };

    let failure_ancestors: HashSet<String> = match failure_target.as_deref() {
        Some(target) if status_code != 401 && status_code != 403 => ancestors_of(target, map),
        _ => HashSet::new(),
    };

    let mut steps = Vec::new();
    let mut node_ids: Vec<&String> = map.nodes.keys().collect();
    node_ids.sort();

    for node_id in node_ids {
        let mut resolved_inputs = BTreeMap::new();
        if let Some(nf) = map.data_flow.node_flows.get(node_id) {
            for (param_name, origins) in &nf.incoming_param_origins {
                let val = origins
                    .first()
                    .map(|o| resolve_origin_value(o, req))
                    .unwrap_or(Value::Null);
                resolved_inputs.insert(param_name.clone(), val);
            }
        }

        let node_name = map.nodes.get(node_id).map_or("", |n| n.name.as_str());
        let outcome = classify_outcome_node(node_name);
        let is_reachable = visit_order.contains_key(node_id);

        let (status, branch_outcome) = if status_code < 400 {
            if !is_reachable {
                (FlowStepStatus::NotReached, None)
            } else {
                match outcome {
                    Some(OutcomeKind::Success) => (
                        FlowStepStatus::ReachedProjected,
                        Some("Success".to_string()),
                    ),
                    Some(
                        OutcomeKind::NotFound | OutcomeKind::ClientError | OutcomeKind::AuthError,
                    ) => (FlowStepStatus::NotReached, None),
                    None => (FlowStepStatus::ReachedProjected, None),
                }
            }
        } else if status_code == 401 || status_code == 403 {
            if node_id == entry_id {
                (
                    FlowStepStatus::BlockedAtGuard,
                    Some("Unauthorized".to_string()),
                )
            } else {
                (FlowStepStatus::NotReached, None)
            }
        } else if failure_target.as_deref() == Some(node_id.as_str()) {
            let label = match status_code {
                404 => "NotFound",
                400 | 409 | 422 => "Failure",
                _ => "Exception",
            };
            (FlowStepStatus::FailedHere, Some(label.to_string()))
        } else if failure_ancestors.contains(node_id)
            && !matches!(outcome, Some(OutcomeKind::Success))
        {
            (FlowStepStatus::ReachedProjected, None)
        } else {
            (FlowStepStatus::NotReached, None)
        };

        let projected_output = if node_id == entry_id {
            Some(response_body.clone())
        } else {
            None
        };

        steps.push(LiveFlowStep {
            node_id: node_id.clone(),
            resolved_inputs,
            projected_output,
            status,
            execution_order: None,
            inclusive_duration_ms: None,
            self_duration_ms: None,
            pct_of_total: None,
            branch_outcome,
            timing_source: None,
        });
    }

    // Assign sequential 1-based execution order to all active (non-NotReached) steps.
    let mut active_indices: Vec<(usize, u32)> = steps
        .iter()
        .enumerate()
        .filter(|(_, s)| s.status != FlowStepStatus::NotReached)
        .map(|(idx, s)| {
            (
                idx,
                visit_order.get(&s.node_id).copied().unwrap_or(u32::MAX),
            )
        })
        .collect();
    active_indices.sort_by_key(|(_, ord)| *ord);
    for (rank, (idx, _)) in active_indices.into_iter().enumerate() {
        steps[idx].execution_order = Some((rank + 1) as u32);
    }

    let mut trace = LiveFlowTrace {
        steps,
        failure_pinpoint,
        trace_mode: TraceMode::Projected,
        trace_id: None,
        total_duration_ms,
    };

    // Tier 2B: Apply W3C Server-Timing header durations when present.
    if let Some(st_val) = response_headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("server-timing"))
        .map(|(_, v)| v.as_str())
    {
        let entries = parse_server_timing_header(st_val);
        apply_server_timing_entries(&mut trace, map, &entries, total_duration_ms);
    }

    trace
}

fn compute_dfs_visit_order(map: &FunctionMap) -> HashMap<String, u32> {
    let mut outgoing: HashMap<&str, Vec<(&str, usize)>> = HashMap::new();
    for edge in &map.edges {
        outgoing
            .entry(edge.from.as_str())
            .or_default()
            .push((edge.to.as_str(), edge.call_site_line));
    }
    for list in outgoing.values_mut() {
        list.sort_by_key(|(to, line)| (*line, *to));
    }

    let mut order = HashMap::new();
    let mut stack = vec![map.endpoint.entry_node_id.as_str()];
    let mut next_rank = 1u32;

    while let Some(cur) = stack.pop() {
        if order.contains_key(cur) {
            continue;
        }
        order.insert(cur.to_string(), next_rank);
        next_rank += 1;
        if let Some(children) = outgoing.get(cur) {
            for (child, _) in children.iter().rev() {
                if !order.contains_key(*child) {
                    stack.push(*child);
                }
            }
        }
    }
    order
}

fn find_reachable_outcome_node(
    map: &FunctionMap,
    visit_order: &HashMap<String, u32>,
    kind: OutcomeKind,
) -> Option<String> {
    map.nodes
        .values()
        .filter(|n| visit_order.contains_key(&n.id) && classify_outcome_node(&n.name) == Some(kind))
        .min_by_key(|n| visit_order.get(&n.id).copied().unwrap_or(u32::MAX))
        .map(|n| n.id.clone())
}

fn ancestors_of(target_id: &str, map: &FunctionMap) -> HashSet<String> {
    let mut parents: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &map.edges {
        parents
            .entry(edge.to.as_str())
            .or_default()
            .push(edge.from.as_str());
    }

    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(target_id);
    while let Some(cur) = queue.pop_front() {
        if let Some(ps) = parents.get(cur) {
            for p in ps {
                if visited.insert((*p).to_string()) {
                    queue.push_back(p);
                }
            }
        }
    }
    visited
}

fn apply_server_timing_entries(
    trace: &mut LiveFlowTrace,
    map: &FunctionMap,
    entries: &[ServerTimingEntry],
    total_duration_ms: Option<f64>,
) {
    let mut matched_any = false;
    let total_ref = total_duration_ms.filter(|t| *t > 0.0);

    for entry in entries {
        let Some(dur) = entry.duration_ms else {
            continue;
        };
        let metric_lower = entry.metric.to_ascii_lowercase();
        let matched_node_id = map
            .nodes
            .values()
            .find(|n| {
                let qualified = n
                    .owner_type
                    .as_deref()
                    .map(|o| format!("{o}.{}", n.name).to_ascii_lowercase());
                qualified.as_deref() == Some(metric_lower.as_str())
                    || n.name.to_ascii_lowercase() == metric_lower
            })
            .map(|n| n.id.clone());

        let Some(node_id) = matched_node_id else {
            continue;
        };

        if let Some(step) = trace.steps.iter_mut().find(|s| s.node_id == node_id) {
            matched_any = true;
            step.inclusive_duration_ms = Some(dur);
            step.pct_of_total = total_ref.map(|t| ((dur / t) * 100.0).min(100.0));
            step.timing_source = Some(TimingSource::ServerTiming);
            if let Some(ref desc) = entry.description {
                step.branch_outcome = Some(desc.clone());
            }
            if !matches!(
                step.status,
                FlowStepStatus::FailedHere | FlowStepStatus::BlockedAtGuard
            ) {
                step.status = FlowStepStatus::ExecutedExact;
            }
        }
    }

    if matched_any {
        trace.trace_mode = TraceMode::ServerTiming;
    }
}

fn resolve_origin_value(origin: &DataFlowOrigin, req: &InteractiveRequest) -> Value {
    match origin {
        DataFlowOrigin::HttpPath { param } => req
            .path_params
            .get(param)
            .cloned()
            .map(Value::String)
            .unwrap_or(Value::Null),
        DataFlowOrigin::HttpQuery { param } => req
            .query_params
            .get(param)
            .cloned()
            .map(Value::String)
            .unwrap_or(Value::Null),
        DataFlowOrigin::HttpHeader { header } => req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(header))
            .map(|(_, v)| Value::String(v.clone()))
            .unwrap_or(Value::Null),
        DataFlowOrigin::HttpBody { field_path } => match &req.body {
            BodyPayload::Json { value } => match field_path {
                None => value.clone(),
                Some(path) => lookup_json_field_path(value, path),
            },
            BodyPayload::FormUrlEncoded { fields } => match field_path {
                None => serde_json::to_value(fields).unwrap_or(Value::Null),
                Some(path) => fields
                    .get(path)
                    .cloned()
                    .map(Value::String)
                    .unwrap_or(Value::Null),
            },
            BodyPayload::Raw { text, .. } => Value::String(text.clone()),
            BodyPayload::None => Value::Null,
        },
        DataFlowOrigin::AuthClaim { expression } => match &req.auth {
            AuthPreset::Bearer { .. } => json!({ "auth": "Bearer", "claim": expression }),
            AuthPreset::ApiKey { name, .. } => {
                json!({ "auth": "ApiKey", "key": name, "claim": expression })
            }
            AuthPreset::Basic { username, .. } => {
                json!({ "auth": "Basic", "user": username, "claim": expression })
            }
            AuthPreset::None => json!({ "auth": "None", "claim": expression }),
        },
        DataFlowOrigin::ConstructedDto {
            dto_name,
            field_origins,
        } => {
            let mut map = serde_json::Map::new();
            map.insert("_type".to_string(), Value::String(dto_name.clone()));
            for (k, v) in field_origins {
                map.insert(k.clone(), resolve_origin_value(v, req));
            }
            Value::Object(map)
        }
        DataFlowOrigin::Literal { preview } => Value::String(preview.clone()),
        DataFlowOrigin::CallReturn { from_node_id, .. } => {
            json!(format!("return<{from_node_id}>"))
        }
        DataFlowOrigin::NodeParam { param_name } => Value::String(format!("param:{param_name}")),
        DataFlowOrigin::Unknown { expression } => Value::String(expression.clone()),
    }
}

fn lookup_json_field_path(root: &Value, path: &str) -> Value {
    let mut cur = root;
    for seg in path.split('.') {
        if let Some(obj) = cur.as_object() {
            if let Some(exact) = obj.get(seg) {
                cur = exact;
                continue;
            }
            if let Some((_, ci)) = obj.iter().find(|(k, _)| k.eq_ignore_ascii_case(seg)) {
                cur = ci;
                continue;
            }
        }
        return Value::Null;
    }
    cur.clone()
}

fn localize_failure(status_code: u16, raw_body: &str, map: &FunctionMap) -> FailurePinpoint {
    let entry_node = map.nodes.get(&map.endpoint.entry_node_id);
    if status_code == 401 || status_code == 403 {
        let guard = map
            .endpoint
            .guards_and_middlewares
            .iter()
            .find(|g| g.kind == GuardKind::Auth);
        return FailurePinpoint {
            stage: "authGuard".to_string(),
            suspected_node_id: Some(map.endpoint.entry_node_id.clone()),
            guard_name: guard.map(|g| g.name.clone()),
            file_path: Some(map.endpoint.file_path.clone()),
            line: Some(map.endpoint.line),
            reason: format!(
                "HTTP {status_code} rejected at auth guard{}",
                guard.map(|g| format!(" ({})", g.name)).unwrap_or_default()
            ),
        };
    }

    if status_code == 400 || status_code == 422 {
        let guard = map
            .endpoint
            .guards_and_middlewares
            .iter()
            .find(|g| g.kind == GuardKind::Validation);
        return FailurePinpoint {
            stage: "validation".to_string(),
            suspected_node_id: Some(map.endpoint.entry_node_id.clone()),
            guard_name: guard.map(|g| g.name.clone()),
            file_path: entry_node.map(|n| n.file_path.clone()),
            line: entry_node.map(|n| n.line),
            reason: format!("HTTP {status_code} validation/binding failure at entry action"),
        };
    }

    let lower = raw_body.to_lowercase();
    let looks_like_db = lower.contains("sql")
        || lower.contains("prisma")
        || lower.contains("npgsql")
        || lower.contains("dbupdate")
        || lower.contains("entityframework")
        || status_code == 404
        || status_code == 409;

    if looks_like_db {
        if let Some(da_node) = map.nodes.values().find(|n| n.role == NodeRole::DataAccess) {
            return FailurePinpoint {
                stage: "dataAccess".to_string(),
                suspected_node_id: Some(da_node.id.clone()),
                guard_name: None,
                file_path: Some(da_node.file_path.clone()),
                line: Some(da_node.line),
                reason: format!(
                    "HTTP {status_code} localized to DataAccess node '{}'",
                    da_node.name
                ),
            };
        }
    }

    if let Some(svc_node) = map
        .nodes
        .values()
        .find(|n| matches!(n.role, NodeRole::Handler | NodeRole::Service))
    {
        return FailurePinpoint {
            stage: "handlerOrService".to_string(),
            suspected_node_id: Some(svc_node.id.clone()),
            guard_name: None,
            file_path: Some(svc_node.file_path.clone()),
            line: Some(svc_node.line),
            reason: format!(
                "HTTP {status_code} localized to service/handler '{}'",
                svc_node.name
            ),
        };
    }

    FailurePinpoint {
        stage: "handlerOrService".to_string(),
        suspected_node_id: Some(map.endpoint.entry_node_id.clone()),
        guard_name: None,
        file_path: Some(map.endpoint.file_path.clone()),
        line: Some(map.endpoint.line),
        reason: format!("HTTP {status_code} error at endpoint entry"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        CallEdge, DataFlowGraph, DispatchKind, EdgeConfidence, EndpointMeta, FunctionNode,
        HttpMethod, MapConfidenceSummary,
    };

    fn sample_branching_map() -> FunctionMap {
        let mut nodes = HashMap::new();
        let mk = |id: &str, name: &str, role: NodeRole, user: bool| FunctionNode {
            id: id.to_string(),
            name: name.to_string(),
            owner_type: Some("OrdersController".to_string()),
            namespace_or_module: None,
            role,
            file_path: "Controllers/OrdersController.cs".to_string(),
            line: 10,
            end_line: 25,
            inputs: vec![],
            min_arity: 0,
            max_arity: Some(0),
            return_type: None,
            is_async: true,
            is_user_code: user,
            resolved_implementations: vec![],
        };
        nodes.insert(
            "entry".into(),
            mk("entry", "GetById", NodeRole::Entry, true),
        );
        nodes.insert(
            "repo".into(),
            mk("repo", "FindByIdAsync", NodeRole::DataAccess, true),
        );
        nodes.insert("ok".into(), mk("ok", "Ok", NodeRole::External, false));
        nodes.insert(
            "notfound".into(),
            mk("notfound", "NotFound", NodeRole::External, false),
        );

        let mk_edge = |from: &str, to: &str, line: usize| CallEdge {
            from: from.to_string(),
            to: to.to_string(),
            call_site_line: line,
            dispatch_kind: DispatchKind::Direct,
            confidence: EdgeConfidence::Exact,
            is_cycle: false,
        };

        let edges = vec![
            mk_edge("entry", "repo", 12),
            mk_edge("entry", "notfound", 14),
            mk_edge("entry", "ok", 16),
        ];

        FunctionMap {
            endpoint: EndpointMeta {
                endpoint_id: "GET:/api/orders/{}".to_string(),
                http_method: HttpMethod::Get,
                route_template: "/api/orders/{id}".to_string(),
                canonical_route: "/api/orders/{}".to_string(),
                entry_node_id: "entry".to_string(),
                framework: "aspnet-core".to_string(),
                language: "csharp".to_string(),
                file_path: "Controllers/OrdersController.cs".to_string(),
                line: 10,
                requires_auth: false,
                guards_and_middlewares: vec![],
                tag: "Orders".to_string(),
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
    fn parses_w3c_server_timing_header() {
        let parsed = parse_server_timing_header(
            r#"FindByIdAsync;dur=18.4;desc="DB hit", Ok;dur=0.5, ignored"#,
        );
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].metric, "FindByIdAsync");
        assert_eq!(parsed[0].duration_ms, Some(18.4));
        assert_eq!(parsed[0].description.as_deref(), Some("DB hit"));
        assert_eq!(parsed[1].metric, "Ok");
        assert_eq!(parsed[1].duration_ms, Some(0.5));
        assert_eq!(parsed[2].duration_ms, None);
    }

    #[test]
    fn prunes_branches_by_status_and_applies_server_timing() {
        let map = sample_branching_map();
        let req = InteractiveRequest {
            endpoint_id: map.endpoint.endpoint_id.clone(),
            base_url: None,
            path_params: BTreeMap::new(),
            query_params: BTreeMap::new(),
            headers: BTreeMap::new(),
            auth: AuthPreset::None,
            body: BodyPayload::None,
            validate_contract: false,
            trace_data_flow: true,
            mask_secrets_in_curl: true,
        };

        // 200 OK prunes NotFound and keeps entry -> repo -> ok with sequential order
        let ok_trace = project_live_flow_trace(&req, 200, &json!({ "id": 1 }), "", &map);
        let by_id =
            |t: &LiveFlowTrace, id: &str| t.steps.iter().find(|s| s.node_id == id).unwrap().clone();
        assert_eq!(
            by_id(&ok_trace, "notfound").status,
            FlowStepStatus::NotReached
        );
        assert_eq!(
            by_id(&ok_trace, "ok").status,
            FlowStepStatus::ReachedProjected
        );
        assert_eq!(
            by_id(&ok_trace, "ok").branch_outcome.as_deref(),
            Some("Success")
        );
        assert_eq!(by_id(&ok_trace, "entry").execution_order, Some(1));
        assert_eq!(by_id(&ok_trace, "repo").execution_order, Some(2));
        assert_eq!(by_id(&ok_trace, "ok").execution_order, Some(3));
        assert_eq!(by_id(&ok_trace, "notfound").execution_order, None);

        // 404 preserves ancestor entry, marks NotFound as FailedHere, and prunes Ok
        let nf_trace = project_live_flow_trace(&req, 404, &json!({}), "not found", &map);
        assert_eq!(
            by_id(&nf_trace, "entry").status,
            FlowStepStatus::ReachedProjected
        );
        assert_eq!(
            by_id(&nf_trace, "notfound").status,
            FlowStepStatus::FailedHere
        );
        assert_eq!(by_id(&nf_trace, "ok").status, FlowStepStatus::NotReached);

        // Server-Timing upgrades matched nodes to ExecutedExact
        let mut hdrs = BTreeMap::new();
        hdrs.insert(
            "server-timing".to_string(),
            "FindByIdAsync;dur=15.0, GetById;dur=20.0".to_string(),
        );
        let st_trace = project_live_flow_trace_with_headers(
            &req,
            200,
            &json!({ "id": 1 }),
            "",
            &map,
            Some(20.0),
            &hdrs,
        );
        assert_eq!(st_trace.trace_mode, TraceMode::ServerTiming);
        let repo_step = by_id(&st_trace, "repo");
        assert_eq!(repo_step.status, FlowStepStatus::ExecutedExact);
        assert_eq!(repo_step.inclusive_duration_ms, Some(15.0));
        assert_eq!(repo_step.pct_of_total, Some(75.0));
    }
}
