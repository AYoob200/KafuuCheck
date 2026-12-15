//! Tree-sitter C# language extractor (`LanguageExtractor` implementation).

use crate::error::{KafuuError, KafuuResult};
use crate::model::{FunctionNode, NodeRole, ParamInfo};
use crate::parser::{
    ExtractedCallSite, ExtractedField, ExtractedFile, ExtractedMethod, ExtractedType,
    LanguageExtractor, SourceLanguage, TypeKind,
};
use std::collections::HashMap;
use tree_sitter::{Node, Parser, Query};

const CSHARP_QUERY_SRC: &str = include_str!("../../queries/languages/csharp.scm");

/// Tree-sitter based C# language extractor.
pub struct CSharpLanguageExtractor {
    language: tree_sitter::Language,
}

impl CSharpLanguageExtractor {
    /// Creates a new `CSharpLanguageExtractor` and validates the embedded `csharp.scm` query.
    pub fn new() -> KafuuResult<Self> {
        let language: tree_sitter::Language = tree_sitter_c_sharp::LANGUAGE.into();
        Query::new(&language, CSHARP_QUERY_SRC).map_err(|e| KafuuError::Parser {
            file: "queries/languages/csharp.scm".to_string(),
            reason: format!("invalid Tree-sitter C# query: {e}"),
        })?;
        Ok(Self { language })
    }
}

/// Simplifies a C# type expression by unwrapping `Task<T>` / `ValueTask<T>` / `ActionResult<T>`,
/// stripping nullable `?`, and stripping leading namespace qualifiers.
pub fn simplify_csharp_type(raw: &str) -> String {
    let mut current = raw.trim();
    loop {
        current = current.trim().trim_end_matches('?').trim();
        if let Some(inner) = unwrap_generic_wrapper(current, "Task")
            .or_else(|| unwrap_generic_wrapper(current, "ValueTask"))
            .or_else(|| unwrap_generic_wrapper(current, "ActionResult"))
        {
            current = inner;
        } else {
            break;
        }
    }

    if let Some(idx) = current.find('<') {
        let base = current[..idx].trim();
        let simple_base = strip_namespace(base);
        format!("{simple_base}{}", &current[idx..])
    } else {
        strip_namespace(current).to_string()
    }
}

fn unwrap_generic_wrapper<'a>(ty: &'a str, wrapper: &str) -> Option<&'a str> {
    let stripped = strip_namespace(ty);
    let rest = stripped.strip_prefix(wrapper)?.trim();
    if rest.starts_with('<') && rest.ends_with('>') && rest.len() >= 2 {
        Some(rest[1..rest.len() - 1].trim())
    } else {
        None
    }
}

fn strip_namespace(ty: &str) -> &str {
    let before_generic = ty.split('<').next().unwrap_or(ty);
    if let Some(dot_idx) = before_generic.rfind('.') {
        &ty[dot_idx + 1..]
    } else {
        ty
    }
}

impl LanguageExtractor for CSharpLanguageExtractor {
    fn language(&self) -> SourceLanguage {
        SourceLanguage::CSharp
    }

    fn extract_file(&self, rel_path: &str, source: &str) -> KafuuResult<ExtractedFile> {
        let mut parser = Parser::new();
        parser
            .set_language(&self.language)
            .map_err(|e| KafuuError::Parser {
                file: rel_path.to_string(),
                reason: format!("failed to set C# language on parser: {e}"),
            })?;

        let tree = parser
            .parse(source, None)
            .ok_or_else(|| KafuuError::Parser {
                file: rel_path.to_string(),
                reason: "Tree-sitter returned no syntax tree".to_string(),
            })?;

        let _query =
            Query::new(&self.language, CSHARP_QUERY_SRC).map_err(|e| KafuuError::Parser {
                file: rel_path.to_string(),
                reason: format!("query compile error: {e}"),
            })?;

        let bytes = source.as_bytes();
        let mut imports = Vec::new();
        let mut namespace_or_module = None;
        collect_file_header(
            tree.root_node(),
            bytes,
            &mut imports,
            &mut namespace_or_module,
        );

        let mut types = Vec::new();
        let mut methods = Vec::new();
        collect_types_and_methods(
            tree.root_node(),
            bytes,
            rel_path,
            namespace_or_module.as_deref(),
            &mut types,
            &mut methods,
        );

        Ok(ExtractedFile {
            rel_path: rel_path.to_string(),
            language: SourceLanguage::CSharp,
            namespace_or_module,
            imports,
            types,
            methods,
            raw_endpoints: Vec::new(),
            bus_dispatches: Vec::new(),
            bus_handlers: HashMap::new(),
        })
    }
}

