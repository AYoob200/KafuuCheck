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
use contract::openapi::export_openapi_31;
use contract::schema_synth::DtoSchemaIndex;
use contract::snapshot::save_snapshot;
use contract::ContractResolver;
use evaluator::arch_lint::lint_architecture;
use evaluator::diff::evaluate_contract_diff;
use evaluator::rules::compute_readiness_scorecard;
use indexer::graph_builder::WorkspaceGraph;
use indexer::symbol_table::SymbolTable;
use model::{
    ArchViolation, DtoSchema, EndpointMeta, EndpointSwaggerSpec, ExpectedContract, FunctionMap,
    HttpExecutionResult, InteractiveRequest, ProbeMetrics, ReadinessScorecard, RequestEcho,
    SourceLine, SourceSnippet,
};
use parser::ParserRegistry;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tester::curl_builder::build_curl_command;
use tester::edge_cases::{check_fuzz_eligibility, run_edge_case_probes};
use tester::fixtures::{prepare_request, RequestOverrides};
use tester::http_runner::HttpRunner;
use tester::interactive::execute_interactive_request;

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
    dto_index: DtoSchemaIndex,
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
        let dto_index = DtoSchemaIndex::from_extracted_files(&files);
        let mut symbol_table = SymbolTable::build(files, &config)?;
        for ep in &mut symbol_table.endpoints {
            dto_index.enrich_endpoint_schemas(ep);
        }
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
                dto_index,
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

    /// Builds the reachable `FunctionMap` (with cross-function `DataFlowGraph`) for a single endpoint.
    pub fn build_function_map(&self, endpoint_id: &str) -> KafuuResult<FunctionMap> {
        let endpoint = self.get_endpoint(endpoint_id)?;
        self.graph
            .extract_function_map_with_dataflow(endpoint, &self.symbol_table)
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

    /// Resolves the `ExpectedContract` for `endpoint_id` (OpenAPI > Snapshot > CodeInference).
    pub async fn resolve_contract(
        &self,
        endpoint_id: &str,
    ) -> KafuuResult<Option<ExpectedContract>> {
        let _ = self.get_endpoint(endpoint_id)?;
        let mut resolver = ContractResolver::load(&self.workspace_root, &self.config).await?;
        resolver.register_code_inferred(&self.symbol_table.endpoints, &self.dto_index);
        resolver.resolve_contract(&self.workspace_root, endpoint_id)
    }

    /// Returns all extracted DTO, record, interface, and enum schemas sorted by name.
    pub fn list_dto_schemas(&self) -> Vec<DtoSchema> {
        let mut schemas: Vec<DtoSchema> = self.dto_index.all_schemas().cloned().collect();
        schemas.sort_by(|a, b| a.name.cmp(&b.name));
        schemas
    }

    /// Returns the complete Swagger-ready specification for a single endpoint.
    pub async fn get_swagger_spec(&self, endpoint_id: &str) -> KafuuResult<EndpointSwaggerSpec> {
        let mut endpoint = self.get_endpoint(endpoint_id)?.clone();
        let mut resolver = ContractResolver::load(&self.workspace_root, &self.config).await?;
        resolver.register_code_inferred(&self.symbol_table.endpoints, &self.dto_index);
        resolver.enrich_endpoints(std::slice::from_mut(&mut endpoint), &self.dto_index);

        let request_schema = endpoint
            .request_body
            .as_ref()
            .and_then(|rb| rb.json_schema.clone());
        let sample_request_body = endpoint
            .request_body
            .as_ref()
            .and_then(|rb| rb.sample_json.clone());

        let expected_contract = resolver.resolve_contract(&self.workspace_root, endpoint_id)?;
        let sample_response_body = expected_contract
            .as_ref()
            .map(|c| self.dto_index.generate_sample_json(&c.json_schema));

        let base = self.config.server.base_url.trim_end_matches('/');
        let path = endpoint.route_template.trim_start_matches('/');
        let default_echo = RequestEcho {
            method: endpoint.http_method,
            final_url: format!("{base}/{path}"),
            headers: self.config.auth.headers.clone(),
            body_preview: sample_request_body
                .as_ref()
                .map(|v| serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string())),
        };
        let default_curl = build_curl_command(&default_echo, true);

        Ok(EndpointSwaggerSpec {
            endpoint,
            request_schema,
            sample_request_body,
            expected_contract,
            sample_response_body,
            default_curl,
        })
    }

    /// Exports all discovered endpoints and DTO schemas as an OpenAPI 3.1.0 JSON document.
    pub fn export_openapi_31(
        &self,
        title: Option<&str>,
        version: Option<&str>,
    ) -> serde_json::Value {
        export_openapi_31(
            title.unwrap_or("KafuuCheck API"),
            version.unwrap_or("1.0.0"),
            Some(&self.config.server.base_url),
            &self.symbol_table.endpoints,
            &self.dto_index,
        )
    }

    /// Executes a single-shot interactive Swagger HTTP request with contract diffing and live flow trace.
    pub async fn execute_interactive(
        &self,
        execution_id: u64,
        req: &InteractiveRequest,
    ) -> KafuuResult<HttpExecutionResult> {
        let endpoint = self.get_endpoint(&req.endpoint_id)?;
        let mut resolver = ContractResolver::load(&self.workspace_root, &self.config).await?;
        resolver.register_code_inferred(&self.symbol_table.endpoints, &self.dto_index);
        let contract = resolver.resolve_contract(&self.workspace_root, &req.endpoint_id)?;
        let map = if req.trace_data_flow {
            Some(self.build_function_map(&req.endpoint_id)?)
        } else {
            None
        };

        execute_interactive_request(
            execution_id,
            req,
            endpoint,
            &self.config.server.base_url,
            self.config.testing.timeout_ms,
            &self.config.auth.headers,
            contract.as_ref(),
            map.as_ref(),
        )
        .await
    }

    /// Reads a path-jailed source code snippet around `target_line` within the indexed workspace.
    pub fn get_source_snippet(
        &self,
        file_path: &str,
        target_line: usize,
        context_lines: usize,
    ) -> KafuuResult<SourceSnippet> {
        let rel = file_path.replace('\\', "/");
        if rel.starts_with('/') || rel.contains("..") {
            return Err(KafuuError::SecurityViolation(format!(
                "invalid relative workspace path '{file_path}'"
            )));
        }

        let file_name = Path::new(&rel)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase();
        if file_name == ".env"
            || file_name.starts_with(".env.")
            || file_name.ends_with(".pem")
            || file_name.ends_with(".key")
            || file_name.ends_with(".pfx")
            || file_name.ends_with(".p12")
            || file_name.starts_with("id_rsa")
        {
            return Err(KafuuError::SecurityViolation(format!(
                "access to sensitive file '{file_path}' is forbidden"
            )));
        }

        let canonical_root = std::fs::canonicalize(&self.workspace_root).map_err(|e| {
            KafuuError::SecurityViolation(format!("cannot canonicalize workspace root: {e}"))
        })?;
        let joined = self.workspace_root.join(Path::new(&rel));
        let canonical_target = std::fs::canonicalize(&joined).map_err(|e| {
            KafuuError::SecurityViolation(format!("cannot access '{file_path}': {e}"))
        })?;
        if !canonical_target.starts_with(&canonical_root) {
            return Err(KafuuError::SecurityViolation(format!(
                "path '{file_path}' escapes workspace root"
            )));
        }

        let content = std::fs::read_to_string(&canonical_target)
            .map_err(|e| KafuuError::InvalidInput(format!("failed to read '{file_path}': {e}")))?;
        let all_lines: Vec<&str> = content.lines().collect();
        let total = all_lines.len();
        let clamped_target = target_line.max(1).min(total.max(1));
        let start_line = clamped_target.saturating_sub(context_lines).max(1);
        let end_line = (clamped_target + context_lines).min(total.max(1));

        let lines = if total == 0 {
            Vec::new()
        } else {
            (start_line..=end_line)
                .map(|ln| SourceLine {
                    line_number: ln,
                    text: all_lines.get(ln - 1).copied().unwrap_or("").to_string(),
                    is_target: ln == clamped_target,
                })
                .collect()
        };

        let language = match Path::new(&rel).extension().and_then(|e| e.to_str()) {
            Some("cs") => "csharp",
            Some("ts" | "tsx") => "typescript",
            Some("js" | "jsx") => "javascript",
            _ => "text",
        }
        .to_string();

        Ok(SourceSnippet {
            file_path: rel,
            language,
            target_line: clamped_target,
            start_line,
            end_line,
            lines,
        })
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
