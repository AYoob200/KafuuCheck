//! Code-first DTO schema compilation and realistic sample JSON synthesis.

use crate::model::{DtoField, DtoKind, DtoSchema, EndpointMeta, FieldConstraint};
use crate::parser::{ExtractedFile, TypeKind};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

/// Index of code-extracted DTO, record, interface, and enum schemas.
#[derive(Debug, Clone, Default)]
pub struct DtoSchemaIndex {
    schemas: HashMap<String, DtoSchema>,
}

impl DtoSchemaIndex {
    /// Builds a `DtoSchemaIndex` from parsed workspace files.
    pub fn from_extracted_files(files: &[ExtractedFile]) -> Self {
        let mut schemas = HashMap::new();
        for file in files {
            for ty in &file.types {
                let kind = match ty.kind {
                    TypeKind::Enum => DtoKind::Enum,
                    TypeKind::Class | TypeKind::Interface | TypeKind::Struct | TypeKind::Record => {
                        DtoKind::Object
                    }
                };

                let mut fields = Vec::new();
                for f in &ty.fields {
                    let include = f.is_public_dto_member
                        || ty.kind == TypeKind::Interface
                        || ty.kind == TypeKind::Record;
                    if !include {
                        continue;
                    }
                    let json_name = f
                        .json_name_override
                        .clone()
                        .unwrap_or_else(|| to_camel_case(&f.name));
                    fields.push(DtoField {
                        code_name: f.name.clone(),
                        json_name,
                        type_name: f.raw_type.clone(),
                        is_nullable: f.is_nullable,
                        is_optional: f.is_optional,
                        default_value: f.default_value.clone(),
                        description: None,
                        constraints: f.constraints.clone(),
                    });
                }

                schemas.insert(
                    ty.name.clone(),
                    DtoSchema {
                        name: ty.name.clone(),
                        namespace_or_module: ty.namespace_or_module.clone(),
                        file_path: file.rel_path.clone(),
                        line: ty.line,
                        kind,
                        fields,
                        enum_values: ty.enum_values.clone(),
                        base_types: ty.base_types.clone(),
                    },
                );
            }
        }
        Self { schemas }
    }

    /// Returns all indexed DTO schemas.
    pub fn all_schemas(&self) -> impl Iterator<Item = &DtoSchema> {
        self.schemas.values()
    }

    /// Looks up a DTO schema by unqualified type name.
    pub fn get(&self, name: &str) -> Option<&DtoSchema> {
        self.schemas.get(name)
    }

    /// Compiles a type expression (primitive, generic, array, or DTO) into a JSON Schema.
    pub fn compile_type_to_json_schema(&self, type_expr: &str) -> Value {
        let mut visited = HashSet::new();
        self.compile_inner(type_expr, 0, &mut visited)
    }

