//! NestJS framework adapter (`FrameworkAdapter` implementation).

use crate::error::{KafuuError, KafuuResult};
use crate::model::{
    EndpointParameter, GuardInfo, GuardKind, HttpMethod, NodeRole, ParamLocation, RequestBodyMeta,
};
use crate::parser::{
    ExtractedBusDispatch, ExtractedFile, ExtractedMethod, ExtractedType, FrameworkAdapter,
    FrameworkKind, RawEndpoint, SourceLanguage,
};
use std::collections::HashMap;
use tree_sitter::Query;

const NESTJS_QUERY_SRC: &str = include_str!("../../queries/frameworks/nestjs.scm");

/// Tree-sitter based NestJS adapter for Controllers, Guards/Pipes, and `@nestjs/cqrs`.
pub struct NestJsAdapter;

impl NestJsAdapter {
    /// Creates a new `NestJsAdapter` and validates `nestjs.scm`.
    pub fn new() -> KafuuResult<Self> {
        let language: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        Query::new(&language, NESTJS_QUERY_SRC).map_err(|e| KafuuError::Parser {
            file: "queries/frameworks/nestjs.scm".to_string(),
            reason: format!("invalid Tree-sitter NestJS query: {e}"),
        })?;
        Ok(Self)
    }
}

impl FrameworkAdapter for NestJsAdapter {
    fn framework(&self) -> FrameworkKind {
        FrameworkKind::NestJs
    }

    fn language(&self) -> SourceLanguage {
        SourceLanguage::TypeScript
    }

    fn enrich_file(&self, file: &mut ExtractedFile, _source: &str) -> KafuuResult<()> {
        enrich_nest_controllers(file);
        enrich_nest_cqrs(file);
        infer_nest_roles(file);
        Ok(())
    }
}

fn decorator_name(dec: &str) -> &str {
    dec.split('(').next().unwrap_or(dec).trim()
}

fn decorator_args_inner(dec: &str) -> Option<&str> {
    let open = dec.find('(')?;
    let close = dec.rfind(')')?;
    if close <= open {
        return None;
    }
    Some(dec[open + 1..close].trim())
}

fn extract_string_literal(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if ((trimmed.starts_with('\'') && trimmed.ends_with('\''))
        || (trimmed.starts_with('"') && trimmed.ends_with('"')))
        && trimmed.len() >= 2
    {
        return Some(trimmed[1..trimmed.len() - 1].to_string());
    }
    None
}

fn parse_controller_prefix(dec: &str) -> Option<String> {
    let inner = decorator_args_inner(dec)?;
    if inner.is_empty() {
        return None;
    }
    if let Some(s) = extract_string_literal(inner) {
        return Some(s);
    }
    // Handle @Controller({ path: 'api/orders', ... })
    if let Some(path_idx) = inner.find("path:") {
        let after = inner[path_idx + "path:".len()..].trim();
        let first_val = after.split([',', '}']).next()?.trim();
        return extract_string_literal(first_val);
    }
    None
}

fn parse_http_decorator(dec: &str) -> Option<(HttpMethod, Option<String>)> {
    let name = decorator_name(dec);
    let method = match name {
        "Get" => HttpMethod::Get,
        "Post" => HttpMethod::Post,
        "Put" => HttpMethod::Put,
        "Delete" => HttpMethod::Delete,
        "Patch" => HttpMethod::Patch,
        "Head" => HttpMethod::Head,
        "Options" => HttpMethod::Options,
        _ => return None,
    };
    let route = decorator_args_inner(dec).and_then(extract_string_literal);
    Some((method, route))
}

fn parse_nest_guards(dec: &str) -> Vec<GuardInfo> {
    let name = decorator_name(dec);
    let kind = match name {
        "UseGuards" => GuardKind::Auth,
        "UsePipes" => GuardKind::Validation,
        "UseInterceptors" => GuardKind::Interceptor,
        "UseFilters" => GuardKind::Filter,
        _ => return Vec::new(),
    };

    let Some(inner) = decorator_args_inner(dec) else {
        return Vec::new();
    };

    inner
        .split(',')
        .filter_map(|item| {
            let trimmed = item.trim();
            if trimmed.is_empty() {
                return None;
            }
            let guard_name = trimmed
                .strip_prefix("new ")
                .unwrap_or(trimmed)
                .split('(')
                .next()
                .unwrap_or(trimmed)
                .trim();
            if guard_name.is_empty() {
                None
            } else {
                Some(GuardInfo {
                    name: guard_name.to_string(),
                    kind,
                    arguments: Vec::new(),
                })
            }
        })
        .collect()
}

