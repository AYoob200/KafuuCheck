use kafuu_core::config::{KafuuConfig, UndocumentedFieldPolicy};
use kafuu_core::contract::openapi::OpenApiCatalog;
use kafuu_core::contract::snapshot::save_snapshot;
use kafuu_core::contract::ContractResolver;
use kafuu_core::evaluator::diff::evaluate_contract_diff;
use kafuu_core::model::{ContractIssueKind, ContractSource};
use pretty_assertions::assert_eq;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn loads_openapi_30_with_refs_nullable_and_cycles_and_links_canonical_route() {
    let samples_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("openapi_samples");

    let catalog = OpenApiCatalog::load_from_source(&samples_dir, "orders_v30.json", 5000)
        .await
        .expect("orders_v30.json should load cleanly");

    let contract = catalog
        .get("GET:/api/orders/{}")
        .expect("should link /api/Orders/{orderId} to GET:/api/orders/{}");
    assert_eq!(contract.status_code, 200);

    // Nullable field `notes: null` should pass validation
    let valid_body = json!({
        "id": "ord_1",
        "number": "ORD-001",
        "notes": null,
        "customer": { "email": "a@example.com" }
    });
    let diff = evaluate_contract_diff(
        200,
        &valid_body,
        Some(contract),
        UndocumentedFieldPolicy::Warn,
    )
    .unwrap();
    assert_eq!(diff.hard_mismatch_count, 0);
    assert_eq!(diff.undocumented_fields_count, 0);
}

#[tokio::test]
async fn loads_openapi_31_yaml_and_validates_type_array_null() {
    let samples_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("openapi_samples");

    let catalog = OpenApiCatalog::load_from_source(&samples_dir, "orders_v31.yaml", 5000)
        .await
        .expect("orders_v31.yaml should load cleanly");

    let contract = catalog.get("GET:/api/orders/{}").unwrap();
    let body = json!({ "id": "ord_2", "notes": null });
    let diff =
        evaluate_contract_diff(200, &body, Some(contract), UndocumentedFieldPolicy::Warn).unwrap();
    assert_eq!(diff.hard_mismatch_count, 0);
}

#[tokio::test]
async fn loads_openapi_from_live_wiremock_url() {
    let samples_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("openapi_samples");
    let spec_json = fs::read_to_string(samples_dir.join("orders_v30.json")).unwrap();

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/swagger/v1/swagger.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string(spec_json))
        .mount(&server)
        .await;

    let url = format!("{}/swagger/v1/swagger.json", server.uri());
    let catalog = OpenApiCatalog::load_from_source(&samples_dir, &url, 5000)
        .await
        .expect("HTTP OpenAPI load should succeed");
    assert!(catalog.get("GET:/api/orders/{}").is_some());
}

#[tokio::test]
async fn snapshot_persistence_and_openapi_priority() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();

    let sample = json!({ "id": "ord_1", "total": 42 });
    let saved = save_snapshot(root, ".kafuu/snapshots", "GET:/api/orders/{}", 200, &sample)
        .expect("snapshot save should succeed");
    assert!(matches!(saved.source, ContractSource::Snapshot { .. }));

    // Without OpenAPI, resolver returns snapshot
    let cfg = KafuuConfig::default();
    let resolver = ContractResolver::load(root, &cfg).await.unwrap();
    let resolved = resolver
        .resolve_contract(root, "GET:/api/orders/{}")
        .unwrap()
        .expect("snapshot should resolve");
    assert!(matches!(resolved.source, ContractSource::Snapshot { .. }));

    // With OpenAPI present, OpenAPI wins over Snapshot
    let samples_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("openapi_samples");
    fs::copy(
        samples_dir.join("orders_v30.json"),
        root.join("openapi.json"),
    )
    .unwrap();

    let resolver_with_openapi = ContractResolver::load(root, &cfg).await.unwrap();
    let winner = resolver_with_openapi
        .resolve_contract(root, "GET:/api/orders/{}")
        .unwrap()
        .expect("OpenAPI should resolve");
    assert!(matches!(winner.source, ContractSource::OpenApi { .. }));
}

