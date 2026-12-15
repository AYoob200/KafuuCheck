//! Tree-sitter TypeScript language extractor (`LanguageExtractor` implementation).

use crate::error::{KafuuError, KafuuResult};
use crate::model::{FunctionNode, NodeRole, ParamInfo};
use crate::parser::{
    ExtractedCallSite, ExtractedField, ExtractedFile, ExtractedMethod, ExtractedType,
    LanguageExtractor, SourceLanguage, TypeKind,
};
use std::collections::HashMap;
use tree_sitter::{Node, Parser, Query};

const TS_QUERY_SRC: &str = include_str!("../../queries/languages/typescript.scm");

/// Tree-sitter based TypeScript language extractor.
pub struct TypeScriptLanguageExtractor {
    language: tree_sitter::Language,
}

impl TypeScriptLanguageExtractor {
    /// Creates a new `TypeScriptLanguageExtractor` and validates `typescript.scm`.
    pub fn new() -> KafuuResult<Self> {
        let language: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
        Query::new(&language, TS_QUERY_SRC).map_err(|e| KafuuError::Parser {
            file: "queries/languages/typescript.scm".to_string(),
            reason: format!("invalid Tree-sitter TypeScript query: {e}"),
        })?;
        Ok(Self { language })
    }
}

/// Simplifies a TypeScript type expression by unwrapping `Promise<T>` / `Observable<T>`
/// and stripping `| undefined` or `| null` union suffixes.
pub fn simplify_ts_type(raw: &str) -> String {
    let mut current = raw.trim();
    loop {
        current = strip_nullish_union(current).trim();
        if let Some(inner) = unwrap_ts_generic(current, "Promise")
            .or_else(|| unwrap_ts_generic(current, "Observable"))
        {
            current = inner;
        } else {
            break;
        }
    }
    current.to_string()
}

fn unwrap_ts_generic<'a>(ty: &'a str, wrapper: &str) -> Option<&'a str> {
    let rest = ty.strip_prefix(wrapper)?.trim();
    if rest.starts_with('<') && rest.ends_with('>') && rest.len() >= 2 {
        Some(rest[1..rest.len() - 1].trim())
    } else {
        None
    }
}

fn strip_nullish_union(ty: &str) -> &str {
    for part in ty.split('|') {
        let trimmed = part.trim();
        if !matches!(trimmed, "undefined" | "null" | "void") && !trimmed.is_empty() {
            return trimmed;
        }
    }
    ty
}

fn simplify_ts_base_identifier(raw: &str) -> String {
    let simplified = simplify_ts_type(raw);
    simplified
        .split('<')
        .next()
        .unwrap_or(&simplified)
        .trim()
        .to_string()
}

impl LanguageExtractor for TypeScriptLanguageExtractor {
    fn language(&self) -> SourceLanguage {
        SourceLanguage::TypeScript
    }

    fn extract_file(&self, rel_path: &str, source: &str) -> KafuuResult<ExtractedFile> {
        let mut parser = Parser::new();
        parser
            .set_language(&self.language)
            .map_err(|e| KafuuError::Parser {
                file: rel_path.to_string(),
                reason: format!("failed to set TypeScript language on parser: {e}"),
            })?;

        let tree = parser
            .parse(source, None)
            .ok_or_else(|| KafuuError::Parser {
                file: rel_path.to_string(),
                reason: "Tree-sitter returned no syntax tree".to_string(),
            })?;

        let _query = Query::new(&self.language, TS_QUERY_SRC).map_err(|e| KafuuError::Parser {
            file: rel_path.to_string(),
            reason: format!("query compile error: {e}"),
        })?;

        let bytes = source.as_bytes();
        let mut imports = Vec::new();
        let mut types = Vec::new();
        let mut methods = Vec::new();

        walk_program(
            tree.root_node(),
            bytes,
            rel_path,
            &[],
            &mut imports,
            &mut types,
            &mut methods,
        );

        Ok(ExtractedFile {
            rel_path: rel_path.to_string(),
            language: SourceLanguage::TypeScript,
            namespace_or_module: None,
            imports,
            types,
            methods,
            raw_endpoints: Vec::new(),
            bus_dispatches: Vec::new(),
            bus_handlers: HashMap::new(),
        })
    }
}

fn node_text<'a>(node: Node<'a>, bytes: &'a [u8]) -> &'a str {
    node.utf8_text(bytes).unwrap_or("")
}

