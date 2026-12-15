//! ASP.NET Core framework adapter (`FrameworkAdapter` implementation).

use crate::error::{KafuuError, KafuuResult};
use crate::model::{
    EndpointParameter, FunctionNode, GuardInfo, GuardKind, HttpMethod, NodeRole, ParamLocation,
    RequestBodyMeta,
};
use crate::parser::csharp::{extract_params_with_meta, scan_method_body_with_flows};
use crate::parser::{
    ExtractedBusDispatch, ExtractedFile, ExtractedMethod, ExtractedType, FrameworkAdapter,
    FrameworkKind, RawEndpoint, SourceLanguage,
};
use std::collections::HashMap;
use tree_sitter::{Node, Parser, Query};

const ASPNET_QUERY_SRC: &str = include_str!("../../queries/frameworks/aspnet_core.scm");

/// Tree-sitter based ASP.NET Core adapter for Controllers, Minimal APIs, guards, and MediatR.
pub struct AspNetCoreAdapter {
    language: tree_sitter::Language,
}

impl AspNetCoreAdapter {
    /// Creates a new `AspNetCoreAdapter` and validates the embedded `aspnet_core.scm` query.
    pub fn new() -> KafuuResult<Self> {
        let language: tree_sitter::Language = tree_sitter_c_sharp::LANGUAGE.into();
        Query::new(&language, ASPNET_QUERY_SRC).map_err(|e| KafuuError::Parser {
            file: "queries/frameworks/aspnet_core.scm".to_string(),
            reason: format!("invalid Tree-sitter ASP.NET query: {e}"),
        })?;
        Ok(Self { language })
    }
}

impl FrameworkAdapter for AspNetCoreAdapter {
    fn framework(&self) -> FrameworkKind {
        FrameworkKind::AspNetCore
    }

    fn language(&self) -> SourceLanguage {
        SourceLanguage::CSharp
    }

    fn enrich_file(&self, file: &mut ExtractedFile, source: &str) -> KafuuResult<()> {
        enrich_controllers(file);
        enrich_minimal_apis(file, source, &self.language)?;
        enrich_mediatr_handlers_and_dispatches(file);
        infer_remaining_roles(file);
        Ok(())
    }
}

fn attr_base_name(attr_text: &str) -> &str {
    attr_text
        .split('(')
        .next()
        .unwrap_or(attr_text)
        .trim()
        .trim_end_matches("Attribute")
}

fn extract_attr_first_string_arg(attr_text: &str) -> Option<String> {
    let open = attr_text.find('(')?;
    let close = attr_text.rfind(')')?;
    if close <= open {
        return None;
    }
    let inside = attr_text[open + 1..close].trim();
    let first_quote = inside.find('"')?;
    let rest = &inside[first_quote + 1..];
    let second_quote = rest.find('"')?;
    Some(rest[..second_quote].to_string())
}

fn parse_http_attribute(attr_text: &str) -> Option<(HttpMethod, Option<String>)> {
    let base = attr_base_name(attr_text);
    let method = match base {
        "HttpGet" => HttpMethod::Get,
        "HttpPost" => HttpMethod::Post,
        "HttpPut" => HttpMethod::Put,
        "HttpDelete" => HttpMethod::Delete,
        "HttpPatch" => HttpMethod::Patch,
        "HttpHead" => HttpMethod::Head,
        "HttpOptions" => HttpMethod::Options,
        _ => return None,
    };
    let template = extract_attr_first_string_arg(attr_text);
    Some((method, template))
}

fn parse_guard_attribute(attr_text: &str) -> Option<GuardInfo> {
    let base = attr_base_name(attr_text);
    let kind = match base {
        "Authorize" | "AllowAnonymous" => GuardKind::Auth,
        "ServiceFilter" | "TypeFilter" => GuardKind::Filter,
        "ValidateAntiForgeryToken" => GuardKind::Validation,
        "EnableRateLimiting" => GuardKind::Middleware,
        _ => return None,
    };
    let arguments = extract_attr_first_string_arg(attr_text)
        .into_iter()
        .collect();
    Some(GuardInfo {
        name: base.to_string(),
        kind,
        arguments,
    })
}

