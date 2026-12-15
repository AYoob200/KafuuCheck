//! Parallel scoped `SymbolTable` and two-pass call-graph resolver.

use crate::config::KafuuConfig;
use crate::error::{KafuuError, KafuuResult};
use crate::indexer::route_norm::normalize_route;
use crate::model::{DispatchKind, EdgeConfidence, EndpointMeta, FunctionNode, NodeRole};
use crate::parser::{ExtractedFile, ExtractedMethod, ExtractedType, TypeKind};
use globset::{Glob, GlobMatcher};
use std::collections::{BTreeSet, HashMap};

/// Single resolved call target emitted by `SymbolTable::resolve_calls_for_node`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCall {
    /// Calling `FunctionNode::id`.
    pub caller_id: String,
    /// Target `FunctionNode` (existing workspace node or synthesized external leaf).
    pub target_node: FunctionNode,
    /// 1-based line number of the call site in the caller.
    pub call_site_line: usize,
    /// Resolution mechanism (`Direct`, `Interface`, `FrameworkBus`, `ExternalBoundary`).
    pub dispatch_kind: DispatchKind,
    /// Static confidence tier (`Exact`, `Candidates`, `DynamicFallback`).
    pub confidence: EdgeConfidence,
}

/// Language-agnostic two-pass semantic symbol table for a workspace.
#[derive(Debug, Clone)]
pub struct SymbolTable {
    /// All workspace `FunctionNode`s keyed by `FunctionNode::id`.
    pub nodes: HashMap<String, FunctionNode>,
    /// Canonical sorted list of discovered HTTP endpoints.
    pub endpoints: Vec<EndpointMeta>,
    /// Deduplicated sorted list of detected frameworks.
    pub detected_frameworks: Vec<String>,
    /// Total number of source files indexed.
    pub indexed_files: usize,
    types_by_name: HashMap<String, Vec<ExtractedType>>,
    implementors_of: HashMap<String, Vec<String>>,
    methods_by_owner_and_name: HashMap<(String, String), Vec<String>>,
    methods_by_name: HashMap<String, Vec<String>>,
    bus_handlers_by_message: HashMap<String, Vec<String>>,
    extracted_methods: HashMap<String, ExtractedMethod>,
    method_file_paths: HashMap<String, String>,
    bus_dispatches_by_caller: HashMap<(String, usize), Vec<String>>,
}