fn walk_program(
    node: Node<'_>,
    bytes: &[u8],
    rel_path: &str,
    inherited_decorators: &[String],
    imports: &mut Vec<String>,
    types: &mut Vec<ExtractedType>,
    methods: &mut Vec<ExtractedMethod>,
) {
    match node.kind() {
        "import_statement" => {
            extract_import_statement(node, bytes, imports);
            return;
        }
        "export_statement" => {
            let mut export_decorators = inherited_decorators.to_vec();
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if child.kind() == "decorator" {
                    export_decorators.push(clean_decorator_text(node_text(child, bytes)));
                }
            }
            let mut cursor2 = node.walk();
            for child in node.named_children(&mut cursor2) {
                if child.kind() != "decorator" {
                    walk_program(
                        child,
                        bytes,
                        rel_path,
                        &export_decorators,
                        imports,
                        types,
                        methods,
                    );
                }
            }
            return;
        }
        "class_declaration" | "abstract_class_declaration" | "interface_declaration" => {
            extract_type_declaration(node, bytes, rel_path, inherited_decorators, types, methods);
            return;
        }
        "function_declaration" => {
            if let Some(method) = extract_function_declaration(node, bytes, rel_path) {
                methods.push(method);
            }
            return;
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk_program(child, bytes, rel_path, &[], imports, types, methods);
    }
}

fn clean_decorator_text(raw: &str) -> String {
    raw.trim().trim_start_matches('@').trim().to_string()
}

fn extract_import_statement(node: Node<'_>, bytes: &[u8], imports: &mut Vec<String>) {
    if let Some(source_node) = node.child_by_field_name("source") {
        let mod_spec = node_text(source_node, bytes)
            .trim()
            .trim_matches(&['\'', '"'][..])
            .to_string();
        if !mod_spec.is_empty() && !imports.contains(&mod_spec) {
            imports.push(mod_spec);
        }
    }
}

fn extract_type_declaration(
    node: Node<'_>,
    bytes: &[u8],
    rel_path: &str,
    inherited_decorators: &[String],
    types: &mut Vec<ExtractedType>,
    methods: &mut Vec<ExtractedMethod>,
) {
    let kind = if node.kind() == "interface_declaration" {
        TypeKind::Interface
    } else {
        TypeKind::Class
    };

    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    let name = node_text(name_node, bytes).trim().to_string();
    if name.is_empty() {
        return;
    }

    let mut decorators_or_attrs = inherited_decorators.to_vec();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "decorator" {
            let dec = clean_decorator_text(node_text(child, bytes));
            if !decorators_or_attrs.contains(&dec) {
                decorators_or_attrs.push(dec);
            }
        }
    }

    let mut base_types = Vec::new();
    let mut c2 = node.walk();
    for child in node.named_children(&mut c2) {
        if child.kind() == "class_heritage" {
            let mut hc = child.walk();
            for clause in child.named_children(&mut hc) {
                if matches!(clause.kind(), "extends_clause" | "implements_clause") {
                    let mut cc = clause.walk();
                    for item in clause.named_children(&mut cc) {
                        let text = node_text(item, bytes).trim().to_string();
                        if !text.is_empty()
                            && !text.starts_with("extends")
                            && !text.starts_with("implements")
                        {
                            base_types.push(text);
                        }
                    }
                }
            }
        }
    }

    let mut fields = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        let mut pending_decorators: Vec<String> = Vec::new();
        let mut bc = body.walk();
        for member in body.named_children(&mut bc) {
            match member.kind() {
                "decorator" => {
                    pending_decorators.push(clean_decorator_text(node_text(member, bytes)));
                }
                "public_field_definition" | "property_signature" => {
                    pending_decorators.clear();
                    extract_ts_field(member, bytes, &mut fields);
                }
                "method_definition" => {
                    let method_name = member
                        .child_by_field_name("name")
                        .map(|n| node_text(n, bytes).trim().to_string())
                        .unwrap_or_default();
                    if method_name == "constructor" {
                        pending_decorators.clear();
                        extract_ts_constructor_di(member, bytes, &mut fields);
                    } else if let Some(method) =
                        extract_ts_method(member, bytes, rel_path, &name, &pending_decorators)
                    {
                        pending_decorators.clear();
                        methods.push(method);
                    } else {
                        pending_decorators.clear();
                    }
                }
                _ => {
                    pending_decorators.clear();
                }
            }
        }
    }

    types.push(ExtractedType {
        name,
        namespace_or_module: None,
        kind,
        base_types,
        decorators_or_attrs,
        fields,
        line: node.start_position().row + 1,
        doc_summary: None,
        enum_values: Vec::new(),
    });
}

fn extract_ts_field(node: Node<'_>, bytes: &[u8], fields: &mut Vec<ExtractedField>) {
    let name = node
        .child_by_field_name("name")
        .map(|n| node_text(n, bytes).trim().to_string())
        .unwrap_or_default();
    if name.is_empty() {
        return;
    }

    let raw_type = extract_type_annotation(node, bytes).unwrap_or_else(|| "any".to_string());
    fields.push(ExtractedField {
        name,
        type_name: simplify_ts_base_identifier(&raw_type),
        raw_type,
        json_name_override: None,
        is_nullable: false,
        is_optional: false,
        default_value: None,
        decorators_or_attrs: Vec::new(),
        constraints: Vec::new(),
        is_public_dto_member: false,
    });
}