fn enrich_controllers(file: &mut ExtractedFile) {
    let type_map: HashMap<String, ExtractedType> = file
        .types
        .iter()
        .map(|t| (t.name.clone(), t.clone()))
        .collect();

    for method in &mut file.methods {
        let Some(owner_name) = method.owner_type.as_deref() else {
            continue;
        };
        let Some(owner_type) = type_map.get(owner_name) else {
            continue;
        };

        let is_controller = owner_type
            .decorators_or_attrs
            .iter()
            .any(|a| matches!(attr_base_name(a), "ApiController" | "Controller"))
            || owner_type
                .base_types
                .iter()
                .any(|b| b == "ControllerBase" || b == "Controller")
            || (owner_type.name.ends_with("Controller")
                && method
                    .decorators_or_attrs
                    .iter()
                    .any(|a| parse_http_attribute(a).is_some()));

        if !is_controller {
            continue;
        }

        let controller_prefix = owner_type
            .decorators_or_attrs
            .iter()
            .find(|a| attr_base_name(a) == "Route")
            .and_then(|a| extract_attr_first_string_arg(a));

        let mut http_endpoints = Vec::new();
        for attr in &method.decorators_or_attrs {
            if let Some((http_method, template)) = parse_http_attribute(attr) {
                http_endpoints.push((http_method, template));
            }
        }
        if http_endpoints.is_empty() {
            continue;
        }

        let fallback_route = method
            .decorators_or_attrs
            .iter()
            .find(|a| attr_base_name(a) == "Route")
            .and_then(|a| extract_attr_first_string_arg(a));

        let mut guards = Vec::new();
        for attr in &owner_type.decorators_or_attrs {
            if let Some(guard) = parse_guard_attribute(attr) {
                guards.push(guard);
            }
        }
        for attr in &method.decorators_or_attrs {
            if let Some(guard) = parse_guard_attribute(attr) {
                guards.push(guard);
            }
        }

        let requires_auth = guards.iter().any(|g| g.kind == GuardKind::Auth)
            && !method
                .decorators_or_attrs
                .iter()
                .any(|a| attr_base_name(a) == "AllowAnonymous");
        let deprecated = method
            .decorators_or_attrs
            .iter()
            .any(|a| attr_base_name(a) == "Obsolete")
            || owner_type
                .decorators_or_attrs
                .iter()
                .any(|a| attr_base_name(a) == "Obsolete");
        let tag = owner_type
            .decorators_or_attrs
            .iter()
            .find(|a| attr_base_name(a) == "Tags")
            .and_then(|a| extract_attr_first_string_arg(a))
            .unwrap_or_else(|| {
                owner_type
                    .name
                    .strip_suffix("Controller")
                    .unwrap_or(&owner_type.name)
                    .to_string()
            });
        let response_type = method
            .raw_return_type
            .as_deref()
            .and_then(unwrap_aspnet_response_type)
            .or_else(|| extract_produces_response_type(&method.decorators_or_attrs));

        method.inferred_role = NodeRole::Entry;
        for (http_method, template) in http_endpoints {
            let method_route = template.or_else(|| fallback_route.clone());
            let full_template = format!(
                "{}/{}",
                controller_prefix.as_deref().unwrap_or(""),
                method_route.as_deref().unwrap_or("")
            );
            let (parameters, request_body) =
                build_aspnet_params_and_body(http_method, &full_template, method);
            file.raw_endpoints.push(RawEndpoint {
                http_method,
                controller_prefix: controller_prefix.clone(),
                method_route,
                controller_name: Some(owner_type.name.clone()),
                action_name: Some(method.name.clone()),
                framework: FrameworkKind::AspNetCore,
                entry_node_id: method.node_id.clone(),
                guards_and_middlewares: guards.clone(),
                line: method.line,
                tag: tag.clone(),
                summary: method.doc_summary.clone(),
                description: method.doc_description.clone(),
                deprecated,
                requires_auth,
                parameters,
                request_body,
                response_type: response_type.clone(),
            });
        }
    }
}

fn enrich_minimal_apis(
    file: &mut ExtractedFile,
    source: &str,
    language: &tree_sitter::Language,
) -> KafuuResult<()> {
    let mut parser = Parser::new();
    parser
        .set_language(language)
        .map_err(|e| KafuuError::Parser {
            file: file.rel_path.clone(),
            reason: format!("failed to set C# language for Minimal API pass: {e}"),
        })?;
    let Some(tree) = parser.parse(source, None) else {
        return Ok(());
    };

    let bytes = source.as_bytes();
    let mut group_prefixes: HashMap<String, String> = HashMap::new();
    scan_minimal_api_nodes(tree.root_node(), bytes, file, &mut group_prefixes);
    Ok(())
}

