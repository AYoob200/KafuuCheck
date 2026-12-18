//! Canonical domain models serialized across KafuuCheck subsystems and RPCs.

pub mod contract;
pub mod dataflow;
pub mod dto;
pub mod endpoint;
pub mod execution;
pub mod graph;
pub mod scorecard;
pub mod share;

pub use contract::{
    ContractIssue, ContractIssueKind, ContractSource, DiffResult, ExpectedContract,
};
pub use dataflow::{
    ArgFlowBinding, DataFlowGraph, DataFlowOrigin, FailurePinpoint, FlowStepStatus, LiveFlowStep,
    LiveFlowTrace, NodeDataFlow, RuntimeSpan, TimingSource, TraceMode,
};
pub use dto::{DtoField, DtoKind, DtoSchema, FieldConstraint};
pub use endpoint::{
    EndpointMeta, EndpointParameter, GuardInfo, GuardKind, HttpMethod, ParamLocation,
    RequestBodyMeta,
};
pub use execution::{
    AuthPreset, BodyPayload, EndpointSpec, HttpExecutionResult, InteractiveRequest, RequestEcho,
    SourceLine, SourceSnippet,
};
pub use graph::{
    CallEdge, DispatchKind, EdgeConfidence, FunctionMap, FunctionNode, MapConfidenceSummary,
    NodeRole, ParamInfo,
};
pub use scorecard::{
    ArchViolation, EdgeCaseProbeOutcome, PillarEvaluation, PillarName, ProbeMetrics,
    ReadinessScorecard, Verdict,
};
pub use share::{ShareProtocol, ShareStartOptions, ShareTarget, TunnelStatus};
