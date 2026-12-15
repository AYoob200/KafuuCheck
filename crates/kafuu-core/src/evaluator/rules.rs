//! Deterministic 4-pillar `ReadinessScorecard` rules engine.

use crate::config::{ThresholdsConfig, UndocumentedFieldPolicy};
use crate::model::{
    ContractIssueKind, ContractSource, DiffResult, EdgeCaseProbeOutcome, PillarEvaluation,
    PillarName, ProbeMetrics, ReadinessScorecard, Verdict,
};

/// Computes a deterministic 4-pillar `ReadinessScorecard` from runtime probe, diff, and fuzz data.
///
/// Strictly decoupled from `FunctionMap`, `MapConfidenceSummary`, and `ArchViolation`.
pub fn compute_readiness_scorecard(
    endpoint_id: &str,
    probe: &ProbeMetrics,
    diff: &DiffResult,
    edge_outcomes: Vec<EdgeCaseProbeOutcome>,
    fuzz_skip_reason: Option<&str>,
    thresholds: &ThresholdsConfig,
) -> ReadinessScorecard {
    let pillar1 = evaluate_contract_pillar(diff, thresholds.undocumented_fields);
    let pillar2 = evaluate_latency_pillar(probe, thresholds);
    let pillar3 = evaluate_payload_pillar(probe, thresholds);
    let pillar4 = evaluate_error_predictability_pillar(&edge_outcomes, fuzz_skip_reason);

    let pillars = vec![pillar1, pillar2, pillar3, pillar4];
    let overall_verdict = Verdict::combine(pillars.iter().map(|p| p.verdict));

    ReadinessScorecard {
        endpoint_id: endpoint_id.to_string(),
        overall_verdict,
        probe_metrics: Some(probe.clone()),
        contract_diff: Some(diff.clone()),
        edge_case_outcomes: edge_outcomes,
        pillars,
    }
}

fn evaluate_contract_pillar(
    diff: &DiffResult,
    undocumented_policy: UndocumentedFieldPolicy,
) -> PillarEvaluation {
    if diff.hard_mismatch_count > 0 {
        let findings: Vec<String> = diff
            .issues
            .iter()
            .filter(|i| {
                !matches!(
                    i.kind,
                    ContractIssueKind::UndocumentedExtraField | ContractIssueKind::MissingContract
                )
            })
            .map(|i| format!("{}: {}", i.json_path, i.message))
            .collect();

        return PillarEvaluation {
            pillar: PillarName::ContractAccuracy,
            verdict: Verdict::Fail,
            summary: format!(
                "{} contract mismatch(es) detected",
                diff.hard_mismatch_count
            ),
            findings,
        };
    }

    if matches!(diff.contract_source, ContractSource::None) {
        return PillarEvaluation {
            pillar: PillarName::ContractAccuracy,
            verdict: Verdict::Warning,
            summary: "No OpenAPI schema or baseline snapshot configured for endpoint".to_string(),
            findings: vec![],
        };
    }

    if diff.undocumented_fields_count > 0 {
        let verdict = match undocumented_policy {
            UndocumentedFieldPolicy::Fail => Verdict::Fail,
            UndocumentedFieldPolicy::Warn => Verdict::Warning,
            UndocumentedFieldPolicy::Ignore => Verdict::Pass,
        };
        let findings = if verdict == Verdict::Pass {
            vec![]
        } else {
            diff.issues
                .iter()
                .filter(|i| i.kind == ContractIssueKind::UndocumentedExtraField)
                .map(|i| i.json_path.clone())
                .collect()
        };
        let summary = if verdict == Verdict::Pass {
            "Response conforms to contract (undocumented fields ignored)".to_string()
        } else {
            format!(
                "{} undocumented extra field(s) detected",
                diff.undocumented_fields_count
            )
        };

        return PillarEvaluation {
            pillar: PillarName::ContractAccuracy,
            verdict,
            summary,
            findings,
        };
    }

    PillarEvaluation {
        pillar: PillarName::ContractAccuracy,
        verdict: Verdict::Pass,
        summary: "Response strictly conforms to expected contract".to_string(),
        findings: vec![],
    }
}

