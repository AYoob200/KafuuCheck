use kafuu_core::config::KafuuConfig;
use kafuu_core::indexer::symbol_table::SymbolTable;
use kafuu_core::model::{DispatchKind, EdgeConfidence, NodeRole};
use kafuu_core::parser::ParserRegistry;
use pretty_assertions::assert_eq;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

#[test]
fn resolves_aspnet_sample_mediatr_interface_and_2hop_chains() {
    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("aspnet_sample");

    let registry = ParserRegistry::with_defaults().unwrap();
    let files = registry.parse_workspace(&fixture_root, "auto").unwrap();
    let table = SymbolTable::build(files, &KafuuConfig::default()).unwrap();

    // 1. OrdersController::GetById -> FrameworkBus -> GetOrderQueryHandler::Handle
    let get_ep = table
        .endpoints
        .iter()
        .find(|e| e.endpoint_id == "GET:/api/orders/{}")
        .expect("GET:/api/orders/{} missing");
    let get_calls = table.resolve_calls_for_node(&get_ep.entry_node_id);
    let bus_call = get_calls
        .iter()
        .find(|c| c.dispatch_kind == DispatchKind::FrameworkBus)
        .expect("expected FrameworkBus dispatch");
    assert_eq!(bus_call.confidence, EdgeConfidence::Exact);
    assert_eq!(bus_call.target_node.name, "Handle");
    assert_eq!(
        bus_call.target_node.owner_type.as_deref(),
        Some("GetOrderQueryHandler")
    );

    // GetOrderQueryHandler::Handle -> Interface (Exact) -> OrderRepository::FindByIdAsync
    let handler_calls = table.resolve_calls_for_node(&bus_call.target_node.id);
    let repo_call = handler_calls
        .iter()
        .find(|c| c.target_node.name == "FindByIdAsync")
        .expect("expected FindByIdAsync call");
    assert_eq!(repo_call.dispatch_kind, DispatchKind::Interface);
    assert_eq!(repo_call.confidence, EdgeConfidence::Exact);
    assert_eq!(
        repo_call.target_node.owner_type.as_deref(),
        Some("OrderRepository")
    );

    // OrderRepository::FindByIdAsync -> ExternalBoundary (_db.Orders.FirstOrDefaultAsync)
    let repo_calls = table.resolve_calls_for_node(&repo_call.target_node.id);
    let ext_call = repo_calls
        .iter()
        .find(|c| c.target_node.name == "FirstOrDefaultAsync")
        .expect("expected FirstOrDefaultAsync external call");
    assert_eq!(ext_call.dispatch_kind, DispatchKind::ExternalBoundary);
    assert!(!ext_call.target_node.is_user_code);

    // 2. OrdersController::Create -> OrderService::CreateOrderAsync -> 2-hop _uow.Orders.AddAsync
    let post_ep = table
        .endpoints
        .iter()
        .find(|e| e.endpoint_id == "POST:/api/orders")
        .expect("POST:/api/orders missing");
    let post_calls = table.resolve_calls_for_node(&post_ep.entry_node_id);
    let svc_call = post_calls
        .iter()
        .find(|c| c.target_node.name == "CreateOrderAsync")
        .expect("expected CreateOrderAsync call");
    assert_eq!(svc_call.dispatch_kind, DispatchKind::Interface);
    assert_eq!(svc_call.confidence, EdgeConfidence::Exact);

    let svc_calls = table.resolve_calls_for_node(&svc_call.target_node.id);
    let uow_call = svc_calls
        .iter()
        .find(|c| c.target_node.name == "AddAsync")
        .expect("expected 2-hop _uow.Orders.AddAsync call");
    assert_eq!(uow_call.dispatch_kind, DispatchKind::Interface);
    assert_eq!(
        uow_call.target_node.owner_type.as_deref(),
        Some("OrderRepository")
    );
}

#[test]
fn resolves_nestjs_sample_cqrs_and_external_prisma_leaf() {
    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("nestjs_sample");

    let registry = ParserRegistry::with_defaults().unwrap();
    let files = registry.parse_workspace(&fixture_root, "auto").unwrap();
    let table = SymbolTable::build(files, &KafuuConfig::default()).unwrap();

    let get_ep = table
        .endpoints
        .iter()
        .find(|e| e.endpoint_id == "GET:/api/orders/{}")
        .expect("GET:/api/orders/{} missing");

    let calls = table.resolve_calls_for_node(&get_ep.entry_node_id);
    let bus_call = calls
        .iter()
        .find(|c| c.dispatch_kind == DispatchKind::FrameworkBus)
        .expect("expected NestJS CQRS FrameworkBus dispatch");
    assert_eq!(bus_call.confidence, EdgeConfidence::Exact);
    assert_eq!(bus_call.target_node.name, "execute");

    let handler_calls = table.resolve_calls_for_node(&bus_call.target_node.id);
    let repo_call = handler_calls
        .iter()
        .find(|c| c.target_node.name == "findById")
        .expect("expected OrdersRepository.findById call");
    assert_eq!(repo_call.dispatch_kind, DispatchKind::Direct);
    assert_eq!(repo_call.confidence, EdgeConfidence::Exact);

    let repo_calls = table.resolve_calls_for_node(&repo_call.target_node.id);
    let prisma_call = repo_calls
        .iter()
        .find(|c| c.target_node.name == "findUnique")
        .expect("expected Prisma findUnique external leaf");
    assert_eq!(prisma_call.dispatch_kind, DispatchKind::ExternalBoundary);
    assert!(!prisma_call.target_node.is_user_code);
}