fn collect_file_header(
    node: Node<'_>,
    bytes: &[u8],
    imports: &mut Vec<String>,
    namespace_or_module: &mut Option<String>,
) {
    match node.kind() {
        "using_directive" => {
            let text = node_text(node, bytes);
            let cleaned = text
                .trim_start_matches("using")
                .trim_end_matches(';')
                .trim()
                .to_string();
            if !cleaned.is_empty() && !imports.contains(&cleaned) {
                imports.push(cleaned);
            }
        }
        "file_scoped_namespace_declaration" | "namespace_declaration"
            if namespace_or_module.is_none() =>
        {
            if let Some(name_node) = node.child_by_field_name("name") {
                let ns = node_text(name_node, bytes).trim().to_string();
                if !ns.is_empty() {
                    *namespace_or_module = Some(ns);
                }
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_file_header(child, bytes, imports, namespace_or_module);
    }
}

fn node_text<'a>(node: Node<'a>, bytes: &'a [u8]) -> &'a str {
    node.utf8_text(bytes).unwrap_or("")
}

fn collect_types_and_methods(
    node: Node<'_>,
    bytes: &[u8],
    rel_path: &str,
    current_ns: Option<&str>,
    types: &mut Vec<ExtractedType>,
    methods: &mut Vec<ExtractedMethod>,
) {
    let mut ns = current_ns.map(str::to_string);
    if matches!(
        node.kind(),
        "file_scoped_namespace_declaration" | "namespace_declaration"
    ) {
        if let Some(name_node) = node.child_by_field_name("name") {
            let text = node_text(name_node, bytes).trim().to_string();
            if !text.is_empty() {
                ns = Some(text);
            }
        }
    }

    let type_kind = match node.kind() {
        "class_declaration" => Some(TypeKind::Class),
        "interface_declaration" => Some(TypeKind::Interface),
        "struct_declaration" => Some(TypeKind::Struct),
        "record_declaration" => Some(TypeKind::Record),
        _ => None,
    };

    if let Some(kind) = type_kind {
        let type_name = node
            .child_by_field_name("name")
            .map(|n| node_text(n, bytes).trim().to_string())
            .unwrap_or_default();

        if !type_name.is_empty() {
            let decorators_or_attrs = extract_attributes(node, bytes);
            let base_types = extract_base_types(node, bytes);
            let mut fields = Vec::new();

            // C# 12 primary constructor / positional record parameter list
            if let Some(param_list) = find_direct_child_by_kind(node, "parameter_list") {
                for param in extract_params(param_list, bytes) {
                    fields.push(ExtractedField {
                        name: param.name,
                        type_name: simplify_base_identifier(&param.type_name),
                        raw_type: param.type_name,
                    });
                }
            }

            if let Some(body) = node.child_by_field_name("body") {
                let mut ctor_param_types: HashMap<String, String> = HashMap::new();
                let mut cursor = body.walk();
                for member in body.named_children(&mut cursor) {
                    match member.kind() {
                        "field_declaration" => {
                            extract_field_declaration(member, bytes, &mut fields);
                        }
                        "property_declaration" => {
                            extract_property_declaration(member, bytes, &mut fields);
                        }
                        "constructor_declaration" => {
                            extract_constructor_di(
                                member,
                                bytes,
                                &mut ctor_param_types,
                                &mut fields,
                            );
                        }
                        "method_declaration" => {
                            if let Some(method) = extract_method_declaration(
                                member,
                                bytes,
                                rel_path,
                                &type_name,
                                ns.as_deref(),
                            ) {
                                methods.push(method);
                            }
                        }
                        _ => {}
                    }
                }
            }

            types.push(ExtractedType {
                name: type_name,
                namespace_or_module: ns.clone(),
                kind,
                base_types,
                decorators_or_attrs,
                fields,
                line: node.start_position().row + 1,
            });
        }
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect_types_and_methods(child, bytes, rel_path, ns.as_deref(), types, methods);
    }
}

fn find_direct_child_by_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|child| child.kind() == kind);
    found
}

