//! SARIF v2.1.0, JSON batch report, and deterministic terminal table formatters.

use crate::model::{
    ArchViolation, EndpointMeta, MapConfidenceSummary, PillarName, ReadinessScorecard, Verdict,
};
use crate::IndexSummary;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Per-endpoint entry in a `BatchCheckReport`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointCheckEntry {
    /// Endpoint metadata.
    pub endpoint: EndpointMeta,
    /// Call-graph edge confidence summary.
    pub map_confidence: MapConfidenceSummary,
    /// Number of reachable `FunctionNode`s in the endpoint's `FunctionMap`.
    pub node_count: usize,
    /// Number of directed `CallEdge`s in the endpoint's `FunctionMap`.
    pub edge_count: usize,
    /// Runtime 4-pillar readiness scorecard (`None` in `--static-only` mode).
    pub scorecard: Option<ReadinessScorecard>,
}

/// Complete batch evaluation report produced by `kafuucheck check`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchCheckReport {
    /// KafuuCheck tool version.
    pub version: String,
    /// Normalized workspace root path.
    pub workspace_path: String,
    /// `true` when run with `--static-only`.
    pub static_only: bool,
    /// Workspace indexing summary.
    pub index_summary: IndexSummary,
    /// Evaluated endpoints and their static/runtime summaries.
    pub endpoints: Vec<EndpointCheckEntry>,
    /// Optional static architecture boundary violations.
    pub architecture_violations: Vec<ArchViolation>,
    /// Combined overall verdict across all evaluated endpoints.
    pub overall_verdict: Verdict,
}

/// Formats a `BatchCheckReport` as a deterministic, ANSI-free plain-text table.
pub fn format_table_report(report: &BatchCheckReport) -> String {
    let mut out = String::new();
    let mode = if report.static_only {
        "Static-Only"
    } else {
        "Runtime + Static"
    };
    let frameworks = if report.index_summary.detected_frameworks.is_empty() {
        "none".to_string()
    } else {
        report.index_summary.detected_frameworks.join(", ")
    };

    out.push_str(&format!(
        "KafuuCheck v{} ({mode})\nWorkspace: {}\nFrameworks: {frameworks} | Files: {} | Endpoints: {}\n\n",
        report.version,
        report.workspace_path,
        report.index_summary.files_scanned,
        report.endpoints.len()
    ));

    out.push_str(&format!(
        "{:<8} {:<7} {:<30} {:>6} {:>11} {:>10} {:>10}\n",
        "VERDICT", "METHOD", "ROUTE", "NODES", "MAP_CONF", "MEDIAN_MS", "PAYLOAD_B"
    ));
    out.push_str(&"-".repeat(88));
    out.push('\n');

    let mut pass_count = 0usize;
    let mut warn_count = 0usize;
    let mut fail_count = 0usize;

    for entry in &report.endpoints {
        let verdict_label = match entry.scorecard.as_ref().map(|s| s.overall_verdict) {
            Some(Verdict::Pass) => {
                pass_count += 1;
                "PASS"
            }
            Some(Verdict::Warning) => {
                warn_count += 1;
                "WARN"
            }
            Some(Verdict::Fail) => {
                fail_count += 1;
                "FAIL"
            }
            Some(Verdict::Skipped) | None => "STATIC",
        };

        let map_conf = format!("{:.0}% exact", entry.map_confidence.exact_ratio * 100.0);
        let (median_str, payload_str) = match entry
            .scorecard
            .as_ref()
            .and_then(|s| s.probe_metrics.as_ref())
        {
            Some(m) => (
                format!("{:.1}", m.median_latency_ms),
                m.payload_bytes.to_string(),
            ),
            None => ("-".to_string(), "-".to_string()),
        };

        out.push_str(&format!(
            "{:<8} {:<7} {:<30} {:>6} {:>11} {:>10} {:>10}\n",
            verdict_label,
            entry.endpoint.http_method.as_str(),
            entry.endpoint.route_template,
            entry.node_count,
            map_conf,
            median_str,
            payload_str
        ));

        if let Some(ref sc) = entry.scorecard {
            for pillar in &sc.pillars {
                if matches!(pillar.verdict, Verdict::Warning | Verdict::Fail) {
                    out.push_str(&format!("  - [{:?}] {}\n", pillar.pillar, pillar.summary));
                    for finding in &pillar.findings {
                        out.push_str(&format!("      * {finding}\n"));
                    }
                }
            }
        }
    }

    if !report.architecture_violations.is_empty() {
        out.push_str("\nArchitecture Lint\n");
        for v in &report.architecture_violations {
            out.push_str(&format!(
                "  - {}:{} [{}] {}\n",
                v.file_path, v.line, v.endpoint_id, v.message
            ));
        }
    }

    let overall_label = match report.overall_verdict {
        Verdict::Pass | Verdict::Skipped => "PASS",
        Verdict::Warning => "WARN",
        Verdict::Fail => "FAIL",
    };

    out.push_str(&format!(
        "\nOverall Verdict: {overall_label} (Endpoints: {}, Pass: {pass_count}, Warn: {warn_count}, Fail: {fail_count})\n",
        report.endpoints.len()
    ));

    out
}