impl SymbolTable {
    /// Builds a `SymbolTable` from extracted workspace files and `KafuuConfig` (Pass 1).
    pub fn build(files: Vec<ExtractedFile>, config: &KafuuConfig) -> KafuuResult<Self> {
        let mut role_matchers: Vec<(GlobMatcher, NodeRole)> = Vec::new();
        for (pattern, role) in &config.architecture.role_overrides {
            let glob = Glob::new(pattern).map_err(|e| {
                KafuuError::Config(format!(
                    "invalid architecture.role_overrides glob '{pattern}': {e}"
                ))
            })?;
            role_matchers.push((glob.compile_matcher(), *role));
        }

        let indexed_files = files.len();
        let mut types_by_name: HashMap<String, Vec<ExtractedType>> = HashMap::new();
        let mut implementors_of: HashMap<String, Vec<String>> = HashMap::new();
        let mut nodes: HashMap<String, FunctionNode> = HashMap::new();
        let mut methods_by_owner_and_name: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut methods_by_name: HashMap<String, Vec<String>> = HashMap::new();
        let mut bus_handlers_by_message: HashMap<String, Vec<String>> = HashMap::new();
        let mut extracted_methods: HashMap<String, ExtractedMethod> = HashMap::new();
        let mut method_file_paths: HashMap<String, String> = HashMap::new();
        let mut bus_dispatches_by_caller: HashMap<(String, usize), Vec<String>> = HashMap::new();
        let mut endpoints: Vec<EndpointMeta> = Vec::new();
        let mut frameworks_set: BTreeSet<String> = BTreeSet::new();

        for file in files {
            for ty in file.types {
                if ty.kind != TypeKind::Interface {
                    for base in &ty.base_types {
                        let base_trimmed = base.trim();
                        if !base_trimmed.is_empty() {
                            implementors_of
                                .entry(base_trimmed.to_string())
                                .or_default()
                                .push(ty.name.clone());
                            let simple = strip_generic_suffix(base_trimmed);
                            if simple != base_trimmed {
                                implementors_of
                                    .entry(simple.to_string())
                                    .or_default()
                                    .push(ty.name.clone());
                            }
                        }
                    }
                }
                types_by_name.entry(ty.name.clone()).or_default().push(ty);
            }

            for method in file.methods {
                let (min_arity, max_arity) = FunctionNode::compute_arity_bounds(&method.inputs);
                let mut role = method.inferred_role;
                for (matcher, override_role) in &role_matchers {
                    if matcher.is_match(&file.rel_path) {
                        role = *override_role;
                    }
                }

                let node = FunctionNode {
                    id: method.node_id.clone(),
                    name: method.name.clone(),
                    owner_type: method.owner_type.clone(),
                    namespace_or_module: method.namespace_or_module.clone(),
                    file_path: file.rel_path.clone(),
                    line: method.line,
                    end_line: method.end_line,
                    role,
                    is_user_code: true,
                    is_async: method.is_async,
                    inputs: method.inputs.clone(),
                    min_arity,
                    max_arity,
                    return_type: method.return_type.clone(),
                    resolved_implementations: Vec::new(),
                };

                if let Some(ref owner) = method.owner_type {
                    methods_by_owner_and_name
                        .entry((owner.clone(), method.name.clone()))
                        .or_default()
                        .push(method.node_id.clone());
                }
                methods_by_name
                    .entry(method.name.clone())
                    .or_default()
                    .push(method.node_id.clone());

                method_file_paths.insert(method.node_id.clone(), file.rel_path.clone());
                extracted_methods.insert(method.node_id.clone(), method);
                nodes.insert(node.id.clone(), node);
            }

            for (msg, handler_ids) in file.bus_handlers {
                bus_handlers_by_message
                    .entry(msg)
                    .or_default()
                    .extend(handler_ids);
            }

            for dispatch in file.bus_dispatches {
                bus_dispatches_by_caller
                    .entry((dispatch.caller_node_id, dispatch.call_site_line))
                    .or_default()
                    .push(dispatch.message_type_name);
            }

            for ep in file.raw_endpoints {
                let norm = normalize_route(
                    ep.controller_prefix.as_deref(),
                    ep.method_route.as_deref(),
                    ep.controller_name.as_deref(),
                    ep.action_name.as_deref(),
                );
                let endpoint_id =
                    EndpointMeta::build_endpoint_id(ep.http_method, &norm.canonical_route);
                let framework_str = ep.framework.as_str().to_string();
                frameworks_set.insert(framework_str.clone());

                endpoints.push(EndpointMeta {
                    endpoint_id,
                    http_method: ep.http_method,
                    route_template: norm.display_route,
                    canonical_route: norm.canonical_route,
                    framework: framework_str,
                    language: file.language.as_str().to_string(),
                    entry_node_id: ep.entry_node_id,
                    guards_and_middlewares: ep.guards_and_middlewares,
                    file_path: file.rel_path.clone(),
                    line: ep.line,
                    tag: ep.tag,
                    summary: ep.summary,
                    description: ep.description,
                    deprecated: ep.deprecated,
                    requires_auth: ep.requires_auth,
                    parameters: ep.parameters,
                    request_body: ep.request_body,
                    response_type: ep.response_type,
                });
            }
        }

        for list in implementors_of.values_mut() {
            list.sort();
            list.dedup();
        }
        for list in bus_handlers_by_message.values_mut() {
            list.sort();
            list.dedup();
        }
        for list in methods_by_owner_and_name.values_mut() {
            list.sort();
            list.dedup();
        }
        for list in methods_by_name.values_mut() {
            list.sort();
            list.dedup();
        }

        endpoints.sort_by(|a, b| {
            a.endpoint_id
                .cmp(&b.endpoint_id)
                .then_with(|| a.file_path.cmp(&b.file_path))
                .then_with(|| a.line.cmp(&b.line))
        });

        // Populate `resolved_implementations` on interface methods
        let interface_names: Vec<String> = types_by_name
            .iter()
            .filter_map(|(name, defs)| {
                if defs.iter().any(|d| d.kind == TypeKind::Interface) {
                    Some(name.clone())
                } else {
                    None
                }
            })
            .collect();

        let node_ids: Vec<String> = nodes.keys().cloned().collect();
        for iface_node_id in node_ids {
            let Some(iface_node) = nodes.get(&iface_node_id).cloned() else {
                continue;
            };
            let Some(ref owner) = iface_node.owner_type else {
                continue;
            };
            if !interface_names.contains(owner) {
                continue;
            }
            let Some(implementors) = implementors_of.get(owner) else {
                continue;
            };

            let mut impl_ids = Vec::new();
            for conc_type in implementors {
                if let Some(conc_ids) =
                    methods_by_owner_and_name.get(&(conc_type.clone(), iface_node.name.clone()))
                {
                    for conc_id in conc_ids {
                        if let Some(conc_node) = nodes.get(conc_id) {
                            if arity_overlaps(&iface_node, conc_node) {
                                impl_ids.push(conc_id.clone());
                            }
                        }
                    }
                }
            }
            impl_ids.sort();
            impl_ids.dedup();
            if let Some(mut_node) = nodes.get_mut(&iface_node_id) {
                mut_node.resolved_implementations = impl_ids;
            }
        }

        Ok(Self {
            nodes,
            endpoints,
            detected_frameworks: frameworks_set.into_iter().collect(),
            indexed_files,
            types_by_name,
            implementors_of,
            methods_by_owner_and_name,
            methods_by_name,
            bus_handlers_by_message,
            extracted_methods,
            method_file_paths,
            bus_dispatches_by_caller,
        })
    }

