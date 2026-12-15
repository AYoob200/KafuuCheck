//! Readiness scorecard, runtime probe metrics, edge-case outcomes, and arch violations.

use crate::model::contract::DiffResult;
use crate::model::graph::NodeRole;
use serde::{Deserialize, Serialize};

/// Deterministic evaluation verdict for a pillar or overall endpoint readiness.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    /// All checks for this pillar passed within configured thresholds.
    Pass,
    /// Non-blocking warning (e.g., undocumented extra fields, uncompressed payload, latency warning).
    Warning,
    /// Blocking failure (e.g., schema mismatch, 5xx status, stack-trace leak).
    Fail,
    /// Evaluation was skipped (e.g., missing contract or fuzzing disabled).
    Skipped,
}

impl Verdict {
    /// Combines multiple verdicts using strict precedence:
    /// `Fail > Warning > Pass > Skipped`.
    pub fn combine(verdicts: impl IntoIterator<Item = Verdict>) -> Verdict {
        let mut has_warning = false;
        let mut has_pass = false;

        for verdict in verdicts {
            match verdict {
                Self::Fail => return Self::Fail,
                Self::Warning => has_warning = true,
                Self::Pass => has_pass = true,
                Self::Skipped => {}
            }
        }

        if has_warning {
            Self::Warning
        } else if has_pass {
            Self::Pass
        } else {
            Self::Skipped
        }
    }
}

/// The four runtime readiness pillars evaluated by KafuuCheck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PillarName {
    /// Pillar 1: Response status and schema conformance against OpenAPI or snapshot.
    ContractAccuracy,
    /// Pillar 2: Warmed median response latency against configured thresholds.
    LatencyThreshold,
    /// Pillar 3: Response payload byte size and compression checks.
    PayloadEfficiency,
    /// Pillar 4: Safe error handling and absence of leaked stack traces/SQL errors.
    ErrorPredictability,
}

/// Evaluation result for a single readiness pillar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PillarEvaluation {
    /// Which pillar was evaluated.
    pub pillar: PillarName,
    /// Verdict for this pillar.
    pub verdict: Verdict,
    /// Concise 1-line summary of the pillar result.
    pub summary: String,
    /// Detailed findings or threshold comparisons.
    pub findings: Vec<String>,
}

/// Measured runtime HTTP metrics from warmed multi-sample endpoint probing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeMetrics {
    /// Observed HTTP status code on the primary sample.
    pub status_code: u16,
    /// Number of warmup requests discarded prior to timing.
    pub warmup_runs: usize,
    /// Number of timed sample requests executed.
    pub sample_runs: usize,
    /// Individual sample latencies in milliseconds.
    pub sample_latencies_ms: Vec<f64>,
    /// Computed median latency across `sample_latencies_ms`.
    pub median_latency_ms: f64,
    /// Raw response body size in bytes.
    pub payload_bytes: usize,
    /// `Content-Encoding` header value if present (e.g., `"gzip"`).
    pub content_encoding: Option<String>,
    /// Parsed JSON response body (or string/null fallback).
    pub actual_body: serde_json::Value,
}

/// Outcome of a single safe, opt-in edge-case fuzz probe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EdgeCaseProbeOutcome {
    /// Identifier of the fuzz case (e.g., `"null_required_field"`).
    pub case_name: String,
    /// Location mutated (`"path"`, `"query"`, or `"body"`).
    pub target_location: String,
    /// HTTP status code returned, if a response was received.
    pub status_code: Option<u16>,
    /// `true` if the response body leaked stack traces, SQL errors, or internal exception details.
    pub leaked_sensitive_error: bool,
    /// Optional diagnostic detail or matched leak pattern.
    pub error_detail: Option<String>,
}

