//! Workspace scanning, language AST extraction, and framework adapter traits.

pub mod aspnet;
pub mod csharp;
pub mod nestjs;
pub mod scanner;
pub mod typescript;

use crate::error::KafuuResult;
use crate::model::{
    EndpointParameter, FieldConstraint, GuardInfo, HttpMethod, NodeRole, ParamInfo, RequestBodyMeta,
};
use rayon::prelude::*;
use scanner::scan_workspace_files;
use std::collections::HashMap;
use std::path::Path;

/// Supported source programming languages for static extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceLanguage {
    /// C# (`.cs`) source files.
    CSharp,
    /// TypeScript (`.ts`) source files.
    TypeScript,
}

impl SourceLanguage {
    /// Returns the canonical lowercase language identifier.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::CSharp => "csharp",
            Self::TypeScript => "typescript",
        }
    }
}

/// Supported backend web frameworks for endpoint and CQRS enrichment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameworkKind {
    /// Microsoft ASP.NET Core (Controllers, Minimal APIs, MediatR).
    AspNetCore,
    /// NestJS (Decorators, Guards/Pipes, `@nestjs/cqrs`).
    NestJs,
}

impl FrameworkKind {
    /// Returns the canonical framework identifier matching `kafuu.toml`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::AspNetCore => "aspnet-core",
            Self::NestJs => "nestjs",
        }
    }
}

/// Classification of a type container extracted from source code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeKind {
    /// Class declaration.
    Class,
    /// Interface declaration.
    Interface,
    /// Struct declaration.
    Struct,
    /// Record declaration.
    Record,
    /// Enum declaration.
    Enum,
}

/// An argument expression captured at an `ExtractedCallSite`.
#[derive(Debug, Clone, Default)]
pub struct ExtractedArg {
    /// Raw source expression text.
    pub raw_expr: String,
    /// Root identifier name if expression is `ident` or `ident.member`.
    pub root_ident: Option<String>,
    /// Member path segments after `root_ident` (e.g., `["Number"]` for `dto.Number`).
    pub member_path: Vec<String>,
    /// Constructed type name if argument is `new SomeDto(...)`.
    pub constructed_type: Option<String>,
    /// Nested arguments passed to `new SomeDto(...)`.
    pub constructor_args: Vec<ExtractedArg>,
    /// `true` if expression reads from authenticated user claims (`User.*`, `req.user`).
    pub is_auth_claim: bool,
}

/// Intra-procedural local variable assignment lineage inside a method body.
#[derive(Debug, Clone)]
pub struct LocalAssignFlow {
    /// Target local variable name.
    pub target_var: String,
    /// Call-site line if assigned from an invocation.
    pub source_call_line: Option<usize>,
    /// Method name if assigned from an invocation.
    pub source_call_method: Option<String>,
    /// Direct source expression if assigned without an invocation.
    pub source_expr: Option<ExtractedArg>,
}

/// Return expression lineage captured inside a method body.
#[derive(Debug, Clone)]
pub struct ReturnFlow {
    /// 1-based line number of the return statement or expression body.
    pub line: usize,
    /// Method name if returning an invocation result (after unwrapping `Ok(...)`, etc.).
    pub returned_call_method: Option<String>,
    /// Identifier name if returning a variable or parameter.
    pub returned_ident: Option<String>,
    /// Raw return expression text.
    pub raw_expr: String,
}

/// A class, struct, interface, enum, or module-level container extracted from a source file.
#[derive(Debug, Clone)]
pub struct ExtractedType {
    /// Unqualified type name.
    pub name: String,
    /// Enclosing namespace or module path.
    pub namespace_or_module: Option<String>,
    /// Container kind (`Class`, `Interface`, `Struct`, `Record`, `Enum`).
    pub kind: TypeKind,
    /// Inherited base class and implemented interfaces.
    pub base_types: Vec<String>,
    /// Raw attribute/decorator names (e.g. `"ApiController"`, `"Controller('orders')"`).
    pub decorators_or_attrs: Vec<String>,
    /// Class fields, properties, and DI constructor parameters.
    pub fields: Vec<ExtractedField>,
    /// 1-based start line of the type declaration.
    pub line: usize,
    /// Optional doc summary comment.
    pub doc_summary: Option<String>,
    /// Enum member names or string values (for `TypeKind::Enum`).
    pub enum_values: Vec<String>,
}

