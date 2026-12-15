//! OpenAPI 3.0.x & 3.1.x JSON/YAML importer with cycle-safe `$ref` and `nullable` normalization.

use crate::contract::schema_synth::DtoSchemaIndex;
use crate::error::{KafuuError, KafuuResult};
use crate::indexer::route_norm::normalize_openapi_path;
use crate::model::{
    ContractSource, EndpointMeta, EndpointParameter, ExpectedContract, HttpMethod, ParamLocation,
    RequestBodyMeta,
};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

/// Parsed OpenAPI operation metadata for an endpoint.
#[derive(Debug, Clone)]
pub struct OpenApiEndpointOperation {
    /// Primary OpenAPI tag, if any.
    pub tag: Option<String>,
    /// Operation summary.
    pub summary: Option<String>,
    /// Operation description.
    pub description: Option<String>,
    /// Deprecation flag.
    pub deprecated: bool,
    /// Auth requirement flag.
    pub requires_auth: bool,
    /// Typed HTTP parameters.
    pub parameters: Vec<EndpointParameter>,
    /// Request body metadata.
    pub request_body: Option<RequestBodyMeta>,
}

/// Indexed catalog of expected response contracts parsed from an OpenAPI 3.x document.
#[derive(Debug, Clone)]
pub struct OpenApiCatalog {
    /// Original source path or URL.
    pub source: String,
    contracts: HashMap<String, ExpectedContract>,
    operations: HashMap<String, OpenApiEndpointOperation>,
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
        let mut operations = HashMap::new();
        for (raw_path, path_item) in paths_obj {
            let Some(ops) = path_item.as_object() else {
                continue;
            };
            let canonical_route = normalize_openapi_path(raw_path).canonical_route;
            let path_params = parse_openapi_parameters(ops.get("parameters"), &root_doc);

            for (method_key, op_val) in ops {
                let Ok(http_method) = HttpMethod::from_str(method_key) else {
                    continue;
                };
                let endpoint_id = EndpointMeta::build_endpoint_id(http_method, &canonical_route);

                let mut params = path_params.clone();
                for op_p in parse_openapi_parameters(op_val.get("parameters"), &root_doc) {
                    if let Some(existing) = params
                        .iter_mut()
                        .find(|p| p.name == op_p.name && p.location == op_p.location)
                    {
                        *existing = op_p;
                    } else {
                        params.push(op_p);
                    }
                }

                let request_body = parse_openapi_request_body(op_val.get("requestBody"), &root_doc);
                let tag = op_val
                    .get("tags")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let summary = op_val
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let description = op_val
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let deprecated = op_val
                    .get("deprecated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let requires_auth = op_val
                    .get("security")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty());

                operations.insert(
                    endpoint_id.clone(),
                    OpenApiEndpointOperation {
                        tag,
                        summary,
                        description,
                        deprecated,
                        requires_auth,
                        parameters: params,
                        request_body,
                    },
                );

                let Some(responses) = op_val.get("responses").and_then(Value::as_object) else {
                    continue;
                };

                if let Some((status_code, schema)) =
                    select_primary_response_schema(responses, &root_doc)
                {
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
            operations,
        })
    }

    /// Looks up the expected contract for `endpoint_id`.
    pub fn get(&self, endpoint_id: &str) -> Option<&ExpectedContract> {
        self.contracts.get(endpoint_id)
    }

    /// Looks up parsed OpenAPI operation metadata for `endpoint_id`.
    pub fn get_operation(&self, endpoint_id: &str) -> Option<&OpenApiEndpointOperation> {
        self.operations.get(endpoint_id)
    }