fn extract_ts_constructor_di(node: Node<'_>, bytes: &[u8], fields: &mut Vec<ExtractedField>) {
    let Some(params_node) = node.child_by_field_name("parameters") else {
        return;
    };
    let mut cursor = params_node.walk();
    for param in params_node.named_children(&mut cursor) {
        if !matches!(param.kind(), "required_parameter" | "optional_parameter") {
            continue;
        }
        let text = node_text(param, bytes);
        let mut has_di_marker = false;
        let mut pc = param.walk();
        for sub in param.children(&mut pc) {
            if sub.kind() == "accessibility_modifier"
                || sub.kind() == "decorator"
                || node_text(sub, bytes).trim() == "readonly"
            {
                has_di_marker = true;
            }
        }
        if !has_di_marker && !text.contains("@Inject") {
            continue;
        }

        let name = param
            .child_by_field_name("pattern")
            .map(|n| node_text(n, bytes).trim().to_string())
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }

        let raw_type = extract_type_annotation(param, bytes).unwrap_or_else(|| "any".to_string());
        fields.push(ExtractedField {
            name,
            type_name: simplify_ts_base_identifier(&raw_type),
            raw_type,
            json_name_override: None,
            is_nullable: false,
            is_optional: false,
            default_value: None,
            decorators_or_attrs: Vec::new(),
            constraints: Vec::new(),
            is_public_dto_member: false,
        });
    }
}

fn extract_type_annotation(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    let found = node
        .named_children(&mut cursor)
        .find(|c| c.kind() == "type_annotation");
    let ann = found?;
    let raw = node_text(ann, bytes).trim().trim_start_matches(':').trim();
    if raw.is_empty() {
        None
    } else {
        Some(raw.to_string())
    }
}

fn extract_ts_params(param_list: Node<'_>, bytes: &[u8]) -> Vec<ParamInfo> {
    let mut params = Vec::new();
    let mut cursor = param_list.walk();
    for child in param_list.named_children(&mut cursor) {
        if !matches!(
            child.kind(),
            "required_parameter" | "optional_parameter" | "rest_parameter"
        ) {
            continue;
        }
        let is_variadic = child.kind() == "rest_parameter";
        let is_optional =
            child.kind() == "optional_parameter" || child.child_by_field_name("value").is_some();

        let name = child
            .child_by_field_name("pattern")
            .or_else(|| child.named_child(0))
            .map(|n| {
                node_text(n, bytes)
                    .trim()
                    .trim_start_matches("...")
                    .to_string()
            })
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }

        let type_name = extract_type_annotation(child, bytes).unwrap_or_else(|| "any".to_string());
        params.push(ParamInfo {
            name,
            type_name,
            is_optional,
            is_variadic,
        });
    }
    params
}

fn extract_ts_method(
    node: Node<'_>,
    bytes: &[u8],
    rel_path: &str,
    owner_type: &str,
    sibling_decorators: &[String],
) -> Option<ExtractedMethod> {
    let name = node
        .child_by_field_name("name")
        .map(|n| node_text(n, bytes).trim().to_string())?;
    if name.is_empty() {
        return None;
    }

    let mut decorators_or_attrs = sibling_decorators.to_vec();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "decorator" {
            let dec = clean_decorator_text(node_text(child, bytes));
            if !decorators_or_attrs.contains(&dec) {
                decorators_or_attrs.push(dec);
            }
        }
    }

    let return_type = node.child_by_field_name("return_type").map(|n| {
        node_text(n, bytes)
            .trim()
            .trim_start_matches(':')
            .trim()
            .to_string()
    });
    let is_async = node_text(node, bytes).trim_start().starts_with("async ")
        || return_type
            .as_deref()
            .is_some_and(|rt| rt.starts_with("Promise<"));

    let inputs = node
        .child_by_field_name("parameters")
        .map(|pl| extract_ts_params(pl, bytes))
        .unwrap_or_default();
    let node_id = FunctionNode::build_id(rel_path, Some(owner_type), &name, &inputs);

    let mut local_var_types = HashMap::new();
    let mut calls = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        scan_ts_body(body, bytes, &mut local_var_types, &mut calls);
    }

    let param_count = inputs.len();
    Some(ExtractedMethod {
        node_id,
        name,
        owner_type: Some(owner_type.to_string()),
        namespace_or_module: None,
        line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_async,
        inputs,
        return_type: return_type.as_deref().map(simplify_ts_type),
        decorators_or_attrs,
        local_var_types,
        calls,
        inferred_role: NodeRole::Utility,
        doc_summary: None,
        doc_description: None,
        raw_return_type: return_type,
        param_attrs: vec![Vec::new(); param_count],
        param_defaults: vec![None; param_count],
        local_flows: Vec::new(),
        return_flows: Vec::new(),
    })
}