#[tokio::test]
async fn diff_detects_missing_type_mismatch_null_and_nested_undocumented_fields() {
    let samples_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("openapi_samples");
    let catalog = OpenApiCatalog::load_from_source(&samples_dir, "orders_v30.json", 5000)
        .await
        .unwrap();
    let contract = catalog.get("GET:/api/orders/{}").unwrap();

    let bad_body = json!({
        "id": null,
        // missing "number"
        "customer": {
            "email": 123,
            "passwordHash": "secret"
        }
    });

    let diff = evaluate_contract_diff(
        200,
        &bad_body,
        Some(contract),
        UndocumentedFieldPolicy::Warn,
    )
    .unwrap();

    assert_eq!(diff.undocumented_fields_count, 1);
    assert!(diff.hard_mismatch_count >= 3);
    assert!(diff
        .issues
        .iter()
        .any(|i| i.kind == ContractIssueKind::MissingRequiredField));
    assert!(diff
        .issues
        .iter()
        .any(|i| i.kind == ContractIssueKind::UnexpectedNull));
    assert!(diff
        .issues
        .iter()
        .any(|i| i.kind == ContractIssueKind::TypeMismatch));
    assert!(diff.issues.iter().any(|i| {
        i.kind == ContractIssueKind::UndocumentedExtraField
            && i.json_path == "$.customer.passwordHash"
    }));
}

#[tokio::test]
async fn code_first_schema_synthesis_openapi_31_export_and_3_tier_resolution() {
    use kafuu_core::config::KafuuConfig;
    use kafuu_core::contract::openapi::{export_openapi_31, OpenApiCatalog};
    use kafuu_core::contract::schema_synth::DtoSchemaIndex;
    use kafuu_core::contract::ContractResolver;
    use kafuu_core::indexer::symbol_table::SymbolTable;
    use kafuu_core::model::ContractSource;
    use kafuu_core::parser::ParserRegistry;
    use std::path::PathBuf;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let fixture_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("aspnet_sample");

    let registry = ParserRegistry::with_defaults().expect("parser registry");
    let files = registry
        .parse_workspace(&fixture_root, "auto")
        .expect("parse aspnet_sample");
    let dto_index = DtoSchemaIndex::from_extracted_files(&files);
    let mut table = SymbolTable::build(files, &KafuuConfig::default()).expect("symbol table");

    for ep in &mut table.endpoints {
        dto_index.enrich_endpoint_schemas(ep);
    }

    let create_ep = table
        .endpoints
        .iter()
        .find(|e| e.endpoint_id == "POST:/api/orders")
        .expect("POST:/api/orders");
    let rb = create_ep
        .request_body
        .as_ref()
        .expect("request_body present");
    let rb_schema = rb.json_schema.as_ref().expect("compiled json_schema");
    assert_eq!(rb_schema["properties"]["orderNumber"]["minLength"], 3);
    assert_eq!(
        rb.sample_json.as_ref().expect("sample_json")["orderNumber"],
        "string"
    );

    let exported = export_openapi_31(
        "Sample API",
        "1.0.0",
        Some("http://localhost:5032"),
        &table.endpoints,
        &dto_index,
    );
    assert_eq!(exported["openapi"], "3.1.0");
    assert!(exported["paths"]["/api/orders"]["post"]["requestBody"].is_object());
    assert!(exported["components"]["schemas"]["CreateOrderDto"].is_object());
    assert!(exported["components"]["securitySchemes"]["bearerAuth"].is_object());

    // 3-tier resolution: CodeInference fallback
    let tmp = tempfile::tempdir().expect("tempdir");
    let cfg = KafuuConfig::default();
    let mut resolver = ContractResolver::load(tmp.path(), &cfg)
        .await
        .expect("resolver");
    resolver.register_code_inferred(&table.endpoints, &dto_index);
    let resolved = resolver
        .resolve_contract(tmp.path(), "POST:/api/orders")
        .expect("resolve")
        .expect("code-inferred contract");
    assert!(matches!(
        resolved.source,
        ContractSource::CodeInference { .. }
    ));

    // Live OpenAPI discovery via wiremock
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/swagger/v1/swagger.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(&exported))
        .mount(&server)
        .await;
    let discovered = OpenApiCatalog::try_discover_live(&server.uri(), 1000)
        .await
        .expect("live swagger discovery");
    assert!(discovered.get_operation("POST:/api/orders").is_some());
}