fn extract_attributes(node: Node<'_>, bytes: &[u8]) -> Vec<String> {
    let mut attrs = Vec::new();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "attribute_list" {
            let mut attr_cursor = child.walk();
            for attr in child.named_children(&mut attr_cursor) {
                if attr.kind() == "attribute" {
                    let text = node_text(attr, bytes).trim().to_string();
                    if !text.is_empty() {
                        attrs.push(text);
                    }
                }
            }
        }
    }
    attrs
}

fn extract_base_types(node: Node<'_>, bytes: &[u8]) -> Vec<String> {
    let mut bases = Vec::new();
    let Some(base_list) = find_direct_child_by_kind(node, "base_list") else {
        return bases;
    };
    let mut cursor = base_list.walk();
    for child in base_list.named_children(&mut cursor) {
        let text = node_text(child, bytes).trim().to_string();
        if !text.is_empty() {
            bases.push(text);
        }
    }
    bases
}

fn simplify_base_identifier(raw: &str) -> String {
    let simplified = simplify_csharp_type(raw);
    simplified
        .split('<')
        .next()
        .unwrap_or(&simplified)
        .trim()
        .to_string()
}

fn extract_field_declaration(node: Node<'_>, bytes: &[u8], fields: &mut Vec<ExtractedField>) {
    let Some(var_decl) = find_direct_child_by_kind(node, "variable_declaration") else {
        return;
    };
    let raw_type = var_decl
        .child_by_field_name("type")
        .map(|n| node_text(n, bytes).trim().to_string())
        .unwrap_or_default();
    if raw_type.is_empty() {
        return;
    }

    let mut cursor = var_decl.walk();
    for child in var_decl.named_children(&mut cursor) {
        if child.kind() == "variable_declarator" {
            if let Some(name_node) = child.child_by_field_name("name") {
                let name = node_text(name_node, bytes).trim().to_string();
                if !name.is_empty() {
                    fields.push(ExtractedField {
                        name,
                        type_name: simplify_base_identifier(&raw_type),
                        raw_type: raw_type.clone(),
                    });
                }
            }
        }
    }
}

fn extract_property_declaration(node: Node<'_>, bytes: &[u8], fields: &mut Vec<ExtractedField>) {
    let raw_type = node
        .child_by_field_name("type")
        .map(|n| node_text(n, bytes).trim().to_string())
        .unwrap_or_default();
    let name = node
        .child_by_field_name("name")
        .map(|n| node_text(n, bytes).trim().to_string())
        .unwrap_or_default();

    if !raw_type.is_empty() && !name.is_empty() {
        fields.push(ExtractedField {
            name,
            type_name: simplify_base_identifier(&raw_type),
            raw_type,
        });
    }
}

fn extract_constructor_di(
    node: Node<'_>,
    bytes: &[u8],
    ctor_param_types: &mut HashMap<String, String>,
    fields: &mut Vec<ExtractedField>,
) {
    if let Some(param_list) = node.child_by_field_name("parameters") {
        for param in extract_params(param_list, bytes) {
            ctor_param_types.insert(param.name, param.type_name);
        }
    }

    let Some(body) = node.child_by_field_name("body") else {
        return;
    };
    scan_constructor_assignments(body, bytes, ctor_param_types, fields);
}

