use kafuu_core::config::{ThresholdsConfig, UndocumentedFieldPolicy};
use kafuu_core::evaluator::diff::evaluate_contract_diff;
use kafuu_core::evaluator::rules::compute_readiness_scorecard;
use kafuu_core::model::{
    ContractSource, EdgeCaseProbeOutcome, ExpectedContract, PillarName, ProbeMetrics, Verdict,
};
use kafuu_core::WorkspaceEngine;
use pretty_assertions::assert_eq;
use serde_json::json;
use std::fs;
use tempfile::TempDir;

fn sample_probe(
    median_latency_ms: f64,
    payload_bytes: usize,
    encoding: Option<&str>,
) -> ProbeMetrics {
    ProbeMetrics {
        status_code: 200,
        warmup_runs: 1,
        sample_runs: 5,
        sample_latencies_ms: vec![median_latency_ms],
        median_latency_ms,
        payload_bytes,
        content_encoding: encoding.map(str::to_string),
        actual_body: json!({ "id": "ord_1" }),
    }
}

fn sample_contract() -> ExpectedContract {
    ExpectedContract {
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
    }
}

#[test]
fn all_green_endpoint_evaluates_to_pass_with_skipped_fuzz() {
    let contract = sample_contract();
    let probe = sample_probe(25.0, 2048, None);
    let diff = evaluate_contract_diff(
        200,
        &probe.actual_body,
        Some(&contract),
        UndocumentedFieldPolicy::Warn,
    )
    .unwrap();

    let scorecard = compute_readiness_scorecard(
        "GET:/api/orders/{}",
        &probe,
        &diff,
        vec![],
        Some("edge-case fuzzing disabled"),
        &ThresholdsConfig::default(),
    );

    assert_eq!(scorecard.overall_verdict, Verdict::Pass);
    assert_eq!(scorecard.pillars.len(), 4);
    assert_eq!(scorecard.pillars[0].pillar, PillarName::ContractAccuracy);
    assert_eq!(scorecard.pillars[0].verdict, Verdict::Pass);
    assert_eq!(scorecard.pillars[1].verdict, Verdict::Pass);
    assert_eq!(scorecard.pillars[2].verdict, Verdict::Pass);
    assert_eq!(scorecard.pillars[3].verdict, Verdict::Skipped);
}

#[test]
fn undocumented_field_policy_matrix() {
    let contract = sample_contract();
    let mut probe = sample_probe(25.0, 512, None);
    probe.actual_body = json!({ "id": "ord_1", "internalDebugId": 99 });

    for (policy, expected) in [
        (UndocumentedFieldPolicy::Ignore, Verdict::Pass),
        (UndocumentedFieldPolicy::Warn, Verdict::Warning),
        (UndocumentedFieldPolicy::Fail, Verdict::Fail),
    ] {
        let diff =
            evaluate_contract_diff(200, &probe.actual_body, Some(&contract), policy).unwrap();
        let thresholds = ThresholdsConfig {
            undocumented_fields: policy,
            ..Default::default()
        };

        let scorecard = compute_readiness_scorecard(
            "GET:/api/orders/{}",
            &probe,
            &diff,
            vec![],
            Some("disabled"),
            &thresholds,
        );
        assert_eq!(scorecard.overall_verdict, expected);
    }
}

#[test]
fn latency_and_payload_boundary_matrix() {
    let contract = sample_contract();
    let thresholds = ThresholdsConfig::default(); // pass=200ms, warn=500ms, max_payload=256KB
    let diff = evaluate_contract_diff(
        200,
        &json!({ "id": "ord_1" }),
        Some(&contract),
        UndocumentedFieldPolicy::Warn,
    )
    .unwrap();

    // Latency boundaries
    assert_eq!(
        compute_readiness_scorecard(
            "x",
            &sample_probe(200.0, 1024, None),
            &diff,
            vec![],
            None,
            &thresholds
        )
        .pillars[1]
            .verdict,
        Verdict::Pass
    );
    assert_eq!(
        compute_readiness_scorecard(
            "x",
            &sample_probe(201.0, 1024, None),
            &diff,
            vec![],
            None,
            &thresholds
        )
        .pillars[1]
            .verdict,
        Verdict::Warning
    );
    assert_eq!(
        compute_readiness_scorecard(
            "x",
            &sample_probe(501.0, 1024, None),
            &diff,
            vec![],
            None,
            &thresholds
        )
        .pillars[1]
            .verdict,
        Verdict::Fail
    );

    // Payload boundaries
    let over_64k_uncompressed = sample_probe(20.0, 70 * 1024, None);
    assert_eq!(
        compute_readiness_scorecard(
            "x",
            &over_64k_uncompressed,
            &diff,
            vec![],
            None,
            &thresholds
        )
        .pillars[2]
            .verdict,
        Verdict::Warning
    );

    let over_75_pct = sample_probe(20.0, 200 * 1024, Some("gzip"));
    assert_eq!(
        compute_readiness_scorecard("x", &over_75_pct, &diff, vec![], None, &thresholds).pillars[2]
            .verdict,
        Verdict::Warning
    );

    let over_max = sample_probe(20.0, 300 * 1024, Some("gzip"));
    assert_eq!(
        compute_readiness_scorecard("x", &over_max, &diff, vec![], None, &thresholds).pillars[2]
            .verdict,
        Verdict::Fail
    );
}

