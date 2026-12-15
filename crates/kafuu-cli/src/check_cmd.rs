use clap::ValueEnum;
use kafuu_core::evaluator::sarif::{
    build_sarif_report, format_table_report, BatchCheckReport, EndpointCheckEntry,
};
use kafuu_core::model::{FunctionMap, Verdict};
use kafuu_core::tester::fixtures::RequestOverrides;
use kafuu_core::{KafuuError, WorkspaceEngine};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum OutputFormat {
    Table,
    Json,
    Sarif,
}

#[derive(Debug, Clone)]
pub struct CheckOptions {
    pub workspace: PathBuf,
    pub config: Option<PathBuf>,
    pub base_url: Option<String>,
    pub openapi: Option<String>,
    pub endpoint: Option<String>,
    pub format: OutputFormat,
    pub output: Option<PathBuf>,
    pub fuzz: bool,
    pub static_only: bool,
    pub fail_on_warn: bool,
    pub show_calls: bool,
    pub show_flow: bool,
}

#[derive(Debug, Clone)]
pub struct OpenapiOptions {
    pub workspace: PathBuf,
    pub config: Option<PathBuf>,
    pub title: Option<String>,
    pub version: Option<String>,
    pub out: Option<PathBuf>,
}

pub fn run_openapi_command(opts: OpenapiOptions) -> ExitCode {
    let (engine, _) = match WorkspaceEngine::index(opts.workspace, opts.config) {
        Ok(res) => res,
        Err(err) => {
            tracing::error!(error = %err, "kafuu openapi failed to index workspace");
            return ExitCode::from(2);
        }
    };
    let spec = engine.export_openapi_31(opts.title.as_deref(), opts.version.as_deref());
    let json_text = match serde_json::to_string_pretty(&spec) {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e, "failed to serialize OpenAPI JSON");
            return ExitCode::from(2);
        }
    };
    if let Some(ref out_path) = opts.out {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    tracing::error!(error = %e, "failed to create output directory");
                    return ExitCode::from(2);
                }
            }
        }
        if let Err(e) = std::fs::write(out_path, json_text.as_bytes()) {
            tracing::error!(error = %e, "failed to write OpenAPI file");
            return ExitCode::from(2);
        }
    } else {
        let mut stdout = std::io::stdout().lock();
        if let Err(e) = writeln!(stdout, "{json_text}") {
            tracing::error!(error = %e, "failed to write OpenAPI to stdout");
            return ExitCode::from(2);
        }
    }
    ExitCode::SUCCESS
}

pub async fn run_check_command(opts: CheckOptions) -> ExitCode {
    match execute_check(&opts).await {
        Ok((report, maps, exit_code)) => {
            let formatted = match opts.format {
                OutputFormat::Table => {
                    let mut out = format_table_report(&report);
                    if opts.show_calls || opts.show_flow {
                        for map in &maps {
                            out.push('\n');
                            out.push_str(&format_endpoint_call_flow_tree(map, opts.show_flow));
                        }
                    }
                    out
                }
                OutputFormat::Json => match serde_json::to_string_pretty(&report) {
                    Ok(s) => s,
                    Err(e) => {
                        tracing::error!(error = %e, "failed to serialize JSON report");
                        return ExitCode::from(2);
                    }
                },
                OutputFormat::Sarif => {
                    let sarif = build_sarif_report(&report);
                    match serde_json::to_string_pretty(&sarif) {
                        Ok(s) => s,
                        Err(e) => {
                            tracing::error!(error = %e, "failed to serialize SARIF report");
                            return ExitCode::from(2);
                        }
                    }
                }
            };

            if let Some(ref out_path) = opts.output {
                if let Some(parent) = out_path.parent() {
                    if !parent.as_os_str().is_empty() {
                        if let Err(e) = std::fs::create_dir_all(parent) {
                            tracing::error!(error = %e, path = %parent.display(), "failed to create output directory");
                            return ExitCode::from(2);
                        }
                    }
                }
                if let Err(e) = std::fs::write(out_path, formatted.as_bytes()) {
                    tracing::error!(error = %e, path = %out_path.display(), "failed to write report file");
                    return ExitCode::from(2);
                }
            } else {
                let mut stdout = std::io::stdout().lock();
                if let Err(e) = writeln!(stdout, "{formatted}") {
                    tracing::error!(error = %e, "failed to write report to stdout");
                    return ExitCode::from(2);
                }
            }

            exit_code
        }
        Err(err) => {
            tracing::error!(error = %err, "kafuucheck check failed");
            ExitCode::from(2)
        }
    }
}