#[test]
fn resolves_multi_impl_interface_and_same_arity_overload_ambiguity() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("Payments.cs"),
        r#"
public interface IPaymentGateway
{
    void ChargeAsync(decimal amount);
}

public class StripeGateway : IPaymentGateway
{
    public void ChargeAsync(decimal amount) {}
}

public class PayPalGateway : IPaymentGateway
{
    public void ChargeAsync(decimal amount) {}
}

public class CheckoutService
{
    private readonly IPaymentGateway _gateway;
    public CheckoutService(IPaymentGateway gateway) { _gateway = gateway; }
    public void Pay(decimal amount) { _gateway.ChargeAsync(amount); }
    public void Lookup(int id) {}
    public void Lookup(Guid id) {}
    public void RunDynamic(dynamic x) { Lookup(x); }
}
"#,
    )
    .unwrap();

    let registry = ParserRegistry::with_defaults().unwrap();
    let files = registry.parse_workspace(dir.path(), "auto").unwrap();
    let table = SymbolTable::build(files, &KafuuConfig::default()).unwrap();

    let iface_node = table
        .nodes
        .values()
        .find(|n| n.owner_type.as_deref() == Some("IPaymentGateway") && n.name == "ChargeAsync")
        .unwrap();
    assert_eq!(iface_node.resolved_implementations.len(), 2);

    let pay_node = table
        .nodes
        .values()
        .find(|n| n.owner_type.as_deref() == Some("CheckoutService") && n.name == "Pay")
        .unwrap();
    let pay_calls = table.resolve_calls_for_node(&pay_node.id);
    assert_eq!(pay_calls.len(), 2);
    assert!(pay_calls
        .iter()
        .all(|c| c.dispatch_kind == DispatchKind::Interface
            && c.confidence == EdgeConfidence::Candidates));

    let dyn_node = table
        .nodes
        .values()
        .find(|n| n.owner_type.as_deref() == Some("CheckoutService") && n.name == "RunDynamic")
        .unwrap();
    let dyn_calls = table.resolve_calls_for_node(&dyn_node.id);
    assert_eq!(dyn_calls.len(), 2);
    assert!(dyn_calls
        .iter()
        .all(|c| c.confidence == EdgeConfidence::Candidates));
}

#[test]
fn external_chaining_never_falls_back_to_unrelated_workspace_methods() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("ExternalTest.cs"),
        r#"
public class UsersService
{
    public void FirstOrDefaultAsync(string id) {}
}

public class AccountRepo
{
    private readonly ExternalDbContext _db;
    public AccountRepo(ExternalDbContext db) { _db = db; }
    public void Load(string id) { _db.Users.FirstOrDefaultAsync(id); }
}
"#,
    )
    .unwrap();

    let registry = ParserRegistry::with_defaults().unwrap();
    let files = registry.parse_workspace(dir.path(), "auto").unwrap();
    let table = SymbolTable::build(files, &KafuuConfig::default()).unwrap();

    let load_node = table
        .nodes
        .values()
        .find(|n| n.owner_type.as_deref() == Some("AccountRepo") && n.name == "Load")
        .unwrap();
    let calls = table.resolve_calls_for_node(&load_node.id);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].dispatch_kind, DispatchKind::ExternalBoundary);
    assert!(!calls[0].target_node.is_user_code);
    assert_eq!(
        calls[0].target_node.owner_type.as_deref(),
        Some("ExternalDbContext.Users")
    );
}

#[test]
fn config_role_overrides_apply_glob_patterns() {
    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("aspnet_sample");

    let registry = ParserRegistry::with_defaults().unwrap();
    let files = registry.parse_workspace(&fixture_root, "auto").unwrap();

    let mut cfg = KafuuConfig::default();
    cfg.architecture
        .role_overrides
        .insert("Services/**".to_string(), NodeRole::Handler);

    let table = SymbolTable::build(files, &cfg).unwrap();
    let svc_node = table
        .nodes
        .values()
        .find(|n| n.owner_type.as_deref() == Some("OrderService") && n.name == "CreateOrderAsync")
        .unwrap();
    assert_eq!(svc_node.role, NodeRole::Handler);
}
