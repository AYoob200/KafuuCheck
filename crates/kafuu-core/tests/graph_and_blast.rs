use kafuu_core::model::NodeRole;
use kafuu_core::WorkspaceEngine;
use pretty_assertions::assert_eq;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

#[test]
fn distinguishes_dag_diamonds_from_recursive_cycles() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("DiamondCycleController.cs"),
        r#"
using Microsoft.AspNetCore.Mvc;

public class SharedRepo
{
    public void Save() {}
}

public class ServiceA
{
    private readonly SharedRepo _repo;
    public ServiceA(SharedRepo repo) { _repo = repo; }
    public void RunA() { _repo.Save(); }
}

public class ServiceB
{
    private readonly SharedRepo _repo;
    public ServiceB(SharedRepo repo) { _repo = repo; }
    public void RunB() { _repo.Save(); }
}

public class CycleHelper
{
    public void SelfRec(int n)
    {
        if (n > 0) SelfRec(n - 1);
    }

    public void Ping(int n) { Pong(n); }
    public void Pong(int n) { if (n > 0) Ping(n - 1); }
}

[ApiController]
[Route("api/test")]
public class TestController : ControllerBase
{
    private readonly ServiceA _a;
    private readonly ServiceB _b;
    private readonly CycleHelper _c;

    public TestController(ServiceA a, ServiceB b, CycleHelper c)
    {
        _a = a;
        _b = b;
        _c = c;
    }

    [HttpGet("run")]
    public void Run()
    {
        _a.RunA();
        _b.RunB();
        _c.SelfRec(3);
        _c.Ping(2);
    }
}
"#,
    )
    .unwrap();

    let (engine, summary) = WorkspaceEngine::index(dir.path().to_path_buf(), None).unwrap();
    assert_eq!(summary.endpoints_found, 1);

    let map = engine.build_function_map("GET:/api/test/run").unwrap();

    // Diamond edges to SharedRepo::Save must NOT be marked as cycles
    let save_edges: Vec<_> = map
        .edges
        .iter()
        .filter(|e| e.to.ends_with("::SharedRepo::Save()"))
        .collect();
    assert_eq!(save_edges.len(), 2);
    assert!(save_edges.iter().all(|e| !e.is_cycle));

    // Self recursion & mutual recursion back-edges MUST be marked as cycles
    let cycle_edges: Vec<_> = map.edges.iter().filter(|e| e.is_cycle).collect();
    assert_eq!(cycle_edges.len(), 2);
    assert!(cycle_edges
        .iter()
        .any(|e| e.from.ends_with("::SelfRec(int)") && e.to.ends_with("::SelfRec(int)")));
    assert!(cycle_edges
        .iter()
        .any(|e| e.from.ends_with("::Pong(int)") && e.to.ends_with("::Ping(int)")));
}

#[test]
fn reverse_blast_radius_on_aspnet_and_nestjs_samples() {
    let aspnet_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("aspnet_sample");
    let (aspnet_engine, _) = WorkspaceEngine::index(aspnet_root, None).unwrap();

    let repo_affected = aspnet_engine.affected_endpoints("Data/OrderRepository.cs", 42);
    let repo_ids: Vec<&str> = repo_affected
        .iter()
        .map(|e| e.endpoint_id.as_str())
        .collect();
    assert_eq!(repo_ids, vec!["GET:/api/orders/{}"]);

    let health_affected = aspnet_engine.affected_endpoints("Endpoints/HealthEndpoints.cs", 12);
    let health_ids: Vec<&str> = health_affected
        .iter()
        .map(|e| e.endpoint_id.as_str())
        .collect();
    assert_eq!(health_ids, vec!["GET:/api/health/live"]);

    let nest_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("nestjs_sample");
    let (nest_engine, _) = WorkspaceEngine::index(nest_root, None).unwrap();
    let nest_affected = nest_engine.affected_endpoints("src/orders/orders.repository.ts", 8);
    let nest_ids: Vec<&str> = nest_affected
        .iter()
        .map(|e| e.endpoint_id.as_str())
        .collect();
    assert_eq!(nest_ids, vec!["GET:/api/orders/{}"]);
}