fn node_text<'a>(node: Node<'a>, bytes: &'a [u8]) -> &'a str {
    node.utf8_text(bytes).unwrap_or("")
}

fn scan_minimal_api_nodes(
    node: Node<'_>,
    bytes: &[u8],
    file: &mut ExtractedFile,
    group_prefixes: &mut HashMap<String, String>,
) {
    if node.kind() == "local_declaration_statement" {
        record_map_group(node, bytes, group_prefixes);
    } else if node.kind() == "invocation_expression" {
        try_extract_map_endpoint(node, bytes, file, group_prefixes);
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        scan_minimal_api_nodes(child, bytes, file, group_prefixes);
    }
}

fn record_map_group(
    decl_stmt: Node<'_>,
    bytes: &[u8],
    group_prefixes: &mut HashMap<String, String>,
) {
    let text = node_text(decl_stmt, bytes);
    if !text.contains("MapGroup") {
        return;
    }

    let mut cursor = decl_stmt.walk();
    for child in decl_stmt.named_children(&mut cursor) {
        if child.kind() == "variable_declaration" {
            let mut v_cursor = child.walk();
            for declarator in child.named_children(&mut v_cursor) {
                if declarator.kind() != "variable_declarator" {
                    continue;
                }
                let Some(var_name) = declarator
                    .child_by_field_name("name")
                    .map(|n| node_text(n, bytes).trim().to_string())
                else {
                    continue;
                };
                if let Some(prefix) = find_first_string_literal(declarator, bytes) {
                    group_prefixes.insert(var_name, prefix);
                }
            }
        }
    }
}

fn find_first_string_literal(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    if node.kind() == "string_literal" {
        let raw = node_text(node, bytes).trim();
        return Some(raw.trim_matches('"').to_string());
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(found) = find_first_string_literal(child, bytes) {
            return Some(found);
        }
    }
    None
}

fn try_extract_map_endpoint(
    invocation: Node<'_>,
    bytes: &[u8],
    file: &mut ExtractedFile,
    group_prefixes: &HashMap<String, String>,
) {
    let Some(func_node) = invocation.child_by_field_name("function") else {
        return;
    };
    if func_node.kind() != "member_access_expression" {
        return;
    }
    let Some(method_ident) = func_node.child_by_field_name("name") else {
        return;
    };
    let map_name = node_text(method_ident, bytes).trim();
    let http_method = match map_name {
        "MapGet" => HttpMethod::Get,
        "MapPost" => HttpMethod::Post,
        "MapPut" => HttpMethod::Put,
        "MapDelete" => HttpMethod::Delete,
        "MapPatch" => HttpMethod::Patch,
        _ => return,
    };

    let receiver_name = func_node
        .child_by_field_name("expression")
        .map(|e| node_text(e, bytes).trim().to_string())
        .unwrap_or_default();
    let controller_prefix = group_prefixes.get(&receiver_name).cloned();

    let Some(arg_list) = invocation.child_by_field_name("arguments") else {
        return;
    };
    let mut args = Vec::new();
    let mut cursor = arg_list.walk();
    for child in arg_list.named_children(&mut cursor) {
        if child.kind() == "argument" {
            args.push(child);
        }
    }
    if args.len() < 2 {
        return;
    }

    let route_str = find_first_string_literal(args[0], bytes).unwrap_or_default();
    let handler_expr = args[1].named_child(0).unwrap_or(args[1]);
    let line = invocation.start_position().row + 1;

    let entry_node_id = if matches!(
        handler_expr.kind(),
        "lambda_expression" | "parenthesized_lambda_expression"
    ) {
        let slug: String = route_str
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let synth_name = format!(
            "minimal_api_{}_{}_L{}",
            http_method.as_str().to_lowercase(),
            slug.trim_matches('_'),
            line
        );
        let (inputs, param_attrs, param_defaults) = handler_expr
            .child_by_field_name("parameters")
            .map(|pl| extract_params_with_meta(pl, bytes))
            .unwrap_or_default();
        let node_id = FunctionNode::build_id(&file.rel_path, None, &synth_name, &inputs);
        let mut local_var_types = HashMap::new();
        let mut calls = Vec::new();
        let mut local_flows = Vec::new();
        let mut return_flows = Vec::new();
        if let Some(body) = handler_expr.child_by_field_name("body") {
            scan_method_body_with_flows(
                body,
                bytes,
                &mut local_var_types,
                &mut calls,
                &mut local_flows,
                &mut return_flows,
            );
        }

        file.methods.push(ExtractedMethod {
            node_id: node_id.clone(),
            name: synth_name,
            owner_type: None,
            namespace_or_module: file.namespace_or_module.clone(),
            line,
            end_line: handler_expr.end_position().row + 1,
            is_async: node_text(handler_expr, bytes).contains("async"),
            inputs,
            return_type: None,
            raw_return_type: None,
            doc_summary: None,
            doc_description: None,
            param_attrs,
            param_defaults,
            decorators_or_attrs: Vec::new(),
            local_var_types,
            calls,
            local_flows,
            return_flows,
            inferred_role: NodeRole::Entry,
        });
        node_id
    } else {
        let target_name = node_text(handler_expr, bytes)
            .split('.')
            .next_back()
            .unwrap_or("")
            .trim()
            .to_string();
        if let Some(existing) = file.methods.iter_mut().find(|m| m.name == target_name) {
            existing.inferred_role = NodeRole::Entry;
            existing.node_id.clone()
        } else {
            return;
        }
    };

    let normalized_method_route = if controller_prefix.is_some() {
        route_str.trim_start_matches('/').to_string()
    } else {
        route_str
    };

    let guards_and_middlewares = collect_fluent_minimal_guards(invocation, bytes);
    let requires_auth = guards_and_middlewares
        .iter()
        .any(|g| g.kind == GuardKind::Auth);
    let tag = controller_prefix
        .as_deref()
        .map(|p| p.trim_start_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "MinimalApi".to_string());
    let full_template = format!(
        "{}/{}",
        controller_prefix.as_deref().unwrap_or(""),
        normalized_method_route
    );
    let (parameters, request_body) = file
        .methods
        .iter()
        .find(|m| m.node_id == entry_node_id)
        .map(|m| build_aspnet_params_and_body(http_method, &full_template, m))
        .unwrap_or_default();

    file.raw_endpoints.push(RawEndpoint {
        http_method,
        controller_prefix,
        method_route: Some(normalized_method_route),
        controller_name: None,
        action_name: None,
        framework: FrameworkKind::AspNetCore,
        entry_node_id,
        guards_and_middlewares,
        line,
        tag,
        summary: None,
        description: None,
        deprecated: false,
        requires_auth,
        parameters,
        request_body,
        response_type: None,
    });
}

