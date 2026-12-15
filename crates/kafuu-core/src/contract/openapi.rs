//! OpenAPI 3.0.x & 3.1.x JSON/YAML importer with cycle-safe `$ref` and `nullable` normalization.

use crate::error::{KafuuError, KafuuResult};
use crate::indexer::route_norm::normalize_openapi_path;
use crate::model::{ContractSource, EndpointMeta, ExpectedContract, HttpMethod};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

/// Indexed catalog of expected response contracts parsed from an OpenAPI 3.x document.
#[derive(Debug, Clone)]
pub struct OpenApiCatalog {
    /// Original source path or URL.
    pub source: String,
    contracts: HashMap<String, ExpectedContract>,
}

impl OpenApiCatalog {
    /// Loads and indexes an OpenAPI 3.0/3.1 JSON or YAML specification from a local path or HTTP URL.
    pub async fn load_from_source(
        workspace_root: &Path,
        source: &str,
        timeout_ms: u64,
    ) -> KafuuResult<Self> {
        let raw_text = if source.starts_with("http://") || source.starts_with("https://") {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_millis(timeout_ms))
                .build()
                .map_err(|e| KafuuError::Contract(format!("failed to build HTTP client: {e}")))?;

            let resp = client.get(source).send().await.map_err(|e| {
                KafuuError::Contract(format!("failed to fetch OpenAPI spec '{source}': {e}"))
            })?;
            if !resp.status().is_success() {
                return Err(KafuuError::Contract(format!(
                    "OpenAPI spec '{source}' returned HTTP {}",
                    resp.status()
                )));
            }
            resp.text().await.map_err(|e| {
                KafuuError::Contract(format!("failed to read OpenAPI response body: {e}"))
            })?
        } else {
            let path = Path::new(source);
            let full_path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                workspace_root.join(path)
            };
            std::fs::read_to_string(&full_path).map_err(|e| {
                KafuuError::Contract(format!(
                    "failed to read OpenAPI spec '{}': {e}",
                    full_path.display()
                ))
            })?
        };

        let root_doc: Value = serde_json::from_str(&raw_text)
            .or_else(|_| serde_yaml::from_str(&raw_text))
            .map_err(|e| {
                KafuuError::Contract(format!(
                    "failed to parse OpenAPI spec '{source}' as JSON or YAML: {e}"
                ))
            })?;

        if let Some(swagger_ver) = root_doc.get("swagger").and_then(Value::as_str) {
            return Err(KafuuError::Contract(format!(
                "Swagger {swagger_ver} detected; please provide OpenAPI 3.x"
            )));
        }

        let Some(openapi_ver) = root_doc.get("openapi").and_then(Value::as_str) else {
            return Err(KafuuError::Contract(format!(
                "OpenAPI spec '{source}' missing 'openapi' version field"
            )));
        };
        if !openapi_ver.starts_with("3.") {
            return Err(KafuuError::Contract(format!(
                "unsupported OpenAPI version '{openapi_ver}'; expected 3.x"
            )));
        }

        let Some(paths_obj) = root_doc.get("paths").and_then(Value::as_object) else {
            return Err(KafuuError::Contract(format!(
                "OpenAPI spec '{source}' missing 'paths' object"
            )));
        };

        let mut contracts = HashMap::new();
        for (raw_path, path_item) in paths_obj {
            let Some(ops) = path_item.as_object() else {
                continue;
            };
            let canonical_route = normalize_openapi_path(raw_path).canonical_route;

            for (method_key, op_val) in ops {
                let Ok(http_method) = HttpMethod::from_str(method_key) else {
                    continue;
                };
                let Some(responses) = op_val.get("responses").and_then(Value::as_object) else {
                    continue;
                };

                if let Some((status_code, schema)) =
                    select_primary_response_schema(responses, &root_doc)
                {
                    let endpoint_id =
                        EndpointMeta::build_endpoint_id(http_method, &canonical_route);
                    contracts.insert(
                        endpoint_id.clone(),
                        ExpectedContract {
                            endpoint_id,
                            status_code,
                            source: ContractSource::OpenApi {
                                source: source.to_string(),
                            },
                            json_schema: schema,
                        },
                    );
                }
            }
        }

        Ok(Self {
            source: source.to_string(),
            contracts,
        })
    }

    /// Looks up the expected contract for `endpoint_id`.
    pub fn get(&self, endpoint_id: &str) -> Option<&ExpectedContract> {
        self.contracts.get(endpoint_id)
    }
}

