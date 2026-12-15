//! Pure, multi-context core library for KafuuCheck.

pub mod config;
pub mod contract;
pub mod error;
pub mod evaluator;
pub mod indexer;
pub mod model;
pub mod parser;
pub mod tester;

pub use error::{KafuuError, KafuuResult};

use config::KafuuConfig;
use contract::snapshot::save_snapshot;
use contract::ContractResolver;
use evaluator::arch_lint::lint_architecture;
use evaluator::diff::evaluate_contract_diff;
use evaluator::rules::compute_readiness_scorecard;
use indexer::graph_builder::WorkspaceGraph;
use indexer::symbol_table::SymbolTable;
use model::{
    ArchViolation, EndpointMeta, ExpectedContract, FunctionMap, ProbeMetrics, ReadinessScorecard,
};
use parser::ParserRegistry;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tester::edge_cases::{check_fuzz_eligibility, run_edge_case_probes};
use tester::fixtures::{prepare_request, RequestOverrides};
use tester::http_runner::HttpRunner;

/// Normalizes `full_path` relative to `workspace_root` using forward slashes (`/`)
/// regardless of host operating system (Windows `\` vs POSIX `/`).
pub fn normalize_rel_path(workspace_root: &Path, full_path: &Path) -> String {
    let stripped = full_path.strip_prefix(workspace_root).unwrap_or(full_path);
    let raw = stripped.to_string_lossy().replace('\\', "/");
    raw.trim_start_matches("./")
        .trim_start_matches('/')
        .to_string()
}

/// Summary statistics returned after indexing a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexSummary {
    /// Number of source files parsed.
    pub files_scanned: usize,
    /// Number of HTTP endpoints discovered.
    pub endpoints_found: usize,
    /// Deduplicated list of detected backend frameworks.
    pub detected_frameworks: Vec<String>,
    /// Elapsed indexing time in milliseconds.
    pub duration_ms: u64,
}

/// High-level multi-context engine facade holding an indexed workspace, config, and call graph.
#[derive(Debug, Clone)]
pub struct WorkspaceEngine {
    workspace_root: PathBuf,
    config: KafuuConfig,
    symbol_table: SymbolTable,
    graph: WorkspaceGraph,
}

impl WorkspaceEngine {
    /// Loads configuration, parses all supported files in `workspace_root`, builds the symbol table
    /// and `WorkspaceGraph`, and returns `(WorkspaceEngine, IndexSummary)`.
    pub fn index(
        workspace_root: PathBuf,
        explicit_config: Option<PathBuf>,
    ) -> KafuuResult<(Self, IndexSummary)> {
        let start = Instant::now();
        let config = KafuuConfig::load_for_workspace(&workspace_root, explicit_config.as_deref())?;
        let registry = ParserRegistry::with_defaults()?;
        let files = registry.parse_workspace(&workspace_root, &config.project.framework)?;
        let symbol_table = SymbolTable::build(files, &config)?;
        let graph = WorkspaceGraph::build(&symbol_table);

        let summary = IndexSummary {
            files_scanned: symbol_table.indexed_files,
            endpoints_found: symbol_table.endpoints.len(),
            detected_frameworks: symbol_table.detected_frameworks.clone(),
            duration_ms: start.elapsed().as_millis() as u64,
        };

        Ok((
            Self {
                workspace_root,
                config,
                symbol_table,
                graph,
            },
            summary,
        ))
    }

    /// Returns all discovered HTTP endpoints sorted deterministically.
    pub fn list_endpoints(&self) -> &[EndpointMeta] {
        &self.symbol_table.endpoints
    }

    /// Looks up a single `EndpointMeta` by `endpoint_id`.
    pub fn get_endpoint(&self, endpoint_id: &str) -> KafuuResult<&EndpointMeta> {
        self.symbol_table
            .endpoints
            .iter()
            .find(|ep| ep.endpoint_id == endpoint_id)
            .ok_or_else(|| KafuuError::EndpointNotFound {
                endpoint_id: endpoint_id.to_string(),
            })
    }

    /// Builds the reachable `FunctionMap` for a single endpoint.
    pub fn build_function_map(&self, endpoint_id: &str) -> KafuuResult<FunctionMap> {
        let endpoint = self.get_endpoint(endpoint_id)?;
        self.graph.build_function_map(endpoint)
    }

    /// Returns all endpoints transitively affected by an edit at `(file_path, line)`.
    pub fn affected_endpoints(&self, file_path: &str, line: usize) -> Vec<EndpointMeta> {
        let rel = normalize_rel_path(&self.workspace_root, Path::new(file_path));
        self.graph
            .affected_endpoints(&self.symbol_table.endpoints, &rel, line)
    }

    /// Evaluates opt-in static architecture boundary rules across all endpoint maps.
    pub fn lint_architecture(&self) -> KafuuResult<Vec<ArchViolation>> {
        let mut maps = Vec::with_capacity(self.symbol_table.endpoints.len());
        for ep in &self.symbol_table.endpoints {
            maps.push(self.graph.build_function_map(ep)?);
        }
        Ok(lint_architecture(&maps, &self.config.architecture.rules))
    }