#[test]
fn error_predictability_failure_matrix() {
    let contract = sample_contract();
    let thresholds = ThresholdsConfig::default();
    let probe = sample_probe(20.0, 512, None);
    let diff = evaluate_contract_diff(
        200,
        &probe.actual_body,
        Some(&contract),
        UndocumentedFieldPolicy::Warn,
    )
    .unwrap();

    // 500 -> Fail
    let s500 = compute_readiness_scorecard(
        "x",
        &probe,
        &diff,
        vec![EdgeCaseProbeOutcome {
            case_name: "invalid".to_string(),
            target_location: "path".to_string(),
            status_code: Some(500),
            leaked_sensitive_error: false,
            error_detail: None,
        }],
        None,
        &thresholds,
    );
    assert_eq!(s500.pillars[3].verdict, Verdict::Fail);

    // 400 with stack leak -> Fail
    let s_leak = compute_readiness_scorecard(
        "x",
        &probe,
        &diff,
        vec![EdgeCaseProbeOutcome {
            case_name: "invalid".to_string(),
            target_location: "query".to_string(),
            status_code: Some(400),
            leaked_sensitive_error: true,
            error_detail: Some("stack trace".to_string()),
        }],
        None,
        &thresholds,
    );
    assert_eq!(s_leak.pillars[3].verdict, Verdict::Fail);

    // Clean 400/422 -> Pass
    let s_clean = compute_readiness_scorecard(
        "x",
        &probe,
        &diff,
        vec![EdgeCaseProbeOutcome {
            case_name: "invalid".to_string(),
            target_location: "query".to_string(),
            status_code: Some(400),
            leaked_sensitive_error: false,
            error_detail: None,
        }],
        None,
        &thresholds,
    );
    assert_eq!(s_clean.pillars[3].verdict, Verdict::Pass);
}

#[test]
fn static_confidence_and_arch_violations_are_decoupled_from_readiness_scorecard() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("kafuu.toml"),
        r#"
[architecture.rules]
enabled = true
forbid_calls = [
    { from = "entry", to = "dataAccess" }
]
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("BadArchController.cs"),
        r#"
using Microsoft.AspNetCore.Mvc;
public class OrderRepository
{
    private readonly AppDbContext _db;
    public OrderRepository(AppDbContext db) { _db = db; }
    public void Fetch() {}
}
[ApiController]
[Route("api/orders")]
public class OrdersController : ControllerBase
{
    private readonly OrderRepository _repo;
    public OrdersController(OrderRepository repo) { _repo = repo; }
    [HttpGet("{id}")]
    public void Get(dynamic x) { _repo.Fetch(); UnknownCall(x); }
}
"#,
    )
    .unwrap();

    let (engine, _) = WorkspaceEngine::index(dir.path().to_path_buf(), None).unwrap();
    let violations = engine.lint_architecture().unwrap();
    assert!(!violations.is_empty());

    let map = engine.build_function_map("GET:/api/orders/{}").unwrap();
    assert!(map.map_confidence.dynamic_fallback_edges > 0);

    // Even with active ArchViolation and DynamicFallback edges, healthy runtime telemetry yields Pass
    let contract = sample_contract();
    let probe = sample_probe(20.0, 512, None);
    let diff = evaluate_contract_diff(
        200,
        &probe.actual_body,
        Some(&contract),
        UndocumentedFieldPolicy::Warn,
    )
    .unwrap();
    let scorecard = compute_readiness_scorecard(
        "GET:/api/orders/{}",
        &probe,
        &diff,
        vec![],
        Some("disabled"),
        &engine.config().thresholds,
    );
    assert_eq!(scorecard.overall_verdict, Verdict::Pass);
}