/// Converts a `BatchCheckReport` into an OASIS SARIF v2.1.0 JSON document.
pub fn build_sarif_report(report: &BatchCheckReport) -> Value {
    let mut results = Vec::new();

    for entry in &report.endpoints {
        let Some(ref sc) = entry.scorecard else {
            continue;
        };
        for pillar in &sc.pillars {
            let level = match pillar.verdict {
                Verdict::Fail => "error",
                Verdict::Warning => "warning",
                Verdict::Pass | Verdict::Skipped => continue,
            };
            let rule_id = match pillar.pillar {
                PillarName::ContractAccuracy => "KAFUU001",
                PillarName::LatencyThreshold => "KAFUU002",
                PillarName::PayloadEfficiency => "KAFUU003",
                PillarName::ErrorPredictability => "KAFUU004",
            };
            let msg_text = if pillar.findings.is_empty() {
                format!("[{}] {}", entry.endpoint.endpoint_id, pillar.summary)
            } else {
                format!(
                    "[{}] {}: {}",
                    entry.endpoint.endpoint_id,
                    pillar.summary,
                    pillar.findings.join("; ")
                )
            };

            results.push(json!({
                "ruleId": rule_id,
                "level": level,
                "message": { "text": msg_text },
                "locations": [{
                    "physicalLocation": {
                        "artifactLocation": {
                            "uri": entry.endpoint.file_path.trim_start_matches('/')
                        },
                        "region": {
                            "startLine": entry.endpoint.line.max(1)
                        }
                    }
                }]
            }));
        }
    }

    for arch in &report.architecture_violations {
        results.push(json!({
            "ruleId": "KAFUU100",
            "level": "warning",
            "message": { "text": arch.message },
            "locations": [{
                "physicalLocation": {
                    "artifactLocation": {
                        "uri": arch.file_path.trim_start_matches('/')
                    },
                    "region": {
                        "startLine": arch.line.max(1)
                    }
                }
            }]
        }));
    }

    json!({
        "$schema": "https://json.schemastore.org/sarif-2.1.0.json",
        "version": "2.1.0",
        "runs": [{
            "tool": {
                "driver": {
                    "name": "KafuuCheck",
                    "version": env!("CARGO_PKG_VERSION"),
                    "informationUri": "https://github.com/kafuucheck/kafuucheck",
                    "rules": [
                        {
                            "id": "KAFUU001",
                            "name": "ContractAccuracy",
                            "shortDescription": { "text": "API response must conform to expected contract schema" }
                        },
                        {
                            "id": "KAFUU002",
                            "name": "LatencyThreshold",
                            "shortDescription": { "text": "API median response latency must stay within budget" }
                        },
                        {
                            "id": "KAFUU003",
                            "name": "PayloadEfficiency",
                            "shortDescription": { "text": "API response payload size must stay within byte budget" }
                        },
                        {
                            "id": "KAFUU004",
                            "name": "ErrorPredictability",
                            "shortDescription": { "text": "API must handle invalid edge-case inputs without 5xx crashes or leaked internals" }
                        },
                        {
                            "id": "KAFUU100",
                            "name": "ArchitectureBoundary",
                            "shortDescription": { "text": "Internal call graph must respect configured architectural role boundaries" }
                        }
                    ]
                }
            },
            "results": results
        }]
    })
}