fn collect_fluent_minimal_guards(invocation: Node<'_>, bytes: &[u8]) -> Vec<GuardInfo> {
    let mut guards = Vec::new();
    let mut current = invocation.parent();
    while let Some(parent) = current {
        if parent.kind() == "expression_statement" {
            let text = node_text(parent, bytes);
            if text.contains("RequireAuthorization") {
                guards.push(GuardInfo {
                    name: "RequireAuthorization".to_string(),
                    kind: GuardKind::Auth,
                    arguments: Vec::new(),
                });
            }
            if text.contains("AddEndpointFilter") {
                guards.push(GuardInfo {
                    name: "AddEndpointFilter".to_string(),
                    kind: GuardKind::Filter,
                    arguments: Vec::new(),
                });
            }
            break;
        }
        current = parent.parent();
    }
    guards
}

fn enrich_mediatr_handlers_and_dispatches(file: &mut ExtractedFile) {
    let mut handler_type_to_req: HashMap<String, String> = HashMap::new();
    for ty in &file.types {
        for base in &ty.base_types {
            if let Some(req_type) = extract_mediatr_request_type(base) {
                handler_type_to_req.insert(ty.name.clone(), req_type);
            }
        }
    }

    for method in &mut file.methods {
        if let Some(owner) = method.owner_type.as_deref() {
            if method.name == "Handle" {
                if let Some(req_type) = handler_type_to_req.get(owner) {
                    method.inferred_role = NodeRole::Handler;
                    file.bus_handlers
                        .entry(req_type.clone())
                        .or_default()
                        .push(method.node_id.clone());
                }
            }
        }
    }

    let type_fields: HashMap<String, HashMap<String, String>> = file
        .types
        .iter()
        .map(|t| {
            let map = t
                .fields
                .iter()
                .map(|f| (f.name.clone(), f.type_name.clone()))
                .collect();
            (t.name.clone(), map)
        })
        .collect();

    for method in &file.methods {
        let param_types: HashMap<&str, &str> = method
            .inputs
            .iter()
            .map(|p| (p.name.as_str(), p.type_name.as_str()))
            .collect();
        let owner_fields = method
            .owner_type
            .as_deref()
            .and_then(|o| type_fields.get(o));

        for call in &method.calls {
            if !matches!(call.method_name.as_str(), "Send" | "Publish") {
                continue;
            }
            let Some(ref msg_type) = call.first_arg_constructed_type else {
                continue;
            };
            let Some(receiver) = call.receiver_chain.first() else {
                continue;
            };

            let resolved_type = param_types
                .get(receiver.as_str())
                .copied()
                .or_else(|| method.local_var_types.get(receiver).map(String::as_str))
                .or_else(|| {
                    owner_fields.and_then(|fields| fields.get(receiver).map(String::as_str))
                });

            let is_bus_receiver = resolved_type.is_some_and(|t| {
                t.contains("IMediator")
                    || t.contains("ISender")
                    || t.contains("IPublisher")
                    || t.contains("IMessageBus")
            }) || receiver.to_ascii_lowercase().contains("mediator")
                || receiver.to_ascii_lowercase().contains("sender");

            if is_bus_receiver {
                file.bus_dispatches.push(ExtractedBusDispatch {
                    caller_node_id: method.node_id.clone(),
                    message_type_name: msg_type.clone(),
                    call_site_line: call.call_site_line,
                });
            }
        }
    }
}

