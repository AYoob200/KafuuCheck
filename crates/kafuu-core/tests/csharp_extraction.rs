use kafuu_core::indexer::route_norm::normalize_route;
use kafuu_core::model::{EndpointMeta, GuardKind, NodeRole};
use kafuu_core::parser::ParserRegistry;
use pretty_assertions::assert_eq;
use std::path::PathBuf;

#[test]
fn extracts_aspnet_sample_controllers_minimal_apis_mediatr_and_roles() {
    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("aspnet_sample");

    let registry = ParserRegistry::with_defaults().expect("default parser registry should build");
    let files = registry
        .parse_workspace(&fixture_root, "auto")
        .expect("aspnet_sample should parse cleanly");

    assert_eq!(files.len(), 5);

    let mut endpoint_ids = Vec::new();
    let mut found_authorize = false;
    let mut found_get_order_dispatch = false;
    let mut found_get_order_handler = false;
    let mut found_repo_data_access = false;
    let mut found_optional_ct = false;

    for file in &files {
        for raw in &file.raw_endpoints {
            let norm = normalize_route(
                raw.controller_prefix.as_deref(),
                raw.method_route.as_deref(),
                raw.controller_name.as_deref(),
                raw.action_name.as_deref(),
            );
            let id = EndpointMeta::build_endpoint_id(raw.http_method, &norm.canonical_route);
            endpoint_ids.push(id.clone());

            if id == "GET:/api/orders/{}" {
                found_authorize = raw
                    .guards_and_middlewares
                    .iter()
                    .any(|g| g.name == "Authorize" && g.kind == GuardKind::Auth);
            }
        }

        for dispatch in &file.bus_dispatches {
            if dispatch.message_type_name == "GetOrderQuery" {
                found_get_order_dispatch = true;
            }
        }

        if let Some(handlers) = file.bus_handlers.get("GetOrderQuery") {
            for handler_id in handlers {
                if let Some(m) = file.methods.iter().find(|m| &m.node_id == handler_id) {
                    assert_eq!(m.inferred_role, NodeRole::Handler);
                    found_get_order_handler = true;
                }
            }
        }

        for method in &file.methods {
            if method.owner_type.as_deref() == Some("OrderRepository")
                && method.name == "FindByIdAsync"
            {
                assert_eq!(method.inferred_role, NodeRole::DataAccess);
                found_repo_data_access = true;
            }
            if method.owner_type.as_deref() == Some("OrderService")
                && method.name == "CreateOrderAsync"
            {
                let (min_arity, max_arity) =
                    kafuu_core::model::FunctionNode::compute_arity_bounds(&method.inputs);
                assert_eq!(min_arity, 1);
                assert_eq!(max_arity, Some(2));
                assert!(method.inputs[1].is_optional);
                found_optional_ct = true;
            }
        }
    }

    endpoint_ids.sort();
    assert_eq!(
        endpoint_ids,
        vec![
            "GET:/api/health/live",
            "GET:/api/orders/{}",
            "POST:/api/orders",
        ]
    );
    assert!(
        found_authorize,
        "expected [Authorize] guard on OrdersController"
    );
    assert!(
        found_get_order_dispatch,
        "expected MediatR GetOrderQuery dispatch"
    );
    assert!(
        found_get_order_handler,
        "expected GetOrderQueryHandler::Handle registered"
    );
    assert!(
        found_repo_data_access,
        "expected OrderRepository methods to have NodeRole::DataAccess"
    );
    assert!(
        found_optional_ct,
        "expected optional CancellationToken ct = default parameter"
    );
}

#[test]
fn extracts_v2_swagger_params_dtos_enums_and_dataflow_ast() {
    use kafuu_core::model::{FieldConstraint, ParamLocation};
    use kafuu_core::parser::TypeKind;

    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("aspnet_sample");

    let registry = ParserRegistry::with_defaults().expect("default parser registry should build");
    let files = registry
        .parse_workspace(&fixture_root, "auto")
        .expect("aspnet_sample should parse cleanly");

    let mut found_get = false;
    let mut found_post = false;
    let mut found_dto = false;
    let mut found_enum = false;

    for file in &files {
        for raw in &file.raw_endpoints {
            if raw.action_name.as_deref() == Some("GetById") {
                found_get = true;
                assert_eq!(raw.tag, "Orders");
                assert_eq!(raw.summary.as_deref(), Some("Fetch an order by id."));
                assert!(raw.requires_auth);
                assert!(!raw.deprecated);
                assert_eq!(raw.response_type.as_deref(), Some("OrderDto"));
                assert_eq!(raw.parameters.len(), 2);
                assert_eq!(raw.parameters[0].name, "id");
                assert_eq!(raw.parameters[0].location, ParamLocation::Path);
                assert!(raw.parameters[0].required);
                assert_eq!(raw.parameters[1].name, "includeItems");
                assert_eq!(raw.parameters[1].location, ParamLocation::Query);
                assert!(!raw.parameters[1].required);
                assert_eq!(raw.parameters[1].default_value.as_deref(), Some("false"));
            }
            if raw.action_name.as_deref() == Some("Create") {
                found_post = true;
                let rb = raw
                    .request_body
                    .as_ref()
                    .expect("POST should have request_body");
                assert_eq!(rb.dto_type_name.as_deref(), Some("CreateOrderDto"));
                assert!(rb.required);
            }
        }

        for ty in &file.types {
            if ty.name == "OrderStatus" {
                found_enum = true;
                assert_eq!(ty.kind, TypeKind::Enum);
                assert_eq!(ty.enum_values, vec!["Pending", "Paid", "Shipped"]);
            }
            if ty.name == "CreateOrderDto" {
                found_dto = true;
                assert_eq!(ty.fields.len(), 1);
                let f = &ty.fields[0];
                assert_eq!(f.name, "Number");
                assert!(f.is_public_dto_member);
                assert_eq!(f.json_name_override.as_deref(), Some("orderNumber"));
                assert!(f.constraints.contains(&FieldConstraint::Required));
                assert!(f
                    .constraints
                    .contains(&FieldConstraint::MinLength { value: 3 }));
            }
        }

        for m in &file.methods {
            if m.owner_type.as_deref() == Some("OrdersController") && m.name == "Create" {
                assert!(m.local_flows.iter().any(|lf| lf.target_var == "created"
                    && lf.source_call_method.as_deref() == Some("CreateOrderAsync")));
                assert!(m
                    .return_flows
                    .iter()
                    .any(|rf| rf.returned_ident.as_deref() == Some("created")));
            }
        }
    }

    assert!(found_get, "expected enriched GetById endpoint");
    assert!(found_post, "expected enriched Create endpoint");
    assert!(found_dto, "expected CreateOrderDto");
    assert!(found_enum, "expected OrderStatus enum");
}