    /// Returns the extracted AST method metadata for `node_id`, if it is workspace user code.
    pub fn extracted_method(&self, node_id: &str) -> Option<&ExtractedMethod> {
        self.extracted_methods.get(node_id)
    }

    /// Resolves all call sites originating from `caller_id` (Pass 2).
    pub fn resolve_calls_for_node(&self, caller_id: &str) -> Vec<ResolvedCall> {
        let Some(caller_extracted) = self.extracted_methods.get(caller_id) else {
            return Vec::new();
        };
        let Some(caller_node) = self.nodes.get(caller_id) else {
            return Vec::new();
        };

        let mut resolved = Vec::new();

        for call in &caller_extracted.calls {
            // Priority 1: Framework bus dispatch
            if let Some(msg_types) = self
                .bus_dispatches_by_caller
                .get(&(caller_id.to_string(), call.call_site_line))
            {
                let mut matched_any_bus = false;
                for msg_type in msg_types {
                    if let Some(handlers) = self.bus_handlers_by_message.get(msg_type) {
                        let confidence = if handlers.len() == 1 {
                            EdgeConfidence::Exact
                        } else {
                            EdgeConfidence::Candidates
                        };
                        for handler_id in handlers {
                            if let Some(target_node) = self.nodes.get(handler_id) {
                                resolved.push(ResolvedCall {
                                    caller_id: caller_id.to_string(),
                                    target_node: target_node.clone(),
                                    call_site_line: call.call_site_line,
                                    dispatch_kind: DispatchKind::FrameworkBus,
                                    confidence,
                                });
                                matched_any_bus = true;
                            }
                        }
                    }
                }
                if matched_any_bus {
                    continue;
                }
            }

            // Priority 2: Unqualified call (empty receiver chain)
            if call.receiver_chain.is_empty() {
                if let Some(ref owner) = caller_node.owner_type {
                    let matches = self.find_matching_methods_on_type(
                        owner,
                        &call.method_name,
                        call.arg_count,
                    );
                    if !matches.is_empty() {
                        let confidence = if matches.len() == 1 {
                            EdgeConfidence::Exact
                        } else {
                            EdgeConfidence::Candidates
                        };
                        for target in matches {
                            resolved.push(ResolvedCall {
                                caller_id: caller_id.to_string(),
                                target_node: target,
                                call_site_line: call.call_site_line,
                                dispatch_kind: DispatchKind::Direct,
                                confidence,
                            });
                        }
                        continue;
                    }
                }

                // Free/module functions in the same file
                let same_file_matches: Vec<FunctionNode> = self
                    .methods_by_name
                    .get(&call.method_name)
                    .into_iter()
                    .flatten()
                    .filter_map(|id| self.nodes.get(id))
                    .filter(|n| {
                        n.owner_type.is_none()
                            && n.file_path == caller_node.file_path
                            && n.accepts_arg_count(call.arg_count)
                    })
                    .cloned()
                    .collect();

                if !same_file_matches.is_empty() {
                    let confidence = if same_file_matches.len() == 1 {
                        EdgeConfidence::Exact
                    } else {
                        EdgeConfidence::Candidates
                    };
                    for target in same_file_matches {
                        resolved.push(ResolvedCall {
                            caller_id: caller_id.to_string(),
                            target_node: target,
                            call_site_line: call.call_site_line,
                            dispatch_kind: DispatchKind::Direct,
                            confidence,
                        });
                    }
                    continue;
                }

                // Fall through to dynamic / external fallback
                self.emit_case_c(
                    caller_id,
                    call.method_name.as_str(),
                    call.arg_count,
                    call.call_site_line,
                    &mut resolved,
                );
                continue;
            }

            // Priority 2 (continued): Receiver type chain resolution
            let resolved_receiver =
                self.resolve_receiver_chain(caller_extracted, caller_node, &call.receiver_chain);

            match resolved_receiver {
                Some(target_type) if self.types_by_name.contains_key(&target_type) => {
                    // Case A: Workspace type
                    if let Some(impl_types) = self.implementors_of.get(&target_type) {
                        let mut iface_matches = Vec::new();
                        for impl_ty in impl_types {
                            iface_matches.extend(self.find_matching_methods_on_type(
                                impl_ty,
                                &call.method_name,
                                call.arg_count,
                            ));
                        }
                        if !iface_matches.is_empty() {
                            let confidence = if iface_matches.len() == 1 {
                                EdgeConfidence::Exact
                            } else {
                                EdgeConfidence::Candidates
                            };
                            for target in iface_matches {
                                resolved.push(ResolvedCall {
                                    caller_id: caller_id.to_string(),
                                    target_node: target,
                                    call_site_line: call.call_site_line,
                                    dispatch_kind: DispatchKind::Interface,
                                    confidence,
                                });
                            }
                            continue;
                        }
                    }

                    let direct_matches = self.find_matching_methods_on_type_with_bases(
                        &target_type,
                        &call.method_name,
                        call.arg_count,
                    );
                    if !direct_matches.is_empty() {
                        let confidence = if direct_matches.len() == 1 {
                            EdgeConfidence::Exact
                        } else {
                            EdgeConfidence::Candidates
                        };
                        for target in direct_matches {
                            resolved.push(ResolvedCall {
                                caller_id: caller_id.to_string(),
                                target_node: target,
                                call_site_line: call.call_site_line,
                                dispatch_kind: DispatchKind::Direct,
                                confidence,
                            });
                        }
                    } else {
                        resolved.push(ResolvedCall {
                            caller_id: caller_id.to_string(),
                            target_node: make_external_node(&target_type, &call.method_name),
                            call_site_line: call.call_site_line,
                            dispatch_kind: DispatchKind::ExternalBoundary,
                            confidence: EdgeConfidence::Exact,
                        });
                    }
                }
                Some(ext_type) => {
                    // Case B: Known external type
                    resolved.push(ResolvedCall {
                        caller_id: caller_id.to_string(),
                        target_node: make_external_node(&ext_type, &call.method_name),
                        call_site_line: call.call_site_line,
                        dispatch_kind: DispatchKind::ExternalBoundary,
                        confidence: EdgeConfidence::Exact,
                    });
                }
                None => {
                    // Case C: Untyped dynamic receiver
                    self.emit_case_c(
                        caller_id,
                        &call.method_name,
                        call.arg_count,
                        call.call_site_line,
                        &mut resolved,
                    );
                }
            }
        }

        resolved
    }