fn enrich_nest_controllers(file: &mut ExtractedFile) {
    let type_map: HashMap<String, ExtractedType> = file
        .types
        .iter()
        .map(|t| (t.name.clone(), t.clone()))
        .collect();

    for method in &mut file.methods {
        let Some(owner_name) = method.owner_type.as_deref() else {
            continue;
        };
        let Some(owner) = type_map.get(owner_name) else {
            continue;
        };

        let Some(ctrl_dec) = owner
            .decorators_or_attrs
            .iter()
            .find(|d| decorator_name(d) == "Controller")
        else {
            continue;
        };

        let controller_prefix = parse_controller_prefix(ctrl_dec);

        let mut http_endpoints = Vec::new();
        for dec in &method.decorators_or_attrs {
            if let Some((http_method, route)) = parse_http_decorator(dec) {
                http_endpoints.push((http_method, route));
            }
        }
        if http_endpoints.is_empty() {
            continue;
        }

        let mut guards = Vec::new();
        for dec in &owner.decorators_or_attrs {
            guards.extend(parse_nest_guards(dec));
        }
        for dec in &method.decorators_or_attrs {
            guards.extend(parse_nest_guards(dec));
        }

        let requires_auth = guards.iter().any(|g| g.kind == GuardKind::Auth)
            && !method
                .decorators_or_attrs
                .iter()
                .any(|d| decorator_name(d) == "Public");
        let tag = extract_api_tag(&method.decorators_or_attrs)
            .or_else(|| extract_api_tag(&owner.decorators_or_attrs))
            .unwrap_or_else(|| {
                owner
                    .name
                    .strip_suffix("Controller")
                    .unwrap_or(&owner.name)
                    .to_string()
            });
        let api_op = extract_api_operation(&method.decorators_or_attrs);
        let summary = api_op.0.or_else(|| method.doc_summary.clone());
        let description = api_op.1.or_else(|| method.doc_description.clone());
        let deprecated = api_op.2
            || method
                .decorators_or_attrs
                .iter()
                .any(|d| decorator_name(d) == "Deprecated");
        let response_type = method
            .raw_return_type
            .as_deref()
            .and_then(unwrap_ts_response_type)
            .or_else(|| extract_api_response_type(&method.decorators_or_attrs));
        let (parameters, request_body) = build_nest_params_and_body(method);

        method.inferred_role = NodeRole::Entry;
        for (http_method, method_route) in http_endpoints {
            file.raw_endpoints.push(RawEndpoint {
                http_method,
                controller_prefix: controller_prefix.clone(),
                method_route,
                controller_name: Some(owner.name.clone()),
                action_name: Some(method.name.clone()),
                framework: FrameworkKind::NestJs,
                entry_node_id: method.node_id.clone(),
                guards_and_middlewares: guards.clone(),
                line: method.line,
                tag: tag.clone(),
                summary: summary.clone(),
                description: description.clone(),
                deprecated,
                requires_auth,
                parameters: parameters.clone(),
                request_body: request_body.clone(),
                response_type: response_type.clone(),
            });
        }
    }
}