/// A typed field, property, or constructor-injected member on a class/interface.
#[derive(Debug, Clone)]
pub struct ExtractedField {
    /// Normalized member name (e.g. `"_orderService"` or `"orderService"`).
    pub name: String,
    /// Simplified base type name without generics/nullability wrappers (e.g. `"IOrderService"`).
    pub type_name: String,
    /// Full declared type text (e.g. `"IRequestHandler<GetOrderQuery, OrderDto>"`).
    pub raw_type: String,
    /// Explicit JSON property alias (`[JsonPropertyName("...")]`), if any.
    pub json_name_override: Option<String>,
    /// `true` if nullable (`?` or `| null`).
    pub is_nullable: bool,
    /// `true` if optional.
    pub is_optional: bool,
    /// Default value expression, if any.
    pub default_value: Option<String>,
    /// Raw attributes/decorators on this field/property.
    pub decorators_or_attrs: Vec<String>,
    /// Extracted validation constraints.
    pub constraints: Vec<FieldConstraint>,
    /// `true` for public DTO properties/fields; `false` for private DI fields.
    pub is_public_dto_member: bool,
}

/// An unresolved call expression captured inside a function/method body.
#[derive(Debug, Clone)]
pub struct ExtractedCallSite {
    /// Receiver chain segments before the method name.
    pub receiver_chain: Vec<String>,
    /// Invoked method or function name.
    pub method_name: String,
    /// Number of arguments passed at this call site.
    pub arg_count: usize,
    /// First argument's constructed type name if call passes `new SomeCommand(...)`.
    pub first_arg_constructed_type: Option<String>,
    /// 1-based line number of the call expression.
    pub call_site_line: usize,
    /// Parsed argument expressions in positional order.
    pub args: Vec<ExtractedArg>,
}

/// Framework-detected synthetic message/CQRS dispatch at a call site (e.g. MediatR or NestJS CQRS).
#[derive(Debug, Clone)]
pub struct ExtractedBusDispatch {
    /// Calling `FunctionNode::id`.
    pub caller_node_id: String,
    /// Message/command/query type name (e.g. `"GetOrderQuery"`).
    pub message_type_name: String,
    /// 1-based line number of the dispatch call.
    pub call_site_line: usize,
}

/// A function, method, or Minimal API lambda extracted from a source file.
#[derive(Debug, Clone)]
pub struct ExtractedMethod {
    /// Deterministic signature ID built via `FunctionNode::build_id`.
    pub node_id: String,
    /// Unqualified method/function name.
    pub name: String,
    /// Enclosing class/struct/interface name, if any.
    pub owner_type: Option<String>,
    /// Enclosing namespace or module path, if any.
    pub namespace_or_module: Option<String>,
    /// 1-based start line.
    pub line: usize,
    /// 1-based end line.
    pub end_line: usize,
    /// Whether the method is `async`.
    pub is_async: bool,
    /// Ordered parameter metadata.
    pub inputs: Vec<ParamInfo>,
    /// Return type name, if declared.
    pub return_type: Option<String>,
    /// Raw attributes or decorators attached to the method.
    pub decorators_or_attrs: Vec<String>,
    /// Local variable bindings (`var_name -> TypeName`) from explicit annotations or `new Foo()`.
    pub local_var_types: HashMap<String, String>,
    /// Unresolved call sites inside this method's body.
    pub calls: Vec<ExtractedCallSite>,
    /// Initial architectural role inferred by language/framework extractors.
    pub inferred_role: NodeRole,
    /// Doc summary comment extracted from XML docs or JSDoc.
    pub doc_summary: Option<String>,
    /// Detailed doc description.
    pub doc_description: Option<String>,
    /// Full raw return type expression before unwrapping `Task<T>` / `Promise<T>`.
    pub raw_return_type: Option<String>,
    /// Per-parameter attributes/decorators aligned by index with `inputs`.
    pub param_attrs: Vec<Vec<String>>,
    /// Per-parameter default value expressions aligned by index with `inputs`.
    pub param_defaults: Vec<Option<String>>,
    /// Intra-procedural local variable assignment flows.
    pub local_flows: Vec<LocalAssignFlow>,
    /// Return expression lineage inside this method.
    pub return_flows: Vec<ReturnFlow>,
}