    fn emit_case_c(
        &self,
        caller_id: &str,
        method_name: &str,
        arg_count: usize,
        call_site_line: usize,
        resolved: &mut Vec<ResolvedCall>,
    ) {
        let matches: Vec<FunctionNode> = self
            .methods_by_name
            .get(method_name)
            .into_iter()
            .flatten()
            .filter_map(|id| self.nodes.get(id))
            .filter(|n| n.accepts_arg_count(arg_count))
            .cloned()
            .collect();

        if !matches.is_empty() {
            for target in matches {
                resolved.push(ResolvedCall {
                    caller_id: caller_id.to_string(),
                    target_node: target,
                    call_site_line,
                    dispatch_kind: DispatchKind::Direct,
                    confidence: EdgeConfidence::DynamicFallback,
                });
            }
        } else {
            resolved.push(ResolvedCall {
                caller_id: caller_id.to_string(),
                target_node: make_external_node("<dynamic>", method_name),
                call_site_line,
                dispatch_kind: DispatchKind::ExternalBoundary,
                confidence: EdgeConfidence::DynamicFallback,
            });
        }
    }

    fn resolve_receiver_chain(
        &self,
        caller_extracted: &ExtractedMethod,
        caller_node: &FunctionNode,
        chain: &[String],
    ) -> Option<String> {
        let (head, tail) = chain.split_first()?;

        let mut current_type = caller_extracted
            .local_var_types
            .get(head)
            .cloned()
            .or_else(|| {
                caller_node
                    .inputs
                    .iter()
                    .find(|p| p.name == *head)
                    .map(|p| strip_generic_suffix(&p.type_name).to_string())
            })
            .or_else(|| {
                let owner = caller_node.owner_type.as_deref()?;
                let owner_defs = self.types_by_name.get(owner)?;
                owner_defs
                    .iter()
                    .flat_map(|t| t.fields.iter())
                    .find(|f| f.name == *head)
                    .map(|f| strip_generic_suffix(&f.type_name).to_string())
            })
            .or_else(|| {
                if self.types_by_name.contains_key(head) {
                    Some(head.clone())
                } else {
                    None
                }
            })?;

        for member in tail {
            if let Some(next) = self.resolve_member_type(&current_type, member) {
                current_type = next;
            } else if !self.types_by_name.contains_key(&current_type) {
                current_type = format!("{current_type}.{member}");
            } else {
                return Some(format!("{current_type}.{member}"));
            }
        }

        Some(current_type)
    }