fn scan_constructor_assignments(
    node: Node<'_>,
    bytes: &[u8],
    ctor_param_types: &HashMap<String, String>,
    fields: &mut Vec<ExtractedField>,
) {
    if node.kind() == "assignment_expression" {
        if let (Some(left), Some(right)) = (
            node.child_by_field_name("left"),
            node.child_by_field_name("right"),
        ) {
            let lhs = node_text(left, bytes)
                .trim()
                .trim_start_matches("this.")
                .trim();
            let rhs = node_text(right, bytes).trim();
            if let Some(param_ty) = ctor_param_types.get(rhs) {
                let simple = simplify_base_identifier(param_ty);
                if let Some(existing) = fields.iter_mut().find(|f| f.name == lhs) {
                    existing.type_name = simple;
                    existing.raw_type = param_ty.clone();
                } else {
                    fields.push(ExtractedField {
                        name: lhs.to_string(),
                        type_name: simple,
                        raw_type: param_ty.clone(),
                    });
                }
            }
        }
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        scan_constructor_assignments(child, bytes, ctor_param_types, fields);
    }
}

/// Extracts `ParamInfo` entries from a C# `parameter_list` node.
pub fn extract_params(param_list: Node<'_>, bytes: &[u8]) -> Vec<ParamInfo> {
    let mut params = Vec::new();
    let mut cursor = param_list.walk();
    for child in param_list.named_children(&mut cursor) {
        if child.kind() != "parameter" {
            continue;
        }
        let name = child
            .child_by_field_name("name")
            .map(|n| node_text(n, bytes).trim().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }

        let mut is_variadic = false;
        let mut has_equals = false;
        let mut p_cursor = child.walk();
        for sub in child.children(&mut p_cursor) {
            let text = node_text(sub, bytes).trim();
            if text == "params" {
                is_variadic = true;
            }
            if text == "=" || sub.kind() == "equals_value_clause" {
                has_equals = true;
            }
        }

        let is_optional = has_equals || child.child_by_field_name("default_value").is_some();
        let raw_type = child
            .child_by_field_name("type")
            .map(|n| node_text(n, bytes).trim().to_string())
            .unwrap_or_else(|| "object".to_string());
        let type_name = raw_type.trim_end_matches('?').trim().to_string();

        params.push(ParamInfo {
            name,
            type_name,
            is_optional,
            is_variadic,
        });
    }
    params
}

fn extract_method_declaration(
    node: Node<'_>,
    bytes: &[u8],
    rel_path: &str,
    owner_type: &str,
    namespace_or_module: Option<&str>,
) -> Option<ExtractedMethod> {
    let name = node
        .child_by_field_name("name")
        .map(|n| node_text(n, bytes).trim().to_string())?;
    if name.is_empty() {
        return None;
    }

    let decorators_or_attrs = extract_attributes(node, bytes);
    let return_type = node
        .child_by_field_name("returns")
        .or_else(|| node.child_by_field_name("type"))
        .map(|n| node_text(n, bytes).trim().to_string());

    let mut has_async_modifier = false;
    let mut mod_cursor = node.walk();
    for child in node.children(&mut mod_cursor) {
        if child.kind() == "modifier" && node_text(child, bytes).trim() == "async" {
            has_async_modifier = true;
        }
    }
    let is_async = has_async_modifier
        || return_type.as_deref().is_some_and(|rt| {
            let clean = rt.trim();
            clean.starts_with("Task") || clean.starts_with("ValueTask")
        });

    let inputs = node
        .child_by_field_name("parameters")
        .map(|pl| extract_params(pl, bytes))
        .unwrap_or_default();

    let node_id = FunctionNode::build_id(rel_path, Some(owner_type), &name, &inputs);

    let mut local_var_types = HashMap::new();
    let mut calls = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        scan_method_body(body, bytes, &mut local_var_types, &mut calls);
    }

    Some(ExtractedMethod {
        node_id,
        name,
        owner_type: Some(owner_type.to_string()),
        namespace_or_module: namespace_or_module.map(str::to_string),
        line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_async,
        inputs,
        return_type: return_type.map(|rt| simplify_csharp_type(&rt)),
        decorators_or_attrs,
        local_var_types,
        calls,
        inferred_role: NodeRole::Utility,
    })
}

