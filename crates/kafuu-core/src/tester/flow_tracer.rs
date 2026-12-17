//! Live runtime data-flow projection and `4xx`/`5xx` failure pinpointing.

use crate::model::{
    AuthPreset, BodyPayload, DataFlowOrigin, FailurePinpoint, FlowStepStatus, FunctionMap,
    GuardKind, InteractiveRequest, LiveFlowStep, LiveFlowTrace, NodeRole,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Projects live request/response values onto `map.data_flow` and localizes `4xx`/`5xx` failures.
pub fn project_live_flow_trace(
    req: &InteractiveRequest,
    status_code: u16,
    response_body: &Value,
    raw_body_preview: &str,
    map: &FunctionMap,
) -> LiveFlowTrace {
    let failure_pinpoint = if status_code >= 400 {
        Some(localize_failure(status_code, raw_body_preview, map))
    } else {
        None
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

        let status = match failure_pinpoint.as_ref() {
            None => FlowStepStatus::ReachedProjected,
            Some(fp) => {
                if fp.suspected_node_id.as_deref() == Some(node_id.as_str()) {
                    if fp.stage == "authGuard" {
                        FlowStepStatus::BlockedAtGuard
                    } else {
                        FlowStepStatus::FailedHere
                    }
                } else {
                    FlowStepStatus::NotReached
                }
            }
        };

        let projected_output = if node_id == &map.endpoint.entry_node_id {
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
            branch_outcome: None,
            timing_source: None,
        });
    }

    LiveFlowTrace {
        steps,
        failure_pinpoint,
        trace_mode: crate::model::TraceMode::Projected,
        trace_id: None,
        total_duration_ms: None,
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