    fn compile_inner(&self, type_expr: &str, depth: usize, visited: &mut HashSet<String>) -> Value {
        if depth > 6 {
            return json!({ "type": "object" });
        }

        let mut clean = type_expr.trim();
        let mut is_nullable = false;

        if let Some(inner) = clean.strip_suffix('?') {
            clean = inner.trim();
            is_nullable = true;
        }
        if clean.contains("| null") || clean.contains("| undefined") {
            is_nullable = true;
            clean = clean.split('|').next().unwrap_or(clean).trim();
        }

        for wrapper in ["Task", "ValueTask", "ActionResult", "Promise"] {
            if let Some(inner) = strip_generic(clean, wrapper) {
                return self.compile_inner(inner, depth, visited);
            }
        }

        let base_schema = if let Some(inner) = clean.strip_suffix("[]") {
            json!({
                "type": "array",
                "items": self.compile_inner(inner, depth + 1, visited)
            })
        } else if let Some(inner) = strip_generic(clean, "List")
            .or_else(|| strip_generic(clean, "IReadOnlyList"))
            .or_else(|| strip_generic(clean, "IEnumerable"))
            .or_else(|| strip_generic(clean, "ICollection"))
            .or_else(|| strip_generic(clean, "Array"))
        {
            json!({
                "type": "array",
                "items": self.compile_inner(inner, depth + 1, visited)
            })
        } else if let Some(inner) =
            strip_generic(clean, "Dictionary").or_else(|| strip_generic(clean, "Record"))
        {
            let val_ty = inner.split(',').nth(1).map(str::trim).unwrap_or("any");
            json!({
                "type": "object",
                "additionalProperties": self.compile_inner(val_ty, depth + 1, visited)
            })
        } else {
            match clean {
                "string" | "String" => json!({ "type": "string" }),
                "Guid" => json!({ "type": "string", "format": "uuid" }),
                "DateTime" | "DateTimeOffset" | "Date" => {
                    json!({ "type": "string", "format": "date-time" })
                }
                "DateOnly" => json!({ "type": "string", "format": "date" }),
                "int" | "Int32" | "long" | "Int64" | "short" | "Int16" | "byte" | "Byte"
                | "uint" | "ulong" => json!({ "type": "integer" }),
                "double" | "Double" | "float" | "Single" | "decimal" | "Decimal" | "number" => {
                    json!({ "type": "number" })
                }
                "bool" | "Boolean" | "boolean" => json!({ "type": "boolean" }),
                "void" | "null" => json!({ "type": "null" }),
                "object" | "any" | "unknown" => json!({ "type": "object" }),
                dto_name => {
                    let simple = dto_name.split('<').next().unwrap_or(dto_name).trim();
                    if let Some(dto) = self.schemas.get(simple) {
                        if dto.kind == DtoKind::Enum {
                            json!({
                                "type": "string",
                                "enum": dto.enum_values
                            })
                        } else if visited.contains(simple) {
                            json!({ "$ref": format!("#/components/schemas/{simple}") })
                        } else {
                            visited.insert(simple.to_string());
                            let mut props = Map::new();
                            let mut required = Vec::new();
                            for f in &dto.fields {
                                let mut prop_schema =
                                    self.compile_inner(&f.type_name, depth + 1, visited);
                                apply_constraints(&mut prop_schema, &f.constraints);
                                if f.is_nullable {
                                    make_nullable(&mut prop_schema);
                                }
                                props.insert(f.json_name.clone(), prop_schema);
                                let has_req = f
                                    .constraints
                                    .iter()
                                    .any(|c| matches!(c, FieldConstraint::Required));
                                if !f.is_optional || has_req {
                                    required.push(Value::String(f.json_name.clone()));
                                }
                            }
                            visited.remove(simple);
                            let mut obj = Map::new();
                            obj.insert("type".to_string(), Value::String("object".to_string()));
                            obj.insert("properties".to_string(), Value::Object(props));
                            if !required.is_empty() {
                                obj.insert("required".to_string(), Value::Array(required));
                            }
                            Value::Object(obj)
                        }
                    } else {
                        json!({ "type": "object" })
                    }
                }
            }
        };

        let mut out = base_schema;
        if is_nullable {
            make_nullable(&mut out);
        }
        out
    }

    /// Generates realistic sample JSON matching a compiled JSON Schema.
    pub fn generate_sample_json(&self, schema: &Value) -> Value {
        generate_sample_inner(schema, None, 0)
    }

    /// Enriches an `EndpointMeta` with compiled request body and response JSON schemas + samples.
    pub fn enrich_endpoint_schemas(&self, endpoint: &mut EndpointMeta) {
        if let Some(ref mut rb) = endpoint.request_body {
            if rb.json_schema.is_none() {
                if let Some(ref dto_name) = rb.dto_type_name {
                    let schema = self.compile_type_to_json_schema(dto_name);
                    let sample = self.generate_sample_json(&schema);
                    rb.json_schema = Some(schema);
                    rb.sample_json = Some(sample);
                }
            } else if rb.sample_json.is_none() {
                if let Some(ref schema) = rb.json_schema {
                    rb.sample_json = Some(self.generate_sample_json(schema));
                }
            }
        }
    }
}