fn select_primary_response_schema(
    responses: &Map<String, Value>,
    root_doc: &Value,
) -> Option<(u16, Value)> {
    let preferred = ["200", "201", "202", "204"];
    let mut chosen_key: Option<&str> = preferred
        .iter()
        .copied()
        .find(|k| responses.contains_key(*k));

    if chosen_key.is_none() {
        chosen_key = responses
            .keys()
            .find(|k| k.starts_with('2'))
            .map(String::as_str);
    }

    let status_key = chosen_key?;
    let status_code = status_key.parse::<u16>().unwrap_or(200);
    let resp_obj = responses.get(status_key)?;

    if status_code == 204 {
        return Some((204, json!({ "type": "null" })));
    }

    let Some(content) = resp_obj.get("content").and_then(Value::as_object) else {
        return Some((status_code, json!({ "type": "null" })));
    };

    let media = content.get("application/json").or_else(|| {
        content
            .iter()
            .find(|(k, _)| k.starts_with("application/") && k.ends_with("+json"))
            .map(|(_, v)| v)
    });

    let schema_node = media?.get("schema")?;
    let mut active_refs = HashSet::new();
    let normalized = resolve_and_normalize_schema(schema_node, root_doc, &mut active_refs);
    Some((status_code, normalized))
}

/// Recursively resolves internal `#/...` `$ref` pointers (with cycle guard) and normalizes
/// OpenAPI 3.0 `nullable: true` into JSON Schema Draft-07 compatible type arrays.
pub fn resolve_and_normalize_schema(
    node: &Value,
    root_doc: &Value,
    active_refs: &mut HashSet<String>,
) -> Value {
    let Some(obj) = node.as_object() else {
        return node.clone();
    };

    if let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) {
        if !active_refs.insert(ref_str.to_string()) {
            return json!({ "type": "object" });
        }

        let resolved = lookup_json_pointer(root_doc, ref_str)
            .map(|target| resolve_and_normalize_schema(target, root_doc, active_refs))
            .unwrap_or_else(|| json!({ "type": "object" }));

        active_refs.remove(ref_str);

        if obj.get("nullable").and_then(Value::as_bool) == Some(true) {
            return apply_nullable(resolved);
        }
        return resolved;
    }

    let mut out = Map::new();
    let is_nullable = obj.get("nullable").and_then(Value::as_bool) == Some(true);

    for (k, v) in obj {
        if k == "nullable" {
            continue;
        }
        let normalized_val = match k.as_str() {
            "properties" => {
                if let Some(props) = v.as_object() {
                    let mut new_props = Map::new();
                    for (prop_name, prop_schema) in props {
                        new_props.insert(
                            prop_name.clone(),
                            resolve_and_normalize_schema(prop_schema, root_doc, active_refs),
                        );
                    }
                    Value::Object(new_props)
                } else {
                    v.clone()
                }
            }
            "items" => {
                if v.is_object() {
                    resolve_and_normalize_schema(v, root_doc, active_refs)
                } else if let Some(arr) = v.as_array() {
                    Value::Array(
                        arr.iter()
                            .map(|item| resolve_and_normalize_schema(item, root_doc, active_refs))
                            .collect(),
                    )
                } else {
                    v.clone()
                }
            }
            "allOf" | "anyOf" | "oneOf" => {
                if let Some(arr) = v.as_array() {
                    Value::Array(
                        arr.iter()
                            .map(|item| resolve_and_normalize_schema(item, root_doc, active_refs))
                            .collect(),
                    )
                } else {
                    v.clone()
                }
            }
            "additionalProperties" if v.is_object() => {
                resolve_and_normalize_schema(v, root_doc, active_refs)
            }
            _ => v.clone(),
        };
        out.insert(k.clone(), normalized_val);
    }

    let result = Value::Object(out);
    if is_nullable {
        apply_nullable(result)
    } else {
        result
    }
}

fn apply_nullable(schema: Value) -> Value {
    let Some(mut obj) = schema.as_object().cloned() else {
        return schema;
    };

    if let Some(ty) = obj.get("type").cloned() {
        if let Some(ty_str) = ty.as_str() {
            if ty_str != "null" {
                obj.insert("type".to_string(), json!([ty_str, "null"]));
            }
            return Value::Object(obj);
        } else if let Some(mut arr) = ty.as_array().cloned() {
            if !arr.iter().any(|v| v.as_str() == Some("null")) {
                arr.push(json!("null"));
            }
            obj.insert("type".to_string(), Value::Array(arr));
            return Value::Object(obj);
        }
    }

    if let Some(any_of) = obj.get_mut("anyOf").and_then(Value::as_array_mut) {
        any_of.push(json!({ "type": "null" }));
        return Value::Object(obj);
    }
    if let Some(one_of) = obj.get_mut("oneOf").and_then(Value::as_array_mut) {
        one_of.push(json!({ "type": "null" }));
        return Value::Object(obj);
    }

    Value::Object(obj)
}

fn lookup_json_pointer<'a>(root: &'a Value, ref_str: &str) -> Option<&'a Value> {
    let pointer = ref_str.strip_prefix('#')?;
    if pointer.is_empty() || pointer == "/" {
        return Some(root);
    }
    let mut current = root;
    for raw_seg in pointer.trim_start_matches('/').split('/') {
        let token = raw_seg.replace("~1", "/").replace("~0", "~");
        current = current.get(&token)?;
    }
    Some(current)
}
