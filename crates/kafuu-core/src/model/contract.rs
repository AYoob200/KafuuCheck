//! Expected response contracts and structural JSON diff result models.

use serde::{Deserialize, Serialize};

/// Origin of an expected response contract for an endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ContractSource {
    /// Loaded from an OpenAPI 3.0/3.1 JSON or YAML specification.
    OpenApi {
        /// File path or URL of the OpenAPI specification.
        source: String,
    },
    /// Loaded from a local baseline snapshot schema file.
    Snapshot {
        /// Workspace-relative path to the snapshot JSON file.
        path: String,
    },
    /// Synthesized directly from workspace C# or TypeScript DTO source code.
    CodeInference {
        /// Root DTO or return type name used for inference.
        dto_name: String,
    },
    /// No contract source available for the endpoint.
    None,
}

/// Expected JSON Schema contract for a specific endpoint and HTTP status code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpectedContract {
    /// Target endpoint ID (`"{METHOD}:{canonical_route}"`).
    pub endpoint_id: String,
    /// HTTP status code this schema applies to (e.g., `200`).
    pub status_code: u16,
    /// Origin of this contract.
    pub source: ContractSource,
    /// Compiled-compatible JSON Schema value.
    pub json_schema: serde_json::Value,
}

/// Classification of a single contract validation or diff finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContractIssueKind {
    /// A required property in the schema is missing from the response payload.
    MissingRequiredField,
    /// A JSON value's runtime type does not match the schema's declared type.
    TypeMismatch,
    /// A non-nullable property returned `null`.
    UnexpectedNull,
    /// A JSON Schema constraint (enum, format, minimum, pattern, etc.) failed.
    SchemaConstraintViolation,
    /// Response contains a property not declared in the OpenAPI/snapshot schema.
    UndocumentedExtraField,
    /// Response body was expected to be JSON but failed to parse.
    InvalidJsonBody,
    /// Actual HTTP status code did not match the expected contract status code.
    UnexpectedStatusCode,
    /// No contract exists for the endpoint.
    MissingContract,
}

/// Single structural discrepancy between an expected contract and an actual response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContractIssue {
    /// JSONPath or pointer to the offending field (e.g., `"$.items[0].price"`).
    pub json_path: String,
    /// Category of discrepancy.
    pub kind: ContractIssueKind,
    /// Human-readable expected shape or constraint.
    pub expected: String,
    /// Human-readable actual value or type observed.
    pub actual: String,
    /// Diagnostic explanation of the mismatch.
    pub message: String,
}

/// Summary of contract comparison results for a single endpoint probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffResult {
    /// Source of the contract used during validation.
    pub contract_source: ContractSource,
    /// All contract issues detected.
    pub issues: Vec<ContractIssue>,
    /// Count of `ContractIssueKind::UndocumentedExtraField` findings.
    pub undocumented_fields_count: usize,
    /// Count of hard contract failures (all issue kinds except undocumented extra fields).
    pub hard_mismatch_count: usize,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use serde_json::json;

    #[test]
    fn contract_source_and_diff_result_round_trip() {
        let contract = ExpectedContract {
            endpoint_id: "GET:/api/orders/{}".to_string(),
            status_code: 200,
            source: ContractSource::OpenApi {
                source: "openapi.json".to_string(),
            },
            json_schema: json!({
                "type": "object",
                "required": ["id"],
                "properties": { "id": { "type": "string" } }
            }),
        };
        let encoded = serde_json::to_value(&contract).unwrap();
        assert_eq!(encoded["endpointId"], "GET:/api/orders/{}");
        assert_eq!(encoded["source"]["kind"], "openApi");
        let decoded: ExpectedContract = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, contract);

        let diff = DiffResult {
            contract_source: ContractSource::Snapshot {
                path: ".kafuu/snapshots/GET_api_orders.json".to_string(),
            },
            issues: vec![ContractIssue {
                json_path: "$.extra".to_string(),
                kind: ContractIssueKind::UndocumentedExtraField,
                expected: "declared property".to_string(),
                actual: "extra".to_string(),
                message: "undocumented field".to_string(),
            }],
            undocumented_fields_count: 1,
            hard_mismatch_count: 0,
        };
        let diff_val = serde_json::to_value(&diff).unwrap();
        assert_eq!(diff_val["undocumentedFieldsCount"], 1);
        assert_eq!(diff_val["hardMismatchCount"], 0);
        let diff_decoded: DiffResult = serde_json::from_value(diff_val).unwrap();
        assert_eq!(diff_decoded, diff);
    }
}
