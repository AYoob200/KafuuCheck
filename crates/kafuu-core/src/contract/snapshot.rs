//! Baseline response snapshot schema generator and persistence.

use crate::error::{KafuuError, KafuuResult};
use crate::model::{ContractSource, ExpectedContract};
use crate::normalize_rel_path;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotFile {
    endpoint_id: String,
    status_code: u16,
    json_schema: Value,
}

/// Computes the deterministic snapshot file path for an `endpoint_id`.
pub fn snapshot_file_path(
    workspace_root: &Path,
    snapshots_dir: &str,
    endpoint_id: &str,
) -> PathBuf {
    let replaced = endpoint_id
        .to_ascii_lowercase()
        .replace(":/", "_")
        .replace('/', "_")
        .replace("{}", "param");

    let slug: String = replaced
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();

    workspace_root
        .join(snapshots_dir)
        .join(format!("{slug}.snapshot.json"))
}

/// Infers a deterministic JSON Schema from a sample JSON response value.
pub fn infer_json_schema(sample: &Value) -> Value {
    match sample {
        Value::Null => json!({ "type": "null" }),
        Value::Bool(_) => json!({ "type": "boolean" }),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                json!({ "type": "integer" })
            } else {
                json!({ "type": "number" })
            }
        }
        Value::String(_) => json!({ "type": "string" }),
        Value::Array(items) => {
            if items.is_empty() {
                json!({ "type": "array" })
            } else {
                let item_schema = infer_json_schema(&items[0]);
                json!({
                    "type": "array",
                    "items": item_schema
                })
            }
        }
        Value::Object(map) => {
            let mut sorted_keys: BTreeMap<&String, &Value> = BTreeMap::new();
            for (k, v) in map {
                sorted_keys.insert(k, v);
            }

            let mut props = Map::new();
            let mut required = Vec::new();
            for (k, v) in sorted_keys {
                if v.is_null() {
                    props.insert(
                        k.clone(),
                        json!({
                            "type": ["string", "number", "boolean", "object", "array", "null"]
                        }),
                    );
                } else {
                    props.insert(k.clone(), infer_json_schema(v));
                    required.push(Value::String(k.clone()));
                }
            }

            json!({
                "type": "object",
                "required": required,
                "properties": props
            })
        }
    }
}

/// Infers a schema from `response_body` and saves it to the workspace snapshots directory.
pub fn save_snapshot(
    workspace_root: &Path,
    snapshots_dir: &str,
    endpoint_id: &str,
    status_code: u16,
    response_body: &Value,
) -> KafuuResult<ExpectedContract> {
    let path = snapshot_file_path(workspace_root, snapshots_dir, endpoint_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| KafuuError::Io {
            path: parent.to_path_buf(),
            source: e,
        })?;
    }

    let json_schema = infer_json_schema(response_body);
    let file_payload = SnapshotFile {
        endpoint_id: endpoint_id.to_string(),
        status_code,
        json_schema: json_schema.clone(),
    };

    let pretty = serde_json::to_string_pretty(&file_payload)?;
    std::fs::write(&path, pretty).map_err(|e| KafuuError::Io {
        path: path.clone(),
        source: e,
    })?;

    let rel_path = normalize_rel_path(workspace_root, &path);
    Ok(ExpectedContract {
        endpoint_id: endpoint_id.to_string(),
        status_code,
        source: ContractSource::Snapshot { path: rel_path },
        json_schema,
    })
}

/// Loads a previously saved baseline snapshot for `endpoint_id`, if present on disk.
pub fn load_snapshot(
    workspace_root: &Path,
    snapshots_dir: &str,
    endpoint_id: &str,
) -> KafuuResult<Option<ExpectedContract>> {
    let path = snapshot_file_path(workspace_root, snapshots_dir, endpoint_id);
    if !path.is_file() {
        return Ok(None);
    }

    let raw = std::fs::read_to_string(&path).map_err(|e| KafuuError::Io {
        path: path.clone(),
        source: e,
    })?;
    let parsed: SnapshotFile = serde_json::from_str(&raw).map_err(|e| {
        KafuuError::Contract(format!("invalid snapshot file '{}': {e}", path.display()))
    })?;

    let rel_path = normalize_rel_path(workspace_root, &path);
    Ok(Some(ExpectedContract {
        endpoint_id: parsed.endpoint_id,
        status_code: parsed.status_code,
        source: ContractSource::Snapshot { path: rel_path },
        json_schema: parsed.json_schema,
    }))
}