    /// Merges parsed OpenAPI metadata into an existing `EndpointMeta` when present.
    pub fn merge_into_endpoint(&self, endpoint: &mut EndpointMeta) {
        if let Some(op) = self.operations.get(&endpoint.endpoint_id) {
            if let Some(ref tag) = op.tag {
                endpoint.tag = tag.clone();
            }
            if endpoint.summary.is_none() {
                endpoint.summary = op.summary.clone();
            }
            if endpoint.description.is_none() {
                endpoint.description = op.description.clone();
            }
            endpoint.deprecated = endpoint.deprecated || op.deprecated;
            endpoint.requires_auth = endpoint.requires_auth || op.requires_auth;
            if endpoint.parameters.is_empty() && !op.parameters.is_empty() {
                endpoint.parameters = op.parameters.clone();
            }
            if endpoint.request_body.is_none() && op.request_body.is_some() {
                endpoint.request_body = op.request_body.clone();
            }
        }
    }

    /// Probes common live Swagger/OpenAPI endpoints on `base_url` with a short timeout.
    pub async fn try_discover_live(base_url: &str, timeout_ms: u64) -> Option<Self> {
        let base = base_url.trim_end_matches('/');
        let candidates = [
            "/swagger/v1/swagger.json",
            "/openapi.json",
            "/api-docs-json",
            "/v3/api-docs",
        ];
        for path in candidates {
            let url = format!("{base}{path}");
            if let Ok(catalog) = Self::load_from_source(Path::new("."), &url, timeout_ms).await {
                return Some(catalog);
            }
        }
        None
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

fn parse_openapi_parameters(
    params_val: Option<&Value>,
    root_doc: &Value,
) -> Vec<EndpointParameter> {
    let Some(arr) = params_val.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in arr {
        let resolved = if let Some(ref_str) = item.get("$ref").and_then(Value::as_str) {
            lookup_json_pointer(root_doc, ref_str).unwrap_or(item)
        } else {
            item
        };
        let Some(name) = resolved.get("name").and_then(Value::as_str) else {
            continue;
        };
        let location = match resolved.get("in").and_then(Value::as_str) {
            Some("path") => ParamLocation::Path,
            Some("header") => ParamLocation::Header,
            Some("cookie") => ParamLocation::Cookie,
            _ => ParamLocation::Query,
        };
        let required = resolved
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(location == ParamLocation::Path);
        let type_name = resolved
            .get("schema")
            .and_then(|s| s.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("string")
            .to_string();
        let default_value = resolved
            .get("schema")
            .and_then(|s| s.get("default"))
            .map(|v| v.to_string());
        let description = resolved
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_string);

        out.push(EndpointParameter {
            name: name.to_string(),
            code_param_name: name.to_string(),
            location,
            type_name,
            required,
            default_value,
            description,
            constraints: Vec::new(),
        });
    }
    out
}

fn parse_openapi_request_body(rb_val: Option<&Value>, root_doc: &Value) -> Option<RequestBodyMeta> {
    let rb = rb_val?;
    let resolved = if let Some(ref_str) = rb.get("$ref").and_then(Value::as_str) {
        lookup_json_pointer(root_doc, ref_str).unwrap_or(rb)
    } else {
        rb
    };
    let required = resolved
        .get("required")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let content = resolved.get("content")?.as_object()?;
    let (content_type, media) = if let Some(m) = content.get("application/json") {
        ("application/json".to_string(), m)
    } else if let Some((k, v)) = content.iter().next() {
        (k.clone(), v)
    } else {
        return None;
    };

    let schema_node = media.get("schema")?;
    let dto_type_name = schema_node
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|r| r.rsplit('/').next())
        .map(str::to_string);
    let mut active_refs = HashSet::new();
    let json_schema = resolve_and_normalize_schema(schema_node, root_doc, &mut active_refs);
    let sample_json = DtoSchemaIndex::default().generate_sample_json(&json_schema);

    Some(RequestBodyMeta {
        content_type,
        dto_type_name,
        code_param_name: None,
        required,
        json_schema: Some(json_schema),
        sample_json: Some(sample_json),
    })
}

/// Exports code-inferred & merged endpoint metadata and DTO schemas as an OpenAPI 3.1.0 JSON document.
pub fn export_openapi_31(
    title: &str,
    version: &str,
    server_url: Option<&str>,
    endpoints: &[EndpointMeta],
    dto_index: &DtoSchemaIndex,
) -> Value {
    let mut paths = Map::new();
    for ep in endpoints {
        let path_key = if ep.route_template.starts_with('/') {
            ep.route_template.clone()
        } else {
            format!("/{}", ep.route_template)
        };
        let path_entry = paths
            .entry(path_key)
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(path_obj) = path_entry.as_object_mut() else {
            continue;
        };

        let mut op = Map::new();
        let tag = if ep.tag.is_empty() {
            "Default".to_string()
        } else {
            ep.tag.clone()
        };
        op.insert("tags".to_string(), json!([tag]));
        if let Some(ref summary) = ep.summary {
            op.insert("summary".to_string(), Value::String(summary.clone()));
        }
        if let Some(ref desc) = ep.description {
            op.insert("description".to_string(), Value::String(desc.clone()));
        }
        if ep.deprecated {
            op.insert("deprecated".to_string(), Value::Bool(true));
        }
        if ep.requires_auth {
            op.insert("security".to_string(), json!([{ "bearerAuth": [] }]));
        }

        if !ep.parameters.is_empty() {
            let params_json: Vec<Value> = ep
                .parameters
                .iter()
                .map(|p| {
                    let in_str = match p.location {
                        ParamLocation::Path => "path",
                        ParamLocation::Query => "query",
                        ParamLocation::Header => "header",
                        ParamLocation::Cookie => "cookie",
                    };
                    let mut p_obj = Map::new();
                    p_obj.insert("name".to_string(), Value::String(p.name.clone()));
                    p_obj.insert("in".to_string(), Value::String(in_str.to_string()));
                    p_obj.insert("required".to_string(), Value::Bool(p.required));
                    p_obj.insert(
                        "schema".to_string(),
                        dto_index.compile_type_to_json_schema(&p.type_name),
                    );
                    if let Some(ref desc) = p.description {
                        p_obj.insert("description".to_string(), Value::String(desc.clone()));
                    }
                    Value::Object(p_obj)
                })
                .collect();
            op.insert("parameters".to_string(), Value::Array(params_json));
        }

        if let Some(ref rb) = ep.request_body {
            let schema = rb.json_schema.clone().unwrap_or_else(|| {
                rb.dto_type_name
                    .as_deref()
                    .map(|t| dto_index.compile_type_to_json_schema(t))
                    .unwrap_or_else(|| json!({ "type": "object" }))
            });
            let mut content = Map::new();
            content.insert(rb.content_type.clone(), json!({ "schema": schema }));
            op.insert(
                "requestBody".to_string(),
                json!({
                    "required": rb.required,
                    "content": content
                }),
            );
        }

        let resp_schema = ep
            .response_type
            .as_deref()
            .map(|t| dto_index.compile_type_to_json_schema(t));
        let resp_200 = if let Some(schema) = resp_schema {
            json!({
                "description": "Success",
                "content": {
                    "application/json": { "schema": schema }
                }
            })
        } else {
            json!({ "description": "Success" })
        };
        op.insert("responses".to_string(), json!({ "200": resp_200 }));

        path_obj.insert(ep.http_method.as_str().to_lowercase(), Value::Object(op));
    }

    let mut schemas = Map::new();
    for dto in dto_index.all_schemas() {
        schemas.insert(
            dto.name.clone(),
            dto_index.compile_type_to_json_schema(&dto.name),
        );
    }

    let mut doc = Map::new();
    doc.insert("openapi".to_string(), Value::String("3.1.0".to_string()));
    doc.insert(
        "info".to_string(),
        json!({ "title": title, "version": version }),
    );
    if let Some(url) = server_url {
        doc.insert("servers".to_string(), json!([{ "url": url }]));
    }
    doc.insert("paths".to_string(), Value::Object(paths));
    doc.insert(
        "components".to_string(),
        json!({
            "schemas": schemas,
            "securitySchemes": {
                "bearerAuth": {
                    "type": "http",
                    "scheme": "bearer",
                    "bearerFormat": "JWT"
                }
            }
        }),
    );

    Value::Object(doc)
}