fn evaluate_latency_pillar(
    probe: &ProbeMetrics,
    thresholds: &ThresholdsConfig,
) -> PillarEvaluation {
    let pass_ms = thresholds.latency_pass_median_ms as f64;
    let warn_ms = thresholds.latency_warn_median_ms as f64;

    if probe.median_latency_ms <= pass_ms {
        PillarEvaluation {
            pillar: PillarName::LatencyThreshold,
            verdict: Verdict::Pass,
            summary: format!(
                "Median latency {:.1}ms within {}ms pass budget",
                probe.median_latency_ms, thresholds.latency_pass_median_ms
            ),
            findings: vec![],
        }
    } else if probe.median_latency_ms <= warn_ms {
        PillarEvaluation {
            pillar: PillarName::LatencyThreshold,
            verdict: Verdict::Warning,
            summary: format!(
                "Median latency {:.1}ms exceeds {}ms pass budget (warn <= {}ms)",
                probe.median_latency_ms,
                thresholds.latency_pass_median_ms,
                thresholds.latency_warn_median_ms
            ),
            findings: vec![],
        }
    } else {
        PillarEvaluation {
            pillar: PillarName::LatencyThreshold,
            verdict: Verdict::Fail,
            summary: format!(
                "Median latency {:.1}ms exceeds {}ms warn budget",
                probe.median_latency_ms, thresholds.latency_warn_median_ms
            ),
            findings: vec![],
        }
    }
}

fn evaluate_payload_pillar(
    probe: &ProbeMetrics,
    thresholds: &ThresholdsConfig,
) -> PillarEvaluation {
    let max_bytes = thresholds.max_payload_kb * 1024;
    let warn_bytes = (max_bytes * 3) / 4;
    let uncompressed_large_bytes = 64 * 1024;

    if probe.payload_bytes > max_bytes {
        PillarEvaluation {
            pillar: PillarName::PayloadEfficiency,
            verdict: Verdict::Fail,
            summary: format!(
                "Payload size {} bytes exceeds max_payload_kb budget ({} bytes)",
                probe.payload_bytes, max_bytes
            ),
            findings: vec![],
        }
    } else if probe.payload_bytes > warn_bytes {
        PillarEvaluation {
            pillar: PillarName::PayloadEfficiency,
            verdict: Verdict::Warning,
            summary: format!(
                "Payload size {} bytes exceeds 75% of max_payload_kb budget ({} bytes)",
                probe.payload_bytes, warn_bytes
            ),
            findings: vec![],
        }
    } else if probe.payload_bytes > uncompressed_large_bytes && probe.content_encoding.is_none() {
        PillarEvaluation {
            pillar: PillarName::PayloadEfficiency,
            verdict: Verdict::Warning,
            summary: "Payload > 64KB returned without gzip/br Content-Encoding".to_string(),
            findings: vec![],
        }
    } else {
        PillarEvaluation {
            pillar: PillarName::PayloadEfficiency,
            verdict: Verdict::Pass,
            summary: format!("Payload size {} bytes within budget", probe.payload_bytes),
            findings: vec![],
        }
    }
}

fn evaluate_error_predictability_pillar(
    edge_outcomes: &[EdgeCaseProbeOutcome],
    fuzz_skip_reason: Option<&str>,
) -> PillarEvaluation {
    if edge_outcomes.is_empty() {
        return PillarEvaluation {
            pillar: PillarName::ErrorPredictability,
            verdict: Verdict::Skipped,
            summary: format!(
                "Skipped: {}",
                fuzz_skip_reason.unwrap_or("no edge cases executed")
            ),
            findings: vec![],
        };
    }

    let mut hard_failures = Vec::new();
    for outcome in edge_outcomes {
        if outcome.status_code.is_none() {
            hard_failures.push(format!(
                "{} ({}): request failed without HTTP response ({})",
                outcome.case_name,
                outcome.target_location,
                outcome.error_detail.as_deref().unwrap_or("transport error")
            ));
        } else if outcome.status_code.is_some_and(|code| code >= 500) {
            hard_failures.push(format!(
                "{} ({}): returned HTTP {}",
                outcome.case_name,
                outcome.target_location,
                outcome.status_code.unwrap_or(500)
            ));
        } else if outcome.leaked_sensitive_error {
            hard_failures.push(format!(
                "{} ({}): leaked sensitive error ({})",
                outcome.case_name,
                outcome.target_location,
                outcome
                    .error_detail
                    .as_deref()
                    .unwrap_or("sensitive pattern")
            ));
        }
    }

    if !hard_failures.is_empty() {
        return PillarEvaluation {
            pillar: PillarName::ErrorPredictability,
            verdict: Verdict::Fail,
            summary: format!(
                "{} edge-case failure(s) (5xx crash or sensitive leak)",
                hard_failures.len()
            ),
            findings: hard_failures,
        };
    }

    PillarEvaluation {
        pillar: PillarName::ErrorPredictability,
        verdict: Verdict::Pass,
        summary:
            "All edge-case inputs handled predictably without 5xx crashes or stack-trace leaks"
                .to_string(),
        findings: vec![],
    }
}
