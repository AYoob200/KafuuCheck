//! Code-first DTO schema, field constraint, and enum metadata models.

use serde::{Deserialize, Serialize};

/// Validation or format constraint extracted from DataAnnotations or `class-validator`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum FieldConstraint {
    /// Field is required / non-empty.
    Required,
    /// Must be a valid email address.
    Email,
    /// Must be a valid UUID / GUID.
    Uuid,
    /// Must be a valid URL / URI.
    Url,
    /// Must be an ISO-8601 date-time string.
    DateTime,
    /// Minimum string length.
    MinLength {
        /// Minimum character length.
        value: usize,
    },
    /// Maximum string length.
    MaxLength {
        /// Maximum character length.
        value: usize,
    },
    /// Minimum numeric value.
    Minimum {
        /// Inclusive minimum bound.
        value: f64,
    },
    /// Maximum numeric value.
    Maximum {
        /// Inclusive maximum bound.
        value: f64,
    },
    /// Regular expression constraint.
    Pattern {
        /// Regex pattern string.
        regex: String,
    },
}

/// Classification of an extracted DTO type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DtoKind {
    /// Class, record, struct, or TypeScript interface object.
    Object,
    /// Enum declaration.
    Enum,
    /// Type alias.
    Alias,
}

/// Single property/field belonging to a `DtoSchema`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DtoField {
    /// Property or parameter identifier in source code (e.g., `"Email"`).
    pub code_name: String,
    /// Serialized JSON property name (e.g., `"email"` or `[JsonPropertyName]` alias).
    pub json_name: String,
    /// Declared type expression (e.g., `"string"`, `"List<OrderItemDto>"`, `"int"`).
    pub type_name: String,
    /// `true` if explicitly nullable (`?` or `| null`).
    pub is_nullable: bool,
    /// `true` if optional in request/response payloads.
    pub is_optional: bool,
    /// Optional default value expression.
    pub default_value: Option<String>,
    /// Optional doc description.
    pub description: Option<String>,
    /// Extracted validation constraints.
    pub constraints: Vec<FieldConstraint>,
}

/// Extracted DTO, record, interface, or enum schema from workspace source code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DtoSchema {
    /// Unqualified DTO type name.
    pub name: String,
    /// Enclosing namespace or module path, if any.
    pub namespace_or_module: Option<String>,
    /// Workspace-relative forward-slash file path.
    pub file_path: String,
    /// 1-based declaration line number.
    pub line: usize,
    /// DTO kind (`Object`, `Enum`, `Alias`).
    pub kind: DtoKind,
    /// Inherited base types or implemented interfaces.
    pub base_types: Vec<String>,
    /// Declared public fields/properties (for `Object`).
    pub fields: Vec<DtoField>,
    /// Enum member names or string values (for `Enum`).
    pub enum_values: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn dto_schema_and_constraints_round_trip_camel_case() {
        let dto = DtoSchema {
            name: "CreateOrderDto".to_string(),
            namespace_or_module: Some("SampleApi.Services".to_string()),
            file_path: "Services/OrderService.cs".to_string(),
            line: 6,
            kind: DtoKind::Object,
            base_types: vec![],
            fields: vec![DtoField {
                code_name: "Number".to_string(),
                json_name: "number".to_string(),
                type_name: "string".to_string(),
                is_nullable: false,
                is_optional: false,
                default_value: None,
                description: Some("Order reference number".to_string()),
                constraints: vec![
                    FieldConstraint::Required,
                    FieldConstraint::MinLength { value: 3 },
                ],
            }],
            enum_values: vec![],
        };

        let val = serde_json::to_value(&dto).unwrap();
        assert_eq!(val["kind"], "object");
        assert_eq!(val["fields"][0]["jsonName"], "number");
        assert_eq!(val["fields"][0]["constraints"][1]["kind"], "minLength");
        assert_eq!(val["fields"][0]["constraints"][1]["value"], 3);

        let decoded: DtoSchema = serde_json::from_value(val).unwrap();
        assert_eq!(decoded, dto);
    }
}