    fn resolve_member_type(&self, type_name: &str, member: &str) -> Option<String> {
        if let Some(defs) = self.types_by_name.get(type_name) {
            for def in defs {
                if let Some(field) = def.fields.iter().find(|f| f.name == member) {
                    return Some(strip_generic_suffix(&field.type_name).to_string());
                }
            }
        }

        if let Some(method_ids) = self
            .methods_by_owner_and_name
            .get(&(type_name.to_string(), member.to_string()))
        {
            for id in method_ids {
                if let Some(node) = self.nodes.get(id) {
                    if let Some(ref rt) = node.return_type {
                        return Some(strip_generic_suffix(rt).to_string());
                    }
                }
            }
        }

        if let Some(impls) = self.implementors_of.get(type_name) {
            if impls.len() == 1 {
                return self.resolve_member_type(&impls[0], member);
            }
        }

        None
    }

    fn find_matching_methods_on_type(
        &self,
        type_name: &str,
        method_name: &str,
        arg_count: usize,
    ) -> Vec<FunctionNode> {
        self.methods_by_owner_and_name
            .get(&(type_name.to_string(), method_name.to_string()))
            .into_iter()
            .flatten()
            .filter_map(|id| self.nodes.get(id))
            .filter(|node| node.accepts_arg_count(arg_count))
            .cloned()
            .collect()
    }

    fn find_matching_methods_on_type_with_bases(
        &self,
        type_name: &str,
        method_name: &str,
        arg_count: usize,
    ) -> Vec<FunctionNode> {
        let direct = self.find_matching_methods_on_type(type_name, method_name, arg_count);
        if !direct.is_empty() {
            return direct;
        }

        if let Some(defs) = self.types_by_name.get(type_name) {
            for def in defs {
                for base in &def.base_types {
                    let simple_base = strip_generic_suffix(base);
                    let base_matches =
                        self.find_matching_methods_on_type(simple_base, method_name, arg_count);
                    if !base_matches.is_empty() {
                        return base_matches;
                    }
                }
            }
        }

        Vec::new()
    }

    /// Returns the workspace-relative file path for a known `FunctionNode::id`, if any.
    pub fn file_path_for_node(&self, node_id: &str) -> Option<&str> {
        self.method_file_paths.get(node_id).map(String::as_str)
    }
}

fn strip_generic_suffix(ty: &str) -> &str {
    ty.split('<').next().unwrap_or(ty).trim()
}

fn arity_overlaps(a: &FunctionNode, b: &FunctionNode) -> bool {
    let a_max = a.max_arity.unwrap_or(usize::MAX);
    let b_max = b.max_arity.unwrap_or(usize::MAX);
    a.min_arity <= b_max && b.min_arity <= a_max
}

fn make_external_node(owner_type: &str, method_name: &str) -> FunctionNode {
    FunctionNode {
        id: format!("<external>::{owner_type}::{method_name}"),
        name: method_name.to_string(),
        owner_type: Some(owner_type.to_string()),
        namespace_or_module: None,
        file_path: "<external>".to_string(),
        line: 0,
        end_line: 0,
        role: NodeRole::External,
        is_user_code: false,
        is_async: false,
        inputs: Vec::new(),
        min_arity: 0,
        max_arity: None,
        return_type: None,
        resolved_implementations: Vec::new(),
    }
}
