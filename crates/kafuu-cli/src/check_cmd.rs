use clap::ValueEnum;
use kafuu_core::evaluator::sarif::{
    build_sarif_report, format_table_report, BatchCheckReport, EndpointCheckEntry,
};
use kafuu_core::model::Verdict;
use kafuu_core::tester::fixtures::RequestOverrides;
use kafuu_core::{KafuuError, WorkspaceEngine};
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
}

pub async fn run_check_command(opts: CheckOptions) -> ExitCode {
    match execute_check(&opts).await {
        Ok((report, exit_code)) => {
            let formatted = match opts.format {
                OutputFormat::Table => format_table_report(&report),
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

async fn execute_check(opts: &CheckOptions) -> Result<(BatchCheckReport, ExitCode), KafuuError> {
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
            map_confidence: map.map_confidence,
            node_count: map.nodes.len(),
            edge_count: map.edges.len(),
            scorecard,
        });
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

    Ok((report, exit_code))
}
