//! Contract loading and 3-tier priority resolution (OpenAPI > Snapshot > CodeInference).

pub mod openapi;
pub mod schema_synth;
pub mod snapshot;

use crate::config::KafuuConfig;
use crate::error::KafuuResult;
use crate::model::{ContractSource, EndpointMeta, ExpectedContract};
use openapi::OpenApiCatalog;
use schema_synth::DtoSchemaIndex;
use snapshot::load_snapshot;
use std::collections::HashMap;
use std::path::Path;

const AUTO_OPENAPI_CANDIDATES: &[&str] = &[
    "openapi.json",
    "openapi.yaml",
    "openapi.yml",
    "swagger.json",
];

/// Resolves expected response contracts using OpenAPI > Snapshot > CodeInference priority.
#[derive(Debug, Clone)]
pub struct ContractResolver {
    openapi: Option<OpenApiCatalog>,
    snapshots_dir: String,
    code_inferred: HashMap<String, ExpectedContract>,
}

impl ContractResolver {
    /// Initializes a `ContractResolver` for `workspace_root`, loading any configured or
    /// auto-discovered OpenAPI specification.
    pub async fn load(workspace_root: &Path, config: &KafuuConfig) -> KafuuResult<Self> {
        let source = if let Some(ref explicit) = config.server.openapi_source {
            Some(explicit.clone())
        } else {
            AUTO_OPENAPI_CANDIDATES
                .iter()
                .find(|name| workspace_root.join(name).is_file())
                .map(|s| (*s).to_string())
        };

        let openapi = match source {
            Some(src) => Some(
                OpenApiCatalog::load_from_source(workspace_root, &src, config.testing.timeout_ms)
                    .await?,
            ),
            None => None,
        };

        Ok(Self {
            openapi,
            snapshots_dir: config.server.snapshots_dir.clone(),
            code_inferred: HashMap::new(),
        })
    }

    /// Registers code-inferred response contracts from endpoint return types and DTO schemas.
    pub fn register_code_inferred(
        &mut self,
        endpoints: &[EndpointMeta],
        dto_index: &DtoSchemaIndex,
    ) {
        self.code_inferred.clear();
        for ep in endpoints {
            let schema = ep
                .response_type
                .as_deref()
                .map(|rt| dto_index.compile_type_to_json_schema(rt));
            if let Some(json_schema) = schema {
                self.code_inferred.insert(
                    ep.endpoint_id.clone(),
                    ExpectedContract {
                        endpoint_id: ep.endpoint_id.clone(),
                        status_code: 200,
                        source: ContractSource::CodeInference {
                            dto_name: ep.response_type.clone().unwrap_or_default(),
                        },
                        json_schema,
                    },
                );
            }
        }
    }

    /// Enriches endpoints with OpenAPI metadata (if loaded) and code-first DTO schemas/samples.
    pub fn enrich_endpoints(&self, endpoints: &mut [EndpointMeta], dto_index: &DtoSchemaIndex) {
        for ep in endpoints.iter_mut() {
            if let Some(ref catalog) = self.openapi {
                catalog.merge_into_endpoint(ep);
            }
            dto_index.enrich_endpoint_schemas(ep);
        }
    }

    /// Resolves the `ExpectedContract` for `endpoint_id`: OpenAPI > Snapshot > CodeInference.
    pub fn resolve_contract(
        &self,
        workspace_root: &Path,
        endpoint_id: &str,
    ) -> KafuuResult<Option<ExpectedContract>> {
        if let Some(ref catalog) = self.openapi {
            if let Some(contract) = catalog.get(endpoint_id) {
                return Ok(Some(contract.clone()));
            }
        }

        if let Some(snap) = load_snapshot(workspace_root, &self.snapshots_dir, endpoint_id)? {
            return Ok(Some(snap));
        }

        Ok(self.code_inferred.get(endpoint_id).cloned())
    }
}