fn enrich_nest_cqrs(file: &mut ExtractedFile) {
    let mut handler_type_to_msg: HashMap<String, String> = HashMap::new();

    for ty in &file.types {
        for dec in &ty.decorators_or_attrs {
            if matches!(
                decorator_name(dec),
                "QueryHandler" | "CommandHandler" | "EventsHandler"
            ) {
                if let Some(inner) = decorator_args_inner(dec) {
                    if let Some(msg) = inner.split(',').next().map(str::trim) {
                        if !msg.is_empty() {
                            handler_type_to_msg.insert(ty.name.clone(), msg.to_string());
                        }
                    }
                }
            }
        }
        for base in &ty.base_types {
            if let Some(msg) = extract_cqrs_interface_arg(base) {
                handler_type_to_msg.entry(ty.name.clone()).or_insert(msg);
            }
        }
    }

    for method in &mut file.methods {
        if let Some(owner) = method.owner_type.as_deref() {
            if matches!(method.name.as_str(), "execute" | "handle") {
                if let Some(msg) = handler_type_to_msg.get(owner) {
                    method.inferred_role = NodeRole::Handler;
                    file.bus_handlers
                        .entry(msg.clone())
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
        let owner_fields = method
            .owner_type
            .as_deref()
            .and_then(|o| type_fields.get(o));

        for call in &method.calls {
            if !matches!(call.method_name.as_str(), "execute" | "publish") {
                continue;
            }
            let Some(ref msg_type) = call.first_arg_constructed_type else {
                continue;
            };
            let Some(receiver) = call.receiver_chain.first() else {
                continue;
            };

            let resolved_type = method
                .local_var_types
                .get(receiver)
                .map(String::as_str)
                .or_else(|| {
                    owner_fields.and_then(|fields| fields.get(receiver).map(String::as_str))
                });

            let is_bus = resolved_type.is_some_and(|t| {
                matches!(t, "QueryBus" | "CommandBus" | "EventBus") || t.ends_with("Bus")
            }) || receiver.to_ascii_lowercase().ends_with("bus");

            if is_bus {
                file.bus_dispatches.push(ExtractedBusDispatch {
                    caller_node_id: method.node_id.clone(),
                    message_type_name: msg_type.clone(),
                    call_site_line: call.call_site_line,
                });
            }
        }
    }
}

fn extract_cqrs_interface_arg(base: &str) -> Option<String> {
    let trimmed = base.trim();
    if !(trimmed.starts_with("IQueryHandler<")
        || trimmed.starts_with("ICommandHandler<")
        || trimmed.starts_with("IEventHandler<"))
    {
        return None;
    }
    let open = trimmed.find('<')?;
    let close = trimmed.rfind('>')?;
    if close <= open {
        return None;
    }
    let first = trimmed[open + 1..close].split(',').next()?.trim();
    if first.is_empty() {
        None
    } else {
        Some(first.to_string())
    }
}

fn infer_nest_roles(file: &mut ExtractedFile) {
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
            || owner.fields.iter().any(|f| {
                matches!(
                    f.type_name.as_str(),
                    "PrismaService" | "DataSource" | "EntityManager" | "Connection"
                ) || f.raw_type.contains("Repository<")
                    || f.raw_type.contains("InjectRepository")
            });

        if is_data_access {
            method.inferred_role = NodeRole::DataAccess;
            continue;
        }

        let is_middleware = owner.base_types.iter().any(|b| {
            matches!(
                b.as_str(),
                "CanActivate" | "NestInterceptor" | "PipeTransform" | "NestMiddleware"
            )
        });
        if is_middleware {
            method.inferred_role = NodeRole::Middleware;
            continue;
        }

        let is_injectable = owner
            .decorators_or_attrs
            .iter()
            .any(|d| decorator_name(d) == "Injectable");
        if is_injectable {
            method.inferred_role = NodeRole::Service;
        }
    }
}

fn extract_api_tag(decs: &[String]) -> Option<String> {
    for dec in decs {
        if decorator_name(dec) == "ApiTags" {
            if let Some(inner) = decorator_args_inner(dec) {
                if let Some(first) = inner.split(',').next().and_then(extract_string_literal) {
                    return Some(first);
                }
            }
        }
    }
    None
}

fn extract_api_operation(decs: &[String]) -> (Option<String>, Option<String>, bool) {
    let mut summary = None;
    let mut description = None;
    let mut deprecated = false;
    for dec in decs {
        if decorator_name(dec) == "ApiOperation" {
            if let Some(inner) = decorator_args_inner(dec) {
                summary = extract_obj_string_prop(inner, "summary");
                description = extract_obj_string_prop(inner, "description");
                if inner.contains("deprecated: true") {
                    deprecated = true;
                }
            }
        }
    }
    (summary, description, deprecated)
}

fn extract_obj_string_prop(obj_inner: &str, key: &str) -> Option<String> {
    let needle = format!("{key}:");
    let pos = obj_inner.find(&needle)?;
    let rest = obj_inner[pos + needle.len()..].trim();
    let quote = rest.chars().next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let after = &rest[1..];
    let end = after.find(quote)?;
    Some(after[..end].to_string())
}

fn extract_api_response_type(decs: &[String]) -> Option<String> {
    for dec in decs {
        if matches!(
            decorator_name(dec),
            "ApiOkResponse" | "ApiCreatedResponse" | "ApiResponse"
        ) {
            if let Some(inner) = decorator_args_inner(dec) {
                if let Some(pos) = inner.find("type:") {
                    let after = inner[pos + "type:".len()..].trim();
                    let val = after.split([',', '}']).next().unwrap_or("").trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

fn unwrap_ts_response_type(raw: &str) -> Option<String> {
    let mut cur = raw.trim();
    if let Some(inner) = cur
        .strip_prefix("Promise<")
        .and_then(|s| s.strip_suffix('>'))
    {
        cur = inner.trim();
    }
    if cur.is_empty() || matches!(cur, "void" | "any" | "unknown" | "never") {
        None
    } else {
        Some(cur.to_string())
    }
}

fn build_nest_params_and_body(
    method: &ExtractedMethod,
) -> (Vec<EndpointParameter>, Option<RequestBodyMeta>) {
    let mut parameters = Vec::new();
    let mut request_body = None;

    for (idx, param) in method.inputs.iter().enumerate() {
        let attrs = method
            .param_attrs
            .get(idx)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let default_value = method.param_defaults.get(idx).cloned().flatten();
        let base_type = param.type_name.trim();

        let mut handled = false;
        for dec in attrs {
            let dname = decorator_name(dec);
            let arg_str = decorator_args_inner(dec).and_then(extract_string_literal);
            match dname {
                "Param" => {
                    let ext_name = arg_str.unwrap_or_else(|| param.name.clone());
                    parameters.push(EndpointParameter {
                        name: ext_name,
                        code_param_name: param.name.clone(),
                        location: ParamLocation::Path,
                        type_name: base_type.to_string(),
                        required: true,
                        default_value: default_value.clone(),
                        description: None,
                        constraints: Vec::new(),
                    });
                    handled = true;
                    break;
                }
                "Query" => {
                    let ext_name = arg_str.unwrap_or_else(|| param.name.clone());
                    parameters.push(EndpointParameter {
                        name: ext_name,
                        code_param_name: param.name.clone(),
                        location: ParamLocation::Query,
                        type_name: base_type.to_string(),
                        required: !param.is_optional,
                        default_value: default_value.clone(),
                        description: None,
                        constraints: Vec::new(),
                    });
                    handled = true;
                    break;
                }
                "Headers" => {
                    let ext_name = arg_str.unwrap_or_else(|| param.name.clone());
                    parameters.push(EndpointParameter {
                        name: ext_name,
                        code_param_name: param.name.clone(),
                        location: ParamLocation::Header,
                        type_name: base_type.to_string(),
                        required: !param.is_optional,
                        default_value: default_value.clone(),
                        description: None,
                        constraints: Vec::new(),
                    });
                    handled = true;
                    break;
                }
                "Body" => {
                    request_body = Some(RequestBodyMeta {
                        content_type: "application/json".to_string(),
                        dto_type_name: Some(base_type.to_string()),
                        code_param_name: Some(param.name.clone()),
                        required: !param.is_optional,
                        json_schema: None,
                        sample_json: None,
                    });
                    handled = true;
                    break;
                }
                "UploadedFile" | "UploadedFiles" => {
                    request_body = Some(RequestBodyMeta {
                        content_type: "multipart/form-data".to_string(),
                        dto_type_name: Some(base_type.to_string()),
                        code_param_name: Some(param.name.clone()),
                        required: !param.is_optional,
                        json_schema: None,
                        sample_json: None,
                    });
                    handled = true;
                    break;
                }
                "Req" | "Request" | "Res" | "Response" | "CurrentUser" => {
                    handled = true;
                    break;
                }
                _ => {}
            }
        }
        let _ = handled;
    }

    (parameters, request_body)
}