async fn execute_check(
    opts: &CheckOptions,
) -> Result<(BatchCheckReport, Vec<FunctionMap>, ExitCode), KafuuError> {
    let ws = opts.workspace.clone();
    let cfg = opts.config.clone();
    let (mut engine, index_summary) =
        tokio::task::spawn_blocking(move || WorkspaceEngine::index(ws, cfg))
            .await
            .map_err(|e| KafuuError::InvalidInput(format!("index task failed: {e}")))??;

    if let Some(ref openapi_src) = opts.openapi {
        engine.set_openapi_source(openapi_src.clone());
    }
    if let Some(ref base_url) = opts.base_url {
        engine.set_base_url(base_url.clone());
    }

    let target_endpoints = if let Some(ref filter_id) = opts.endpoint {
        vec![engine.get_endpoint(filter_id)?.clone()]
    } else {
        engine.list_endpoints().to_vec()
    };

    let overrides = opts.base_url.as_ref().map(|url| RequestOverrides {
        base_url: Some(url.clone()),
        ..Default::default()
    });
    let fuzz_override = if opts.fuzz { Some(true) } else { None };

    let mut entries = Vec::with_capacity(target_endpoints.len());
    let mut maps = Vec::with_capacity(target_endpoints.len());
    for ep in &target_endpoints {
        let map = engine.build_function_map(&ep.endpoint_id)?;
        let scorecard = if opts.static_only {
            None
        } else {
            Some(
                engine
                    .evaluate_endpoint(&ep.endpoint_id, overrides.as_ref(), fuzz_override)
                    .await?,
            )
        };
        entries.push(EndpointCheckEntry {
            endpoint: ep.clone(),
            map_confidence: map.map_confidence.clone(),
            node_count: map.nodes.len(),
            edge_count: map.edges.len(),
            scorecard,
        });
        maps.push(map);
    }

    let architecture_violations = engine.lint_architecture()?;
    let overall_verdict = Verdict::combine(
        entries
            .iter()
            .filter_map(|e| e.scorecard.as_ref().map(|s| s.overall_verdict)),
    );

    let has_fail = overall_verdict == Verdict::Fail;
    let has_warn = overall_verdict == Verdict::Warning || !architecture_violations.is_empty();
    let exit_code = if has_fail || (opts.fail_on_warn && has_warn) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    };

    let report = BatchCheckReport {
        version: env!("CARGO_PKG_VERSION").to_string(),
        workspace_path: engine.workspace_root().to_string_lossy().replace('\\', "/"),
        static_only: opts.static_only,
        index_summary,
        endpoints: entries,
        architecture_violations,
        overall_verdict,
    };

    Ok((report, maps, exit_code))
}

fn format_endpoint_call_flow_tree(map: &FunctionMap, show_flow: bool) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "CALL TREE {} ({})",
        map.endpoint.endpoint_id, map.endpoint.route_template
    );
    if show_flow && !map.data_flow.entry_bindings.is_empty() {
        let bindings: Vec<String> = map
            .data_flow
            .entry_bindings
            .iter()
            .map(|(p, o)| format!("{p} <- {o:?}"))
            .collect();
        let _ = writeln!(out, "  INPUTS: {}", bindings.join(", "));
    }

    let mut edges_by_from: HashMap<&str, Vec<_>> = HashMap::new();
    for e in &map.edges {
        edges_by_from.entry(e.from.as_str()).or_default().push(e);
    }

    let mut visited = HashSet::new();
    render_tree_node(
        &map.endpoint.entry_node_id,
        0,
        map,
        &edges_by_from,
        &mut visited,
        show_flow,
        &mut out,
    );
    if show_flow && !map.data_flow.response_origins.is_empty() {
        let _ = writeln!(out, "  RESPONSE: {:?}", map.data_flow.response_origins);
    }
    out
}

fn render_tree_node(
    node_id: &str,
    depth: usize,
    map: &FunctionMap,
    edges_by_from: &HashMap<&str, Vec<&kafuu_core::model::CallEdge>>,
    visited: &mut HashSet<String>,
    show_flow: bool,
    out: &mut String,
) {
    let indent = "  ".repeat(depth + 1);
    let label = map
        .nodes
        .get(node_id)
        .map(|n| {
            let owner = n
                .owner_type
                .as_deref()
                .map(|o| format!("{o}::"))
                .unwrap_or_default();
            format!(
                "[{:?}] {}{} ({}:{})",
                n.role, owner, n.name, n.file_path, n.line
            )
        })
        .unwrap_or_else(|| node_id.to_string());

    if !visited.insert(node_id.to_string()) {
        let _ = writeln!(out, "{indent}-> {label} [cycle]");
        return;
    }
    let _ = writeln!(out, "{indent}├─ {label}");

    if let Some(edges) = edges_by_from.get(node_id) {
        for edge in edges {
            if show_flow {
                let flow_args: Vec<String> = map
                    .data_flow
                    .edge_bindings
                    .iter()
                    .filter(|eb| {
                        eb.from_node_id == edge.from
                            && eb.to_node_id == edge.to
                            && eb.call_site_line == edge.call_site_line
                    })
                    .map(|eb| format!("{} => {:?}", eb.caller_expression, eb.root_origins))
                    .collect();
                if !flow_args.is_empty() {
                    let _ = writeln!(out, "{indent}   flow: {}", flow_args.join("; "));
                }
            }
            render_tree_node(
                &edge.to,
                depth + 1,
                map,
                edges_by_from,
                visited,
                show_flow,
                out,
            );
        }
    }
}