fn extract_mediatr_request_type(base: &str) -> Option<String> {
    let trimmed = base.trim();
    let is_mediatr =
        trimmed.starts_with("IRequestHandler<") || trimmed.starts_with("INotificationHandler<");
    if !is_mediatr {
        return None;
    }
    let open = trimmed.find('<')?;
    let close = trimmed.rfind('>')?;
    if close <= open {
        return None;
    }
    let args = &trimmed[open + 1..close];
    let first_arg = args.split(',').next()?.trim();
    let simple = first_arg
        .rsplit('.')
        .next()
        .unwrap_or(first_arg)
        .trim()
        .to_string();
    if simple.is_empty() {
        None
    } else {
        Some(simple)
    }
}

fn infer_remaining_roles(file: &mut ExtractedFile) {
    let type_map: HashMap<String, &ExtractedType> =
        file.types.iter().map(|t| (t.name.clone(), t)).collect();

    for method in &mut file.methods {
        if matches!(method.inferred_role, NodeRole::Entry | NodeRole::Handler) {
            continue;
        }
        let Some(owner_name) = method.owner_type.as_deref() else {
            continue;
        };
        let Some(owner) = type_map.get(owner_name) else {
            continue;
        };

        let is_data_access = owner.name.contains("Repository")
            || owner.name.contains("DbContext")
            || owner.base_types.iter().any(|b| b.contains("Repository"))
            || owner.fields.iter().any(|f| {
                f.type_name.contains("DbContext")
                    || f.type_name.contains("IDbConnection")
                    || f.type_name.contains("SqlConnection")
                    || f.type_name.contains("NpgsqlConnection")
                    || f.type_name.contains("IMongoCollection")
                    || f.type_name.contains("ISession")
            });

        if is_data_access {
            method.inferred_role = NodeRole::DataAccess;
            continue;
        }

        let is_middleware = owner.base_types.iter().any(|b| {
            b.contains("IMiddleware")
                || b.contains("IActionFilter")
                || b.contains("IAsyncActionFilter")
        });
        if is_middleware {
            method.inferred_role = NodeRole::Middleware;
            continue;
        }

        let is_service = owner.name.ends_with("Service")
            || owner
                .fields
                .iter()
                .any(|f| f.type_name.starts_with('I') && f.type_name.len() > 1);
        if is_service {
            method.inferred_role = NodeRole::Service;
        }
    }
}

fn unwrap_aspnet_response_type(raw: &str) -> Option<String> {
    let mut cur = raw.trim();
    loop {
        let unwrapped = strip_generic_wrapper(cur, "Task")
            .or_else(|| strip_generic_wrapper(cur, "ValueTask"))
            .or_else(|| strip_generic_wrapper(cur, "ActionResult"));
        match unwrapped {
            Some(next) => cur = next.trim(),
            None => break,
        }
    }
    let clean = cur.trim();
    if clean.is_empty()
        || matches!(
            clean,
            "void" | "Task" | "ValueTask" | "IActionResult" | "ActionResult" | "IResult"
        )
    {
        None
    } else {
        Some(clean.to_string())
    }
}