fn strip_generic<'a>(ty: &'a str, wrapper: &str) -> Option<&'a str> {
    let rest = ty.strip_prefix(wrapper)?.trim_start();
    rest.strip_prefix('<')?.strip_suffix('>')
}

fn make_nullable(schema: &mut Value) {
    if let Some(obj) = schema.as_object_mut() {
        if let Some(Value::String(t)) = obj.get("type").cloned() {
            if t != "null" {
                obj.insert(
                    "type".to_string(),
                    Value::Array(vec![Value::String(t), Value::String("null".to_string())]),
                );
            }
        }
    }
}

fn apply_constraints(schema: &mut Value, constraints: &[FieldConstraint]) {
    let Some(obj) = schema.as_object_mut() else {
        return;
    };
    for c in constraints {
        match c {
            FieldConstraint::Required => {}
            FieldConstraint::Email => {
                obj.insert("format".to_string(), Value::String("email".to_string()));
            }
            FieldConstraint::Uuid => {
                obj.insert("format".to_string(), Value::String("uuid".to_string()));
            }
            FieldConstraint::Url => {
                obj.insert("format".to_string(), Value::String("uri".to_string()));
            }
            FieldConstraint::DateTime => {
                obj.insert("format".to_string(), Value::String("date-time".to_string()));
            }
            FieldConstraint::MinLength { value } => {
                obj.insert("minLength".to_string(), json!(value));
            }
            FieldConstraint::MaxLength { value } => {
                obj.insert("maxLength".to_string(), json!(value));
            }
            FieldConstraint::Minimum { value } => {
                obj.insert("minimum".to_string(), json!(value));
            }
            FieldConstraint::Maximum { value } => {
                obj.insert("maximum".to_string(), json!(value));
            }
            FieldConstraint::Pattern { regex } => {
                obj.insert("pattern".to_string(), Value::String(regex.clone()));
            }
        }
    }
}

fn generate_sample_inner(schema: &Value, hint: Option<&str>, depth: usize) -> Value {
    if depth > 5 {
        return json!({});
    }
    let Some(obj) = schema.as_object() else {
        return json!(null);
    };

    if let Some(Value::Array(variants)) = obj.get("enum") {
        if let Some(first) = variants.first() {
            return first.clone();
        }
    }

    let primary_type = match obj.get("type") {
        Some(Value::String(s)) => s.as_str(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .unwrap_or("string"),
        _ => "object",
    };

    match primary_type {
        "string" => {
            let fmt = obj.get("format").and_then(Value::as_str).unwrap_or("");
            match fmt {
                "uuid" => json!("00000000-0000-0000-0000-000000000001"),
                "email" => json!("user@example.com"),
                "uri" => json!("https://example.com"),
                "date-time" => json!("2026-01-01T00:00:00Z"),
                "date" => json!("2026-01-01"),
                _ => {
                    let h = hint.unwrap_or("").to_lowercase();
                    if h.contains("email") {
                        json!("user@example.com")
                    } else if h.contains("url") || h.contains("uri") {
                        json!("https://example.com")
                    } else if h.contains("phone") {
                        json!("+15550100")
                    } else if h.contains("name") {
                        json!("Sample Name")
                    } else if h.ends_with("id") {
                        json!("id-1")
                    } else {
                        json!("string")
                    }
                }
            }
        }
        "integer" => json!(1),
        "number" => json!(1.0),
        "boolean" => json!(true),
        "null" => Value::Null,
        "array" => {
            let item_schema = obj.get("items").unwrap_or(&Value::Null);
            Value::Array(vec![generate_sample_inner(item_schema, hint, depth + 1)])
        }
        "object" => {
            let mut map = Map::new();
            if let Some(Value::Object(props)) = obj.get("properties") {
                for (k, v) in props {
                    map.insert(k.clone(), generate_sample_inner(v, Some(k), depth + 1));
                }
            }
            Value::Object(map)
        }
        _ => Value::Null,
    }
}

fn to_camel_case(name: &str) -> String {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = first.to_lowercase().to_string();
    out.push_str(chars.as_str());
    out
}