fn extract_function_declaration(
    node: Node<'_>,
    bytes: &[u8],
    rel_path: &str,
) -> Option<ExtractedMethod> {
    let name = node
        .child_by_field_name("name")
        .map(|n| node_text(n, bytes).trim().to_string())?;
    if name.is_empty() {
        return None;
    }

    let return_type = node.child_by_field_name("return_type").map(|n| {
        node_text(n, bytes)
            .trim()
            .trim_start_matches(':')
            .trim()
            .to_string()
    });
    let is_async = node_text(node, bytes).trim_start().starts_with("async ");

    let inputs = node
        .child_by_field_name("parameters")
        .map(|pl| extract_ts_params(pl, bytes))
        .unwrap_or_default();
    let node_id = FunctionNode::build_id(rel_path, None, &name, &inputs);

    let mut local_var_types = HashMap::new();
    let mut calls = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        scan_ts_body(body, bytes, &mut local_var_types, &mut calls);
    }

    let param_count = inputs.len();
    Some(ExtractedMethod {
        node_id,
        name,
        owner_type: None,
        namespace_or_module: None,
        line: node.start_position().row + 1,
        end_line: node.end_position().row + 1,
        is_async,
        inputs,
        return_type: return_type.as_deref().map(simplify_ts_type),
        decorators_or_attrs: Vec::new(),
        local_var_types,
        calls,
        inferred_role: NodeRole::Utility,
        doc_summary: None,
        doc_description: None,
        raw_return_type: return_type,
        param_attrs: vec![Vec::new(); param_count],
        param_defaults: vec![None; param_count],
        local_flows: Vec::new(),
        return_flows: Vec::new(),
    })
}

fn scan_ts_body(
    node: Node<'_>,
    bytes: &[u8],
    local_var_types: &mut HashMap<String, String>,
    calls: &mut Vec<ExtractedCallSite>,
) {
    match node.kind() {
        "lexical_declaration" | "variable_declaration" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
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
                if let Some(ann) = extract_type_annotation(child, bytes) {
                    local_var_types.insert(var_name, simplify_ts_base_identifier(&ann));
                } else if let Some(val) = child.child_by_field_name("value") {
                    if let Some(ctor_ty) = find_new_expression_type(val, bytes) {
                        local_var_types.insert(var_name, ctor_ty);
                    }
                }
            }
        }
        "call_expression" => {
            if let Some(call) = extract_ts_call(node, bytes, local_var_types) {
                calls.push(call);
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        scan_ts_body(child, bytes, local_var_types, calls);
    }
}

fn find_new_expression_type(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    if node.kind() == "new_expression" {
        if let Some(ctor) = node.child_by_field_name("constructor") {
            return Some(simplify_ts_base_identifier(node_text(ctor, bytes)));
        }
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if let Some(found) = find_new_expression_type(child, bytes) {
            return Some(found);
        }
    }
    None
}

fn extract_ts_call(
    node: Node<'_>,
    bytes: &[u8],
    local_var_types: &HashMap<String, String>,
) -> Option<ExtractedCallSite> {
    let function = node.child_by_field_name("function")?;
    let mut chain = Vec::new();
    flatten_ts_member_expr(function, bytes, &mut chain);

    let method_name = chain.pop()?;
    let receiver_chain: Vec<String> = chain.into_iter().filter(|seg| seg != "this").collect();

    let mut arg_count = 0;
    let mut first_arg_constructed_type = None;
    if let Some(arg_list) = node.child_by_field_name("arguments") {
        let mut cursor = arg_list.walk();
        for arg in arg_list.named_children(&mut cursor) {
            if arg_count == 0 {
                first_arg_constructed_type = find_new_expression_type(arg, bytes).or_else(|| {
                    let ident = node_text(arg, bytes).trim();
                    local_var_types.get(ident).cloned()
                });
            }
            arg_count += 1;
        }
    }

    Some(ExtractedCallSite {
        receiver_chain,
        method_name,
        arg_count,
        first_arg_constructed_type,
        call_site_line: node.start_position().row + 1,
        args: Vec::new(),
    })
}

fn flatten_ts_member_expr(node: Node<'_>, bytes: &[u8], out: &mut Vec<String>) {
    if node.kind() == "member_expression" {
        if let Some(obj) = node.child_by_field_name("object") {
            flatten_ts_member_expr(obj, bytes, out);
        }
        if let Some(prop) = node.child_by_field_name("property") {
            let text = node_text(prop, bytes).trim().to_string();
            if !text.is_empty() {
                out.push(text);
            }
        }
    } else {
        let text = node_text(node, bytes).trim().to_string();
        if !text.is_empty() {
            out.push(text);
        }
    }
}
