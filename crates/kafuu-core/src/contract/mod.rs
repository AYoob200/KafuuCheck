//! Contract loading and priority resolution across OpenAPI specs and baseline snapshots.

pub mod openapi;
pub mod snapshot;

use crate::config::KafuuConfig;
use crate::error::KafuuResult;
use crate::model::ExpectedContract;
use openapi::OpenApiCatalog;
use snapshot::load_snapshot;
use std::path::Path;

const AUTO_OPENAPI_CANDIDATES: &[&str] = &[
    "openapi.json",
    "openapi.yaml",
    "openapi.yml",
    "swagger.json",
];

/// Resolves expected response contracts using OpenAPI priority over local snapshots.
#[derive(Debug, Clone)]
pub struct ContractResolver {
    openapi: Option<OpenApiCatalog>,
    snapshots_dir: String,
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
        })
    }

    /// Resolves the `ExpectedContract` for `endpoint_id`, preferring OpenAPI over saved snapshots.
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

        load_snapshot(workspace_root, &self.snapshots_dir, endpoint_id)
    }
}