fn strip_generic_wrapper<'a>(ty: &'a str, wrapper: &str) -> Option<&'a str> {
    let rest = ty.strip_prefix(wrapper)?.trim_start();
    let inner = rest.strip_prefix('<')?.strip_suffix('>')?;
    Some(inner)
}

fn extract_produces_response_type(attrs: &[String]) -> Option<String> {
    for attr in attrs {
        if attr_base_name(attr) == "ProducesResponseType" {
            if let Some(pos) = attr.find("typeof(") {
                let rest = &attr[pos + "typeof(".len()..];
                if let Some(end) = rest.find(')') {
                    let ty = rest[..end].trim();
                    if !ty.is_empty() {
                        return Some(ty.to_string());
                    }
                }
            }
        }
    }
    None
}

fn build_aspnet_params_and_body(
    http_method: HttpMethod,
    route_template: &str,
    method: &ExtractedMethod,
) -> (Vec<EndpointParameter>, Option<RequestBodyMeta>) {
    let mut route_params: Vec<String> = Vec::new();
    let mut rest = route_template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        if let Some(close) = after.find('}') {
            let segment = &after[..close];
            let pname = segment
                .split(':')
                .next()
                .unwrap_or("")
                .trim()
                .trim_end_matches('?')
                .to_lowercase();
            if !pname.is_empty() {
                route_params.push(pname);
            }
            rest = &after[close + 1..];
        } else {
            break;
        }
    }

    let mut parameters = Vec::new();
    let mut request_body = None;

    for (idx, param) in method.inputs.iter().enumerate() {
        let base_type = param.type_name.trim_end_matches('?').trim();
        if base_type == "CancellationToken" {
            continue;
        }
        let attrs = method
            .param_attrs
            .get(idx)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let default_value = method.param_defaults.get(idx).cloned().flatten();

        let attr_names: Vec<&str> = attrs.iter().map(|a| attr_base_name(a)).collect();
        if attr_names.contains(&"FromServices") {
            continue;
        }

        if attr_names.contains(&"FromBody") {
            request_body = Some(RequestBodyMeta {
                dto_type_name: Some(base_type.to_string()),
                code_param_name: Some(param.name.clone()),
                required: !param.is_optional,
                content_type: "application/json".to_string(),
                json_schema: None,
                sample_json: None,
            });
            continue;
        }
        if attr_names.contains(&"FromForm") {
            request_body = Some(RequestBodyMeta {
                dto_type_name: Some(base_type.to_string()),
                code_param_name: Some(param.name.clone()),
                required: !param.is_optional,
                content_type: "multipart/form-data".to_string(),
                json_schema: None,
                sample_json: None,
            });
            continue;
        }

        let location = if attr_names.contains(&"FromRoute") {
            ParamLocation::Path
        } else if attr_names.contains(&"FromHeader") {
            ParamLocation::Header
        } else if attr_names.contains(&"FromQuery") {
            ParamLocation::Query
        } else if route_params.contains(&param.name.to_lowercase()) {
            ParamLocation::Path
        } else if is_simple_aspnet_type(base_type) {
            ParamLocation::Query
        } else if matches!(
            http_method,
            HttpMethod::Post | HttpMethod::Put | HttpMethod::Patch
        ) {
            request_body = Some(RequestBodyMeta {
                dto_type_name: Some(base_type.to_string()),
                code_param_name: Some(param.name.clone()),
                required: !param.is_optional,
                content_type: "application/json".to_string(),
                json_schema: None,
                sample_json: None,
            });
            continue;
        } else {
            ParamLocation::Query
        };

        let required = location == ParamLocation::Path || !param.is_optional;
        parameters.push(EndpointParameter {
            name: param.name.clone(),
            code_param_name: param.name.clone(),
            location,
            type_name: base_type.to_string(),
            required,
            default_value,
            description: None,
            constraints: Vec::new(),
        });
    }

    (parameters, request_body)
}

fn is_simple_aspnet_type(ty: &str) -> bool {
    let clean = ty.trim_end_matches('?').trim();
    matches!(
        clean,
        "string"
            | "String"
            | "int"
            | "Int32"
            | "long"
            | "Int64"
            | "short"
            | "Int16"
            | "byte"
            | "Byte"
            | "bool"
            | "Boolean"
            | "decimal"
            | "Decimal"
            | "double"
            | "Double"
            | "float"
            | "Single"
            | "uint"
            | "ulong"
            | "Guid"
            | "DateTime"
            | "DateTimeOffset"
            | "DateOnly"
            | "TimeOnly"
    )
}
