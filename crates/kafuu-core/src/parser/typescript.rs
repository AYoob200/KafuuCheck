//! Tree-sitter TypeScript language extractor (`LanguageExtractor` implementation).

use crate::error::{KafuuError, KafuuResult};
use crate::model::{FieldConstraint, FunctionNode, NodeRole, ParamInfo};
use crate::parser::{
    ExtractedArg, ExtractedCallSite, ExtractedField, ExtractedFile, ExtractedMethod, ExtractedType,
    LanguageExtractor, LocalAssignFlow, ReturnFlow, SourceLanguage, TypeKind,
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
        "class_declaration"
        | "abstract_class_declaration"
        | "interface_declaration"
        | "enum_declaration" => {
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
    let kind = match node.kind() {
        "interface_declaration" => TypeKind::Interface,
        "enum_declaration" => TypeKind::Enum,
        _ => TypeKind::Class,
    };

    let Some(name_node) = node.child_by_field_name("name") else {
        return;
    };
    let name = node_text(name_node, bytes).trim().to_string();
    if name.is_empty() {
        return;
    }

    let doc_summary = extract_jsdoc_summary(node, bytes);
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
    let mut enum_values = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        let mut pending_decorators: Vec<String> = Vec::new();
        let mut bc = body.walk();
        for member in body.named_children(&mut bc) {
            match member.kind() {
                "decorator" => {
                    pending_decorators.push(clean_decorator_text(node_text(member, bytes)));
                }
                "enum_assignment" | "property_identifier" if kind == TypeKind::Enum => {
                    let val_name = member
                        .child_by_field_name("name")
                        .map(|n| node_text(n, bytes).trim().to_string())
                        .unwrap_or_else(|| node_text(member, bytes).trim().to_string());
                    if !val_name.is_empty() {
                        enum_values.push(val_name);
                    }
                }
                "public_field_definition" | "property_signature" => {
                    extract_ts_field(member, bytes, &pending_decorators, &mut fields);
                    pending_decorators.clear();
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
        doc_summary,
        enum_values,
    });
}

fn extract_jsdoc_summary(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let mut prev = node.prev_sibling();
    while let Some(sib) = prev {
        if sib.kind() == "decorator" {
            prev = sib.prev_sibling();
            continue;
        }
        if sib.kind() == "comment" {
            let text = node_text(sib, bytes).trim();
            if text.starts_with("/**") {
                let inner = text
                    .trim_start_matches("/**")
                    .trim_end_matches("*/")
                    .lines()
                    .map(|l| l.trim().trim_start_matches('*').trim())
                    .take_while(|l| !l.starts_with('@'))
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                if !inner.is_empty() {
                    return Some(inner);
                }
            }
        }
        break;
    }
    None
}

fn extract_class_validator_constraints(decorators: &[String]) -> Vec<FieldConstraint> {
    let mut out = Vec::new();
    for dec in decorators {
        let name = dec.split('(').next().unwrap_or("").trim();
        let inner = dec
            .find('(')
            .and_then(|s| dec.rfind(')').map(|e| &dec[s + 1..e]))
            .unwrap_or("");
        match name {
            "IsNotEmpty" | "IsDefined" => out.push(FieldConstraint::Required),
            "IsEmail" => out.push(FieldConstraint::Email),
            "IsUUID" => out.push(FieldConstraint::Uuid),
            "IsUrl" => out.push(FieldConstraint::Url),
            "IsDateString" => out.push(FieldConstraint::DateTime),
            "MinLength" => {
                if let Some(v) = inner
                    .split(',')
                    .next()
                    .and_then(|s| s.trim().parse::<usize>().ok())
                {
                    out.push(FieldConstraint::MinLength { value: v });
                }
            }
            "MaxLength" => {
                if let Some(v) = inner
                    .split(',')
                    .next()
                    .and_then(|s| s.trim().parse::<usize>().ok())
                {
                    out.push(FieldConstraint::MaxLength { value: v });
                }
            }
            "Min" => {
                if let Some(v) = inner
                    .split(',')
                    .next()
                    .and_then(|s| s.trim().parse::<f64>().ok())
                {
                    out.push(FieldConstraint::Minimum { value: v });
                }
            }
            "Max" => {
                if let Some(v) = inner
                    .split(',')
                    .next()
                    .and_then(|s| s.trim().parse::<f64>().ok())
                {
                    out.push(FieldConstraint::Maximum { value: v });
                }
            }
            "Matches" => {
                let first = inner.split(',').next().unwrap_or("").trim();
                let clean = first.trim_matches('/');
                if !clean.is_empty() {
                    out.push(FieldConstraint::Pattern {
                        regex: clean.to_string(),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

fn extract_ts_field(
    node: Node<'_>,
    bytes: &[u8],
    pending_decorators: &[String],
    fields: &mut Vec<ExtractedField>,
) {
    let name = node
        .child_by_field_name("name")
        .map(|n| node_text(n, bytes).trim().to_string())
        .unwrap_or_default();
    if name.is_empty() {
        return;
    }

    let mut decorators_or_attrs = pending_decorators.to_vec();
    let mut is_private = false;
    let mut has_question = false;
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "decorator" {
            let dec = clean_decorator_text(node_text(child, bytes));
            if !decorators_or_attrs.contains(&dec) {
                decorators_or_attrs.push(dec);
            }
        } else if child.kind() == "accessibility_modifier" {
            let mod_txt = node_text(child, bytes).trim();
            if mod_txt == "private" || mod_txt == "protected" {
                is_private = true;
            }
        } else if node_text(child, bytes).trim() == "?" {
            has_question = true;
        }
    }

    let raw_type = extract_type_annotation(node, bytes).unwrap_or_else(|| "any".to_string());
    let is_nullable = raw_type.contains("| null") || raw_type.contains("| undefined");
    let default_value = node
        .child_by_field_name("value")
        .map(|v| node_text(v, bytes).trim().to_string());
    let has_is_optional_dec = decorators_or_attrs
        .iter()
        .any(|d| d.split('(').next().unwrap_or("").trim() == "IsOptional");
    let is_optional = has_question || has_is_optional_dec || is_nullable || default_value.is_some();
    let constraints = extract_class_validator_constraints(&decorators_or_attrs);

    fields.push(ExtractedField {
        name,
        type_name: simplify_ts_base_identifier(&raw_type),
        raw_type,
        json_name_override: None,
        is_nullable,
        is_optional,
        default_value,
        decorators_or_attrs,
        constraints,
        is_public_dto_member: !is_private,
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

fn extract_ts_params_with_meta(
    param_list: Node<'_>,
    bytes: &[u8],
) -> (Vec<ParamInfo>, Vec<Vec<String>>, Vec<Option<String>>) {
    let mut params = Vec::new();
    let mut param_attrs = Vec::new();
    let mut param_defaults = Vec::new();
    let mut cursor = param_list.walk();
    for child in param_list.named_children(&mut cursor) {
        if !matches!(
            child.kind(),
            "required_parameter" | "optional_parameter" | "rest_parameter"
        ) {
            continue;
        }
        let is_variadic = child.kind() == "rest_parameter";
        let default_value = child
            .child_by_field_name("value")
            .map(|v| node_text(v, bytes).trim().to_string());
        let is_optional = child.kind() == "optional_parameter" || default_value.is_some();

        let mut attrs = Vec::new();
        let mut pc = child.walk();
        for sub in child.named_children(&mut pc) {
            if sub.kind() == "decorator" {
                attrs.push(clean_decorator_text(node_text(sub, bytes)));
            }
        }

        let name = child
            .child_by_field_name("pattern")
            .or_else(|| {
                let mut pc2 = child.walk();
                let res = child
                    .named_children(&mut pc2)
                    .find(|n| n.kind() != "decorator");
                res
            })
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
        param_attrs.push(attrs);
        param_defaults.push(default_value);
    }
    (params, param_attrs, param_defaults)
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

    let doc_summary = extract_jsdoc_summary(node, bytes);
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

    let (inputs, param_attrs, param_defaults) = node
        .child_by_field_name("parameters")
        .map(|pl| extract_ts_params_with_meta(pl, bytes))
        .unwrap_or_default();
    let node_id = FunctionNode::build_id(rel_path, Some(owner_type), &name, &inputs);

    let mut local_var_types = HashMap::new();
    let mut calls = Vec::new();
    let mut local_flows = Vec::new();
    let mut return_flows = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        scan_ts_body_with_flows(
            body,
            bytes,
            &mut local_var_types,
            &mut calls,
            &mut local_flows,
            &mut return_flows,
        );
    }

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
        doc_summary,
        doc_description: None,
        raw_return_type: return_type,
        param_attrs,
        param_defaults,
        local_flows,
        return_flows,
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

    let doc_summary = extract_jsdoc_summary(node, bytes);
    let return_type = node.child_by_field_name("return_type").map(|n| {
        node_text(n, bytes)
            .trim()
            .trim_start_matches(':')
            .trim()
            .to_string()
    });
    let is_async = node_text(node, bytes).trim_start().starts_with("async ");

    let (inputs, param_attrs, param_defaults) = node
        .child_by_field_name("parameters")
        .map(|pl| extract_ts_params_with_meta(pl, bytes))
        .unwrap_or_default();
    let node_id = FunctionNode::build_id(rel_path, None, &name, &inputs);

    let mut local_var_types = HashMap::new();
    let mut calls = Vec::new();
    let mut local_flows = Vec::new();
    let mut return_flows = Vec::new();
    if let Some(body) = node.child_by_field_name("body") {
        scan_ts_body_with_flows(
            body,
            bytes,
            &mut local_var_types,
            &mut calls,
            &mut local_flows,
            &mut return_flows,
        );
    }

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
        doc_summary,
        doc_description: None,
        raw_return_type: return_type,
        param_attrs,
        param_defaults,
        local_flows,
        return_flows,
    })
}

fn scan_ts_body_with_flows(
    node: Node<'_>,
    bytes: &[u8],
    local_var_types: &mut HashMap<String, String>,
    calls: &mut Vec<ExtractedCallSite>,
    local_flows: &mut Vec<LocalAssignFlow>,
    return_flows: &mut Vec<ReturnFlow>,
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
                    local_var_types.insert(var_name.clone(), simplify_ts_base_identifier(&ann));
                } else if let Some(val) = child.child_by_field_name("value") {
                    if let Some(ctor_ty) = find_new_expression_type(val, bytes) {
                        local_var_types.insert(var_name.clone(), ctor_ty);
                    }
                }
                if let Some(val) = child.child_by_field_name("value") {
                    let unwrapped = unwrap_ts_await(val);
                    let source_call = find_ts_call_callee(unwrapped, bytes);
                    local_flows.push(LocalAssignFlow {
                        target_var: var_name,
                        source_call_line: source_call
                            .as_ref()
                            .map(|_| unwrapped.start_position().row + 1),
                        source_call_method: source_call,
                        source_expr: Some(parse_ts_extracted_arg(unwrapped, bytes)),
                    });
                }
            }
        }
        "assignment_expression" => {
            if let (Some(left), Some(right)) = (
                node.child_by_field_name("left"),
                node.child_by_field_name("right"),
            ) {
                let target_var = node_text(left, bytes).trim().to_string();
                let unwrapped = unwrap_ts_await(right);
                let source_call = find_ts_call_callee(unwrapped, bytes);
                local_flows.push(LocalAssignFlow {
                    target_var,
                    source_call_line: source_call
                        .as_ref()
                        .map(|_| unwrapped.start_position().row + 1),
                    source_call_method: source_call,
                    source_expr: Some(parse_ts_extracted_arg(unwrapped, bytes)),
                });
            }
        }
        "return_statement" => {
            let mut cursor = node.walk();
            let expr_opt = node.named_children(&mut cursor).next();
            if let Some(expr) = expr_opt {
                let raw_expr = node_text(expr, bytes).trim().to_string();
                let unwrapped = unwrap_ts_await(expr);
                let returned_call_method = find_ts_call_callee(unwrapped, bytes);
                let returned_ident = if unwrapped.kind() == "identifier" {
                    Some(node_text(unwrapped, bytes).trim().to_string())
                } else {
                    None
                };
                return_flows.push(ReturnFlow {
                    line: expr.start_position().row + 1,
                    returned_call_method,
                    returned_ident,
                    raw_expr,
                });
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
        scan_ts_body_with_flows(
            child,
            bytes,
            local_var_types,
            calls,
            local_flows,
            return_flows,
        );
    }
}

fn unwrap_ts_await(node: Node<'_>) -> Node<'_> {
    if node.kind() == "await_expression" {
        let mut cursor = node.walk();
        let inner_opt = node.named_children(&mut cursor).next();
        if let Some(inner) = inner_opt {
            return inner;
        }
    }
    node
}

fn find_ts_call_callee(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let n = unwrap_ts_await(node);
    if n.kind() == "call_expression" {
        if let Some(func) = n.child_by_field_name("function") {
            let mut chain = Vec::new();
            flatten_ts_member_expr(func, bytes, &mut chain);
            return chain.pop();
        }
    }
    None
}

fn parse_ts_extracted_arg(expr: Node<'_>, bytes: &[u8]) -> ExtractedArg {
    let expr = unwrap_ts_await(expr);
    let raw_expr = node_text(expr, bytes).trim().to_string();
    let is_auth_claim = raw_expr.contains("req.user")
        || raw_expr.contains("request.user")
        || raw_expr.contains("currentUser")
        || raw_expr.contains("userId");

    let mut root_ident = None;
    let mut member_path = Vec::new();
    let mut constructed_type = None;
    let mut constructor_args = Vec::new();

    match expr.kind() {
        "identifier" => {
            root_ident = Some(raw_expr.clone());
        }
        "member_expression" => {
            let mut chain = Vec::new();
            flatten_ts_member_expr(expr, bytes, &mut chain);
            if !chain.is_empty() {
                root_ident = Some(chain.remove(0));
                member_path = chain;
            }
        }
        "new_expression" => {
            if let Some(ctor) = expr.child_by_field_name("constructor") {
                constructed_type = Some(simplify_ts_base_identifier(node_text(ctor, bytes)));
            }
            if let Some(arg_list) = expr.child_by_field_name("arguments") {
                let mut cursor = arg_list.walk();
                for arg in arg_list.named_children(&mut cursor) {
                    constructor_args.push(parse_ts_extracted_arg(arg, bytes));
                }
            }
        }
        _ => {}
    }

    ExtractedArg {
        raw_expr,
        root_ident,
        member_path,
        constructed_type,
        constructor_args,
        is_auth_claim,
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
    let mut args = Vec::new();
    if let Some(arg_list) = node.child_by_field_name("arguments") {
        let mut cursor = arg_list.walk();
        for arg in arg_list.named_children(&mut cursor) {
            let parsed = parse_ts_extracted_arg(arg, bytes);
            if arg_count == 0 {
                first_arg_constructed_type = parsed.constructed_type.clone().or_else(|| {
                    let ident = node_text(arg, bytes).trim();
                    local_var_types.get(ident).cloned()
                });
            }
            args.push(parsed);
            arg_count += 1;
        }
    }

    Some(ExtractedCallSite {
        receiver_chain,
        method_name,
        arg_count,
        first_arg_constructed_type,
        call_site_line: node.start_position().row + 1,
        args,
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