/// A framework-discovered HTTP endpoint mapped to an `entry_node_id` in the same file.
#[derive(Debug, Clone)]
pub struct RawEndpoint {
    /// HTTP verb.
    pub http_method: HttpMethod,
    /// Class/controller-level route prefix, if any.
    pub controller_prefix: Option<String>,
    /// Method-level route template, if any.
    pub method_route: Option<String>,
    /// Controller class name (for `[controller]` expansion).
    pub controller_name: Option<String>,
    /// Action method name (for `[action]` expansion).
    pub action_name: Option<String>,
    /// Framework that discovered this endpoint.
    pub framework: FrameworkKind,
    /// Entry `FunctionNode::id` in the same file.
    pub entry_node_id: String,
    /// Guards, filters, pipes, and middlewares attached to this endpoint.
    pub guards_and_middlewares: Vec<GuardInfo>,
    /// 1-based line number of the endpoint handler.
    pub line: usize,
    /// Endpoint grouping tag.
    pub tag: String,
    /// Short operation summary.
    pub summary: Option<String>,
    /// Detailed operation description.
    pub description: Option<String>,
    /// `true` if deprecated (`[Obsolete]` / `@deprecated`).
    pub deprecated: bool,
    /// `true` if protected by an auth guard.
    pub requires_auth: bool,
    /// Bound HTTP parameters.
    pub parameters: Vec<EndpointParameter>,
    /// Bound HTTP request body metadata.
    pub request_body: Option<RequestBodyMeta>,
    /// Unwrapped success response DTO type name.
    pub response_type: Option<String>,
}

/// Complete static extraction output for a single source file.
#[derive(Debug, Clone)]
pub struct ExtractedFile {
    /// Workspace-relative forward-slash path.
    pub rel_path: String,
    /// Source language.
    pub language: SourceLanguage,
    /// File-level namespace or module name, if any.
    pub namespace_or_module: Option<String>,
    /// Imported namespaces/modules.
    pub imports: Vec<String>,
    /// Extracted type declarations.
    pub types: Vec<ExtractedType>,
    /// Extracted method/function declarations.
    pub methods: Vec<ExtractedMethod>,
    /// Discovered HTTP endpoints.
    pub raw_endpoints: Vec<RawEndpoint>,
    /// Discovered CQRS/mediator bus dispatches.
    pub bus_dispatches: Vec<ExtractedBusDispatch>,
    /// Maps CQRS request/command/query type name -> handler `node_id`s discovered in this file.
    pub bus_handlers: HashMap<String, Vec<String>>,
}

/// Extracts language-level types, fields, methods, local bindings, and call sites.
pub trait LanguageExtractor: Send + Sync {
    /// Language handled by this extractor.
    fn language(&self) -> SourceLanguage;
    /// Extracts language-level AST structures from `source`.
    fn extract_file(&self, rel_path: &str, source: &str) -> KafuuResult<ExtractedFile>;
}

/// Enriches an `ExtractedFile` with framework-specific HTTP routes, guards, roles, and CQRS bus bindings.
pub trait FrameworkAdapter: Send + Sync {
    /// Framework handled by this adapter.
    fn framework(&self) -> FrameworkKind;
    /// Source language targeted by this adapter.
    fn language(&self) -> SourceLanguage;
    /// Returns `true` if this adapter should run under `configured_framework`.
    fn matches_framework_filter(&self, configured_framework: &str) -> bool {
        configured_framework == "auto" || configured_framework == self.framework().as_str()
    }
    /// Enriches `file` with framework-specific routes, guards, roles, and CQRS bindings.
    fn enrich_file(&self, file: &mut ExtractedFile, source: &str) -> KafuuResult<()>;
}

/// Registry orchestrating parallel workspace scanning, language extraction, and framework enrichment.
#[derive(Default)]
pub struct ParserRegistry {
    extractors: Vec<Box<dyn LanguageExtractor>>,
    adapters: Vec<Box<dyn FrameworkAdapter>>,
}

impl ParserRegistry {
    /// Creates an empty `ParserRegistry`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a `ParserRegistry` pre-populated with all built-in language extractors
    /// and framework adapters.
    pub fn with_defaults() -> KafuuResult<Self> {
        let mut registry = Self::new();
        registry.register_extractor(Box::new(csharp::CSharpLanguageExtractor::new()?));
        registry.register_extractor(Box::new(typescript::TypeScriptLanguageExtractor::new()?));
        registry.register_adapter(Box::new(aspnet::AspNetCoreAdapter::new()?));
        registry.register_adapter(Box::new(nestjs::NestJsAdapter::new()?));
        Ok(registry)
    }