    /// Returns the loaded `KafuuConfig`.
    pub fn config(&self) -> &KafuuConfig {
        &self.config
    }

    /// Returns the indexed workspace root path.
    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    /// Returns detected frameworks for the indexed workspace.
    pub fn detected_frameworks(&self) -> &[String] {
        &self.symbol_table.detected_frameworks
    }

    /// Returns total indexed source file count.
    pub fn indexed_files(&self) -> usize {
        self.symbol_table.indexed_files
    }

    /// Overrides the configured `server.openapi_source` for this engine instance.
    pub fn set_openapi_source(&mut self, source: String) {
        self.config.server.openapi_source = Some(source);
    }

    /// Overrides the configured `server.base_url` for this engine instance.
    pub fn set_base_url(&mut self, base_url: String) {
        self.config.server.base_url = base_url;
    }

    /// Resolves the `ExpectedContract` for `endpoint_id` (OpenAPI priority over snapshots).
    pub async fn resolve_contract(
        &self,
        endpoint_id: &str,
    ) -> KafuuResult<Option<ExpectedContract>> {
        let _ = self.get_endpoint(endpoint_id)?;
        let resolver = ContractResolver::load(&self.workspace_root, &self.config).await?;
        resolver.resolve_contract(&self.workspace_root, endpoint_id)
    }

    /// Infers a JSON Schema from `response_body` and saves it as a baseline snapshot.
    pub fn save_snapshot(
        &self,
        endpoint_id: &str,
        status_code: u16,
        response_body: &serde_json::Value,
    ) -> KafuuResult<ExpectedContract> {
        let _ = self.get_endpoint(endpoint_id)?;
        save_snapshot(
            &self.workspace_root,
            &self.config.server.snapshots_dir,
            endpoint_id,
            status_code,
            response_body,
        )
    }

    /// Executes a warmed multi-sample HTTP probe for `endpoint_id`.
    pub async fn run_endpoint(
        &self,
        endpoint_id: &str,
        overrides: Option<&RequestOverrides>,
    ) -> KafuuResult<ProbeMetrics> {
        let endpoint = self.get_endpoint(endpoint_id)?;
        let prepared = prepare_request(endpoint, &self.config, overrides)?;
        let runner = HttpRunner::new(self.config.testing.timeout_ms)?;
        runner
            .run_endpoint_probe(&prepared, &self.config.testing)
            .await
    }

    /// Runs live HTTP probe, contract diffing, optional safe edge-case fuzzing, and computes
    /// the deterministic 4-pillar `ReadinessScorecard`.
    pub async fn evaluate_endpoint(
        &self,
        endpoint_id: &str,
        overrides: Option<&RequestOverrides>,
        include_edge_fuzz: Option<bool>,
    ) -> KafuuResult<ReadinessScorecard> {
        let endpoint = self.get_endpoint(endpoint_id)?;
        let prepared = prepare_request(endpoint, &self.config, overrides)?;
        let runner = HttpRunner::new(self.config.testing.timeout_ms)?;
        let probe = runner
            .run_endpoint_probe(&prepared, &self.config.testing)
            .await?;

        let resolver = ContractResolver::load(&self.workspace_root, &self.config).await?;
        let contract = resolver.resolve_contract(&self.workspace_root, endpoint_id)?;
        let diff = evaluate_contract_diff(
            probe.status_code,
            &probe.actual_body,
            contract.as_ref(),
            self.config.thresholds.undocumented_fields,
        )?;

        let fuzz_skip_reason = check_fuzz_eligibility(endpoint, &self.config, include_edge_fuzz)?;
        let edge_outcomes = if fuzz_skip_reason.is_none() {
            run_edge_case_probes(
                &runner,
                endpoint,
                &prepared,
                &self.config,
                include_edge_fuzz,
            )
            .await?
        } else {
            Vec::new()
        };

        Ok(compute_readiness_scorecard(
            endpoint_id,
            &probe,
            &diff,
            edge_outcomes,
            fuzz_skip_reason.as_deref(),
            &self.config.thresholds,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_rel_path;
    use pretty_assertions::assert_eq;
    use std::path::Path;

    #[test]
    fn normalizes_windows_and_posix_paths_to_forward_slashes() {
        let root = Path::new(r"D:\KafuuCheck");
        let full = Path::new(r"D:\KafuuCheck\src\Controllers\OrdersController.cs");
        assert_eq!(
            normalize_rel_path(root, full),
            "src/Controllers/OrdersController.cs"
        );

        let posix_root = Path::new("/workspace/api");
        let posix_full = Path::new("/workspace/api/./src/orders.ts");
        assert_eq!(normalize_rel_path(posix_root, posix_full), "src/orders.ts");

        let relative_only = Path::new(r".\src\Controllers\OrdersController.cs");
        assert_eq!(
            normalize_rel_path(root, relative_only),
            "src/Controllers/OrdersController.cs"
        );
    }
}