/// Static architecture boundary violation detected by `arch_lint` (opt-in, decoupled from runtime scorecard).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchViolation {
    /// Endpoint ID whose call graph contains the violation.
    pub endpoint_id: String,
    /// Caller `FunctionNode::id`.
    pub from_node_id: String,
    /// Architectural role of the caller node.
    pub from_role: NodeRole,
    /// Callee `FunctionNode::id`.
    pub to_node_id: String,
    /// Architectural role of the callee node.
    pub to_role: NodeRole,
    /// Workspace-relative forward-slash path to the caller file.
    pub file_path: String,
    /// 1-based line number of the violating call site.
    pub line: usize,
    /// Human-readable description of the violated rule.
    pub message: String,
}

/// Complete 4-pillar readiness evaluation scorecard for an endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadinessScorecard {
    /// Evaluated endpoint ID.
    pub endpoint_id: String,
    /// Combined verdict across all 4 pillars.
    pub overall_verdict: Verdict,
    /// Runtime HTTP probe metrics (if probed).
    pub probe_metrics: Option<ProbeMetrics>,
    /// Structural contract diff result (if a contract was evaluated).
    pub contract_diff: Option<DiffResult>,
    /// Edge-case fuzzer outcomes (empty when fuzzing is disabled or excluded).
    pub edge_case_outcomes: Vec<EdgeCaseProbeOutcome>,
    /// Per-pillar evaluation breakdown.
    pub pillars: Vec<PillarEvaluation>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::contract::ContractSource;
    use pretty_assertions::assert_eq;
    use serde_json::json;

    #[test]
    fn verdict_combine_precedence() {
        assert_eq!(
            Verdict::combine([
                Verdict::Skipped,
                Verdict::Pass,
                Verdict::Warning,
                Verdict::Fail
            ]),
            Verdict::Fail
        );
        assert_eq!(
            Verdict::combine([Verdict::Skipped, Verdict::Pass, Verdict::Warning]),
            Verdict::Warning
        );
        assert_eq!(
            Verdict::combine([Verdict::Skipped, Verdict::Pass]),
            Verdict::Pass
        );
        assert_eq!(
            Verdict::combine([Verdict::Skipped, Verdict::Skipped]),
            Verdict::Skipped
        );
        assert_eq!(Verdict::combine(std::iter::empty()), Verdict::Skipped);
    }

    #[test]
    fn readiness_scorecard_json_round_trip() {
        let scorecard = ReadinessScorecard {
            endpoint_id: "GET:/api/orders/{}".to_string(),
            overall_verdict: Verdict::Pass,
            probe_metrics: Some(ProbeMetrics {
                status_code: 200,
                warmup_runs: 1,
                sample_runs: 3,
                sample_latencies_ms: vec![12.0, 14.5, 13.0],
                median_latency_ms: 13.0,
                payload_bytes: 256,
                content_encoding: Some("gzip".to_string()),
                actual_body: json!({"id": "ord_1"}),
            }),
            contract_diff: Some(DiffResult {
                contract_source: ContractSource::None,
                issues: vec![],
                undocumented_fields_count: 0,
                hard_mismatch_count: 0,
            }),
            edge_case_outcomes: vec![EdgeCaseProbeOutcome {
                case_name: "malformed_json".to_string(),
                target_location: "body".to_string(),
                status_code: Some(400),
                leaked_sensitive_error: false,
                error_detail: None,
            }],
            pillars: vec![PillarEvaluation {
                pillar: PillarName::ContractAccuracy,
                verdict: Verdict::Pass,
                summary: "Valid schema".to_string(),
                findings: vec![],
            }],
        };

        let val = serde_json::to_value(&scorecard).unwrap();
        assert_eq!(val["endpointId"], "GET:/api/orders/{}");
        assert_eq!(val["overallVerdict"], "pass");
        assert!(val["probeMetrics"].is_object());
        assert!(val["contractDiff"].is_object());
        assert!(val["edgeCaseOutcomes"].is_array());

        let decoded: ReadinessScorecard = serde_json::from_value(val).unwrap();
        assert_eq!(decoded, scorecard);
    }
}
