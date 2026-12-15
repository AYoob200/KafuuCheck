use kafuu_core::indexer::route_norm::normalize_route;
use kafuu_core::model::{EndpointMeta, GuardKind, NodeRole};
use kafuu_core::parser::ParserRegistry;
use pretty_assertions::assert_eq;
use std::path::PathBuf;

#[test]
fn extracts_nestjs_sample_controllers_guards_di_cqrs_and_roles() {
    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("nestjs_sample");

    let registry = ParserRegistry::with_defaults().expect("default parser registry should build");
    let files = registry
        .parse_workspace(&fixture_root, "auto")
        .expect("nestjs_sample should parse cleanly");

    assert_eq!(files.len(), 5);

    let mut endpoint_ids = Vec::new();
    let mut found_jwt_guard = false;
    let mut found_validation_pipe = false;
    let mut found_orders_controller_fields = false;
    let mut found_get_order_dispatch = false;
    let mut found_get_order_handler = false;
    let mut found_repo_data_access = false;

    for file in &files {
        for ty in &file.types {
            if ty.name == "OrdersController" {
                let field_names: Vec<&str> = ty.fields.iter().map(|f| f.name.as_str()).collect();
                assert!(field_names.contains(&"ordersService"));
                assert!(field_names.contains(&"queryBus"));
                found_orders_controller_fields = true;
            }
        }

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
                found_jwt_guard = raw
                    .guards_and_middlewares
                    .iter()
                    .any(|g| g.name == "JwtAuthGuard" && g.kind == GuardKind::Auth);
            }
            if id == "POST:/api/orders" {
                found_validation_pipe = raw
                    .guards_and_middlewares
                    .iter()
                    .any(|g| g.name == "ValidationPipe" && g.kind == GuardKind::Validation);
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
            if method.owner_type.as_deref() == Some("OrdersRepository") {
                assert_eq!(method.inferred_role, NodeRole::DataAccess);
                found_repo_data_access = true;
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
    assert!(found_jwt_guard);
    assert!(found_validation_pipe);
    assert!(found_orders_controller_fields);
    assert!(found_get_order_dispatch);
    assert!(found_get_order_handler);
    assert!(found_repo_data_access);
}

#[test]
fn extracts_v2_nestjs_swagger_params_dtos_enums_and_dataflow() {
    use kafuu_core::model::{FieldConstraint, ParamLocation};
    use kafuu_core::parser::TypeKind;

    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("nestjs_sample");

    let registry = ParserRegistry::with_defaults().expect("default parser registry should build");
    let files = registry
        .parse_workspace(&fixture_root, "auto")
        .expect("nestjs_sample should parse cleanly");

    let mut found_get = false;
    let mut found_post = false;
    let mut found_dto = false;
    let mut found_enum = false;

    for file in &files {
        for raw in &file.raw_endpoints {
            if raw.action_name.as_deref() == Some("getOrder") {
                found_get = true;
                assert_eq!(raw.tag, "Orders");
                assert_eq!(raw.summary.as_deref(), Some("Get order by ID"));
                assert!(raw.requires_auth);
                assert_eq!(raw.response_type.as_deref(), Some("OrderDto"));
                assert_eq!(raw.parameters.len(), 2);
                assert_eq!(raw.parameters[0].name, "id");
                assert_eq!(raw.parameters[0].location, ParamLocation::Path);
                assert!(raw.parameters[0].required);
                assert_eq!(raw.parameters[1].name, "includeItems");
                assert_eq!(raw.parameters[1].location, ParamLocation::Query);
                assert!(!raw.parameters[1].required);
            }
            if raw.action_name.as_deref() == Some("createOrder") {
                found_post = true;
                assert_eq!(raw.response_type.as_deref(), Some("OrderDto"));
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
                assert_eq!(ty.enum_values, vec!["Pending", "Paid"]);
            }
            if ty.name == "CreateOrderDto" {
                found_dto = true;
                assert_eq!(ty.fields.len(), 2);
                let f0 = &ty.fields[0];
                assert_eq!(f0.name, "number");
                assert!(f0.is_public_dto_member);
                assert!(f0.constraints.contains(&FieldConstraint::Required));
                assert!(f0
                    .constraints
                    .contains(&FieldConstraint::MinLength { value: 3 }));
                assert!(ty.fields[1].is_optional);
            }
        }

        for m in &file.methods {
            if m.owner_type.as_deref() == Some("OrdersController") && m.name == "createOrder" {
                assert!(m.local_flows.iter().any(|lf| lf.target_var == "created"
                    && lf.source_call_method.as_deref() == Some("createOrder")));
                assert!(m
                    .return_flows
                    .iter()
                    .any(|rf| rf.returned_ident.as_deref() == Some("created")));
            }
        }
    }

    assert!(found_get);
    assert!(found_post);
    assert!(found_dto);
    assert!(found_enum);
}