    /// Registers a language extractor.
    pub fn register_extractor(&mut self, extractor: Box<dyn LanguageExtractor>) {
        self.extractors.push(extractor);
    }

    /// Registers a framework adapter.
    pub fn register_adapter(&mut self, adapter: Box<dyn FrameworkAdapter>) {
        self.adapters.push(adapter);
    }

    /// Scans `workspace_root` and extracts all supported source files in parallel.
    pub fn parse_workspace(
        &self,
        workspace_root: &Path,
        framework_filter: &str,
    ) -> KafuuResult<Vec<ExtractedFile>> {
        let scanned = scan_workspace_files(workspace_root)?;

        let results: Vec<KafuuResult<Option<ExtractedFile>>> = scanned
            .into_par_iter()
            .map(|entry| {
                let Some(extractor) = self
                    .extractors
                    .iter()
                    .find(|ex| ex.language() == entry.language)
                else {
                    return Ok(None);
                };

                let source = match std::fs::read_to_string(&entry.abs_path) {
                    Ok(content) => content,
                    Err(err) => {
                        tracing::warn!(
                            path = %entry.rel_path,
                            error = %err,
                            "skipping unreadable or non-UTF8 source file"
                        );
                        return Ok(None);
                    }
                };

                let mut extracted = extractor.extract_file(&entry.rel_path, &source)?;
                for adapter in &self.adapters {
                    if adapter.language() == entry.language
                        && adapter.matches_framework_filter(framework_filter)
                    {
                        adapter.enrich_file(&mut extracted, &source)?;
                    }
                }
                Ok(Some(extracted))
            })
            .collect();

        let mut files = Vec::new();
        for res in results {
            if let Some(file) = res? {
                files.push(file);
            }
        }
        files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::fs;
    use tempfile::TempDir;

    struct MockTsExtractor;
    impl LanguageExtractor for MockTsExtractor {
        fn language(&self) -> SourceLanguage {
            SourceLanguage::TypeScript
        }

        fn extract_file(&self, rel_path: &str, _source: &str) -> KafuuResult<ExtractedFile> {
            Ok(ExtractedFile {
                rel_path: rel_path.to_string(),
                language: SourceLanguage::TypeScript,
                namespace_or_module: None,
                imports: vec![],
                types: vec![],
                methods: vec![],
                raw_endpoints: vec![],
                bus_dispatches: vec![],
                bus_handlers: HashMap::new(),
            })
        }
    }

    struct MockNestAdapter;
    impl FrameworkAdapter for MockNestAdapter {
        fn framework(&self) -> FrameworkKind {
            FrameworkKind::NestJs
        }

        fn language(&self) -> SourceLanguage {
            SourceLanguage::TypeScript
        }

        fn enrich_file(&self, file: &mut ExtractedFile, _source: &str) -> KafuuResult<()> {
            file.imports.push("@nestjs/common".to_string());
            Ok(())
        }
    }

    struct MockAspNetAdapter;
    impl FrameworkAdapter for MockAspNetAdapter {
        fn framework(&self) -> FrameworkKind {
            FrameworkKind::AspNetCore
        }

        fn language(&self) -> SourceLanguage {
            SourceLanguage::TypeScript
        }

        fn enrich_file(&self, file: &mut ExtractedFile, _source: &str) -> KafuuResult<()> {
            file.imports.push("Microsoft.AspNetCore".to_string());
            Ok(())
        }
    }

    #[test]
    fn parser_registry_runs_parallel_and_respects_framework_filter() {
        let dir = TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/a.ts"), "export class A {}").unwrap();
        fs::write(dir.path().join("src/b.ts"), "export class B {}").unwrap();

        let mut registry = ParserRegistry::new();
        registry.register_extractor(Box::new(MockTsExtractor));
        registry.register_adapter(Box::new(MockNestAdapter));
        registry.register_adapter(Box::new(MockAspNetAdapter));

        let auto_files = registry.parse_workspace(dir.path(), "auto").unwrap();
        assert_eq!(auto_files.len(), 2);
        assert_eq!(auto_files[0].rel_path, "src/a.ts");
        assert_eq!(auto_files[0].imports.len(), 2);

        let nest_files = registry.parse_workspace(dir.path(), "nestjs").unwrap();
        assert_eq!(nest_files.len(), 2);
        assert_eq!(nest_files[0].imports, vec!["@nestjs/common".to_string()]);
    }
}