/// Scans a C# block or expression body for local variable types and invocation call sites.
pub fn scan_method_body(
    node: Node<'_>,
    bytes: &[u8],
    local_var_types: &mut HashMap<String, String>,
    calls: &mut Vec<ExtractedCallSite>,
) {
    match node.kind() {
        "local_declaration_statement" => {
            if let Some(var_decl) = find_direct_child_by_kind(node, "variable_declaration") {
                let declared_type = var_decl
                    .child_by_field_name("type")
                    .map(|n| node_text(n, bytes).trim().to_string())
                    .unwrap_or_default();

                let mut cursor = var_decl.walk();
                for child in var_decl.named_children(&mut cursor) {
                    if child.kind() != "variable_declarator" {
                        continue;
                    }
                    let var_name = child
                        .child_by_field_name("name")
                        .map(|n| node_text(n, bytes).trim().to_string())
                        .unwrap_or_default();
                    if var_name.is_empty() {
                        continue;
                    }

                    if !declared_type.is_empty() && declared_type != "var" {
                        local_var_types.insert(var_name, simplify_base_identifier(&declared_type));
                    } else if let Some(init_type) = find_object_creation_type(child, bytes) {
                        local_var_types.insert(var_name, init_type);
                    }
                }
            }
        }
        "invocation_expression" => {
            if let Some(call) = extract_invocation(node, bytes, local_var_types) {
                calls.push(call);
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        scan_method_body(child, bytes, local_var_types, calls);
    }
}

fn find_object_creation_type(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    if node.kind() == "object_creation_expression" {
        if let Some(ty) = node.child_by_field_name("type") {
            return Some(simplify_base_identifier(node_text(ty, bytes)));
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(found) = find_object_creation_type(child, bytes) {
            return Some(found);
        }
    }
    None
}

fn extract_invocation(
    node: Node<'_>,
    bytes: &[u8],
    local_var_types: &HashMap<String, String>,
) -> Option<ExtractedCallSite> {
    let function = node.child_by_field_name("function")?;
    let mut chain = Vec::new();
    flatten_member_access(function, bytes, &mut chain);

    let method_name = chain.pop()?;
    let receiver_chain: Vec<String> = chain.into_iter().filter(|seg| seg != "this").collect();

    let mut arg_count = 0;
    let mut first_arg_constructed_type = None;
    if let Some(arg_list) = node.child_by_field_name("arguments") {
        let mut cursor = arg_list.walk();
        for arg in arg_list.named_children(&mut cursor) {
            if arg.kind() == "argument" {
                if arg_count == 0 {
                    first_arg_constructed_type =
                        find_object_creation_type(arg, bytes).or_else(|| {
                            let ident = node_text(arg, bytes).trim();
                            local_var_types.get(ident).cloned()
                        });
                }
                arg_count += 1;
            }
        }
    }

    Some(ExtractedCallSite {
        receiver_chain,
        method_name,
        arg_count,
        first_arg_constructed_type,
        call_site_line: node.start_position().row + 1,
    })
}

fn flatten_member_access(node: Node<'_>, bytes: &[u8], out: &mut Vec<String>) {
    match node.kind() {
        "member_access_expression" => {
            if let Some(expr) = node.child_by_field_name("expression") {
                flatten_member_access(expr, bytes, out);
            }
            if let Some(name) = node.child_by_field_name("name") {
                let text = node_text(name, bytes).trim().to_string();
                if !text.is_empty() {
                    out.push(text);
                }
            }
        }
        "generic_name" => {
            if let Some(name) = node.named_child(0) {
                let text = node_text(name, bytes).trim().to_string();
                if !text.is_empty() {
                    out.push(text);
                }
            }
        }
        _ => {
            let text = node_text(node, bytes).trim().to_string();
            if !text.is_empty() {
                out.push(text);
            }
        }
    }
}