#[test]
fn arch_lint_respects_enabled_flag_and_flags_forbidden_calls() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("DirectDbController.cs"),
        r#"
using Microsoft.AspNetCore.Mvc;

public class OrderRepository
{
    private readonly AppDbContext _db;
    public OrderRepository(AppDbContext db) { _db = db; }
    public void Fetch() {}
}

[ApiController]
[Route("api/direct")]
public class DirectController : ControllerBase
{
    private readonly OrderRepository _repo;
    public DirectController(OrderRepository repo) { _repo = repo; }

    [HttpGet]
    public void Get()
    {
        _repo.Fetch();
    }
}
"#,
    )
    .unwrap();

    // Disabled by default -> returns empty
    let (disabled_engine, _) = WorkspaceEngine::index(dir.path().to_path_buf(), None).unwrap();
    assert!(disabled_engine.lint_architecture().unwrap().is_empty());

    // Enabled via kafuu.toml -> flags entry -> dataAccess violation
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

    let (enabled_engine, _) = WorkspaceEngine::index(dir.path().to_path_buf(), None).unwrap();
    let violations = enabled_engine.lint_architecture().unwrap();
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].endpoint_id, "GET:/api/direct");
    assert_eq!(violations[0].from_role, NodeRole::Entry);
    assert_eq!(violations[0].to_role, NodeRole::DataAccess);
    assert_eq!(violations[0].file_path, "DirectDbController.cs");
    assert_eq!(violations[0].line, 21);
}

#[test]
fn cross_function_dataflow_traces_http_params_body_cqrs_and_returns() {
    use kafuu_core::config::KafuuConfig;
    use kafuu_core::indexer::graph_builder::WorkspaceGraph;
    use kafuu_core::indexer::symbol_table::SymbolTable;
    use kafuu_core::model::DataFlowOrigin;
    use kafuu_core::parser::ParserRegistry;
    use std::path::PathBuf;

    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("aspnet_sample");

    let registry = ParserRegistry::with_defaults().expect("parser registry");
    let files = registry
        .parse_workspace(&fixture_root, "auto")
        .expect("parse aspnet_sample");
    let table = SymbolTable::build(files, &KafuuConfig::default()).expect("symbol table");
    let graph = WorkspaceGraph::build(&table);

    let get_ep = table
        .endpoints
        .iter()
        .find(|e| e.endpoint_id == "GET:/api/orders/{}")
        .expect("GET:/api/orders/{}");
    let get_map = graph
        .extract_function_map_with_dataflow(get_ep, &table)
        .expect("get map");
    assert!(get_map.data_flow.entry_bindings.iter().any(
        |(p, o)| p == "id" && matches!(o, DataFlowOrigin::HttpPath { param } if param == "id")
    ));
    assert!(get_map.data_flow.edge_bindings.iter().any(|eb| eb
        .root_origins
        .iter()
        .any(|o| matches!(o, DataFlowOrigin::ConstructedDto { dto_name, .. } if dto_name == "GetOrderQuery"))));
    assert!(!get_map.data_flow.response_origins.is_empty());

    let post_ep = table
        .endpoints
        .iter()
        .find(|e| e.endpoint_id == "POST:/api/orders")
        .expect("POST:/api/orders");
    let post_map = graph
        .extract_function_map_with_dataflow(post_ep, &table)
        .expect("post map");
    assert!(post_map
        .data_flow
        .entry_bindings
        .iter()
        .any(|(p, o)| p == "dto" && matches!(o, DataFlowOrigin::HttpBody { field_path: None })));
    assert!(post_map
        .data_flow
        .edge_bindings
        .iter()
        .any(|eb| eb.root_origins.iter().any(
            |o| matches!(o, DataFlowOrigin::HttpBody { field_path: Some(fp) } if fp == "Number")
        )));
    assert!(!post_map.data_flow.response_origins.is_empty());
}
