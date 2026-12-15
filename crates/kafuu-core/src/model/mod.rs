//! Canonical domain models serialized across KafuuCheck subsystems and RPCs.

pub mod contract;
pub mod endpoint;
pub mod graph;
pub mod scorecard;

pub use contract::{
    ContractIssue, ContractIssueKind, ContractSource, DiffResult, ExpectedContract,
};
pub use endpoint::{EndpointMeta, GuardInfo, GuardKind, HttpMethod};
pub use graph::{
    CallEdge, DispatchKind, EdgeConfidence, FunctionMap, FunctionNode, MapConfidenceSummary,
    NodeRole, ParamInfo,
};
pub use scorecard::{
    ArchViolation, EdgeCaseProbeOutcome, PillarEvaluation, PillarName, ProbeMetrics,
    ReadinessScorecard, Verdict,
};
