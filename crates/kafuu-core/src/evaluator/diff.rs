//! Offline `jsonschema` validator and recursive undocumented extra-field scanner.

use crate::config::UndocumentedFieldPolicy;
use crate::error::{KafuuError, KafuuResult};
use crate::model::{
    ContractIssue, ContractIssueKind, ContractSource, DiffResult, ExpectedContract,
};
use jsonschema::error::ValidationErrorKind;
use jsonschema::JSONSchema;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// Evaluates an actual HTTP status and JSON body against an optional `ExpectedContract`.
pub fn evaluate_contract_diff(
    actual_status: u16,
    actual_body: &Value,
    contract: Option<&ExpectedContract>,
    undocumented_policy: UndocumentedFieldPolicy,
) -> KafuuResult<DiffResult> {
    let Some(expected) = contract else {
        return Ok(DiffResult {
            contract_source: ContractSource::None,
            issues: vec![ContractIssue {
                json_path: "$".to_string(),
                kind: ContractIssueKind::MissingContract,
                expected: "OpenAPI schema or baseline snapshot".to_string(),
                actual: "none".to_string(),
                message: "No OpenAPI schema or saved snapshot found for endpoint".to_string(),
            }],
            undocumented_fields_count: 0,
            hard_mismatch_count: 0,
        });
    };

    let mut issues = Vec::new();
    let mut hard_mismatch_count = 0;
    let mut undocumented_fields_count = 0;

    let status_mismatch = actual_status >= 400
        || (expected.status_code == 204 && actual_status != 204)
        || (actual_status / 100 != expected.status_code / 100);

    if status_mismatch {
        hard_mismatch_count += 1;
        issues.push(ContractIssue {
            json_path: "$".to_string(),
            kind: ContractIssueKind::UnexpectedStatusCode,
            expected: expected.status_code.to_string(),
            actual: actual_status.to_string(),
            message: format!(
                "expected HTTP status {} (2xx), got {}",
                expected.status_code, actual_status
            ),
        });
    }

    let compiled = JSONSchema::compile(&expected.json_schema).map_err(|e| {
        KafuuError::Contract(format!(
            "failed to compile JSON Schema for '{}': {e}",
            expected.endpoint_id
        ))
    })?;

    if let Err(validation_errors) = compiled.validate(actual_body) {
        for err in validation_errors {
            let json_path = format_instance_path(&err.instance_path.to_string());
            let kind = match &err.kind {
                ValidationErrorKind::Required { .. } => ContractIssueKind::MissingRequiredField,
                ValidationErrorKind::Type { .. } => {
                    if err.instance.is_null() {
                        ContractIssueKind::UnexpectedNull
                    } else {
                        ContractIssueKind::TypeMismatch
                    }
                }
                _ => ContractIssueKind::SchemaConstraintViolation,
            };
            hard_mismatch_count += 1;
            issues.push(ContractIssue {
                json_path,
                kind,
                expected: err.schema_path.to_string(),
                actual: actual_type_label(err.instance.as_ref()),
                message: err.to_string(),
            });
        }
    }

    if undocumented_policy != UndocumentedFieldPolicy::Ignore {
        scan_undocumented_fields(
            actual_body,
            &expected.json_schema,
            "$",
            &mut issues,
            &mut undocumented_fields_count,
        );
    }

    Ok(DiffResult {
        contract_source: expected.source.clone(),
        issues,
        undocumented_fields_count,
        hard_mismatch_count,
    })
}

fn format_instance_path(raw: &str) -> String {
    if raw.is_empty() || raw == "/" {
        return "$".to_string();
    }
    let mut out = String::from("$");
    for seg in raw.trim_start_matches('/').split('/') {
        if let Ok(idx) = seg.parse::<usize>() {
            out.push_str(&format!("[{idx}]"));
        } else {
            out.push('.');
            out.push_str(seg);
        }
    }
    out
}

fn actual_type_label(val: &Value) -> String {
    match val {
        Value::Null => "null".to_string(),
        Value::Bool(_) => "boolean".to_string(),
        Value::Number(_) => "number".to_string(),
        Value::String(_) => "string".to_string(),
        Value::Array(_) => "array".to_string(),
        Value::Object(_) => "object".to_string(),
    }
}

fn scan_undocumented_fields(
    actual: &Value,
    schema: &Value,
    path: &str,
    issues: &mut Vec<ContractIssue>,
    undocumented_count: &mut usize,
) {
    match actual {
        Value::Object(actual_map) => {
            let Some(schema_obj) = schema.as_object() else {
                return;
            };

            let allows_additional = matches!(
                schema_obj.get("additionalProperties"),
                Some(Value::Bool(true)) | Some(Value::Object(_))
            );

            let merged_props = collect_schema_properties(schema_obj);
            if !merged_props.is_empty() && !allows_additional {
                let mut keys: Vec<&String> = actual_map.keys().collect();
                keys.sort();
                for key in keys {
                    if let Some(prop_schema) = merged_props.get(key.as_str()) {
                        let child_path = format!("{path}.{key}");
                        if let Some(child_val) = actual_map.get(key) {
                            scan_undocumented_fields(
                                child_val,
                                prop_schema,
                                &child_path,
                                issues,
                                undocumented_count,
                            );
                        }
                    } else {
                        let extra_path = format!("{path}.{key}");
                        *undocumented_count += 1;
                        issues.push(ContractIssue {
                            json_path: extra_path.clone(),
                            kind: ContractIssueKind::UndocumentedExtraField,
                            expected: "declared property".to_string(),
                            actual: key.clone(),
                            message: format!("undocumented extra field '{key}' at '{extra_path}'"),
                        });
                    }
                }
            }
        }
        Value::Array(items) => {
            if let Some(item_schema) = schema.get("items") {
                for (idx, item) in items.iter().enumerate() {
                    let item_path = format!("{path}[{idx}]");
                    scan_undocumented_fields(
                        item,
                        item_schema,
                        &item_path,
                        issues,
                        undocumented_count,
                    );
                }
            }
        }
        _ => {}
    }
}

fn collect_schema_properties(schema_obj: &Map<String, Value>) -> HashMap<&str, &Value> {
    let mut props = HashMap::new();
    if let Some(direct) = schema_obj.get("properties").and_then(Value::as_object) {
        for (k, v) in direct {
            props.insert(k.as_str(), v);
        }
    }
    if let Some(all_of) = schema_obj.get("allOf").and_then(Value::as_array) {
        for sub in all_of {
            if let Some(sub_obj) = sub.as_object() {
                props.extend(collect_schema_properties(sub_obj));
            }
        }
    }
    props
}
