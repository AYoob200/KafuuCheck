//! Cross-function `DataFlowGraph` builder tracing HTTP inputs and return-value lineage.

use crate::indexer::symbol_table::SymbolTable;
use crate::model::{
    ArgFlowBinding, DataFlowGraph, DataFlowOrigin, DispatchKind, EndpointMeta, FunctionMap,
    NodeDataFlow, ParamLocation,
};
use crate::parser::ExtractedArg;
use std::collections::{HashMap, HashSet, VecDeque};

/// Builds a cross-function `DataFlowGraph` for `endpoint` using its `FunctionMap` and `SymbolTable`.
pub fn build_endpoint_dataflow(
    endpoint: &EndpointMeta,
    map: &FunctionMap,
    symbol_table: &SymbolTable,
) -> DataFlowGraph {
    let mut entry_bindings: Vec<(String, DataFlowOrigin)> = Vec::new();
    let mut node_param_origins: HashMap<String, HashMap<String, Vec<DataFlowOrigin>>> =
        HashMap::new();

    // 1. Seed HTTP entry parameter origins
    let entry_map = node_param_origins
        .entry(endpoint.entry_node_id.clone())
        .or_default();

    for param in &endpoint.parameters {
        let origin = match param.location {
            ParamLocation::Path => DataFlowOrigin::HttpPath {
                param: param.name.clone(),
            },
            ParamLocation::Query => DataFlowOrigin::HttpQuery {
                param: param.name.clone(),
            },
            ParamLocation::Header | ParamLocation::Cookie => DataFlowOrigin::HttpHeader {
                header: param.name.clone(),
            },
        };
        entry_bindings.push((param.code_param_name.clone(), origin.clone()));
        entry_map.insert(param.code_param_name.clone(), vec![origin]);
    }

    if let Some(ref rb) = endpoint.request_body {
        if let Some(ref code_param) = rb.code_param_name {
            let origin = DataFlowOrigin::HttpBody { field_path: None };
            entry_bindings.push((code_param.clone(), origin.clone()));
            entry_map.insert(code_param.clone(), vec![origin]);
        }
    }

    // 2. Forward BFS propagation along CallEdges
    let mut edges_by_from: HashMap<&str, Vec<&_>> = HashMap::new();
    for edge in &map.edges {
        edges_by_from
            .entry(edge.from.as_str())
            .or_default()
            .push(edge);
    }

    let mut edge_bindings: Vec<ArgFlowBinding> = Vec::new();
    let mut node_local_origins: HashMap<String, HashMap<String, Vec<DataFlowOrigin>>> =
        HashMap::new();
    let mut queue: VecDeque<String> = VecDeque::new();
    let mut processed_edges: HashSet<(String, String, usize)> = HashSet::new();

    queue.push_back(endpoint.entry_node_id.clone());

    while let Some(caller_id) = queue.pop_front() {
        let caller_params = node_param_origins
            .get(&caller_id)
            .cloned()
            .unwrap_or_default();

        // Compute caller local variable origins from ExtractedMethod::local_flows
        let mut locals = node_local_origins
            .get(&caller_id)
            .cloned()
            .unwrap_or_default();
        if let Some(ext_method) = symbol_table.extracted_method(&caller_id) {
            for lf in &ext_method.local_flows {
                let mut resolved = Vec::new();
                if let Some(line) = lf.source_call_line {
                    if let Some(out_edges) = edges_by_from.get(caller_id.as_str()) {
                        for edge in out_edges {
                            if edge.call_site_line == line {
                                resolved.push(DataFlowOrigin::CallReturn {
                                    from_node_id: edge.to.clone(),
                                    call_site_line: line,
                                });
                            }
                        }
                    }
                }
                if resolved.is_empty() {
                    if let Some(ref src_arg) = lf.source_expr {
                        resolved = resolve_extracted_arg(src_arg, &caller_params, &locals);
                    }
                }
                if !resolved.is_empty() {
                    locals.insert(lf.target_var.clone(), resolved);
                }
            }
        }
        node_local_origins.insert(caller_id.clone(), locals.clone());

        let Some(outgoing) = edges_by_from.get(caller_id.as_str()) else {
            continue;
        };
        let ext_caller = symbol_table.extracted_method(&caller_id);

        for edge in outgoing {
            let edge_key = (edge.from.clone(), edge.to.clone(), edge.call_site_line);
            if !processed_edges.insert(edge_key) {
                continue;
            }

            let call_site = ext_caller.and_then(|m| {
                m.calls
                    .iter()
                    .find(|c| c.call_site_line == edge.call_site_line)
            });

            let callee_node = map.nodes.get(&edge.to);
            let mut callee_changed = false;

            if let Some(cs) = call_site {
                // Special handling for FrameworkBus (MediatR Send / NestJS QueryBus execute)
                if edge.dispatch_kind == DispatchKind::FrameworkBus {
                    if let Some(first_arg) = cs.args.first() {
                        let origins = if let Some(ref dto_name) = first_arg.constructed_type {
                            let mut field_origins = Vec::new();
                            for (idx, carg) in first_arg.constructor_args.iter().enumerate() {
                                let arg_origins =
                                    resolve_extracted_arg(carg, &caller_params, &locals);
                                for o in arg_origins {
                                    field_origins.push((format!("arg{idx}"), o));
                                }
                            }
                            if field_origins.is_empty() {
                                resolve_extracted_arg(first_arg, &caller_params, &locals)
                            } else {
                                vec![DataFlowOrigin::ConstructedDto {
                                    dto_name: dto_name.clone(),
                                    field_origins,
                                }]
                            }
                        } else {
                            resolve_extracted_arg(first_arg, &caller_params, &locals)
                        };

                        let (callee_param_name, callee_param_type) = callee_node
                            .and_then(|n| n.inputs.first())
                            .map(|p| (Some(p.name.clone()), Some(p.type_name.clone())))
                            .unwrap_or((None, None));

                        edge_bindings.push(ArgFlowBinding {
                            from_node_id: edge.from.clone(),
                            to_node_id: edge.to.clone(),
                            call_site_line: edge.call_site_line,
                            arg_index: 0,
                            caller_expression: first_arg.raw_expr.clone(),
                            callee_param_name: callee_param_name.clone(),
                            callee_param_type,
                            root_origins: origins.clone(),
                        });

                        if let Some(pname) = callee_param_name {
                            let target_map = node_param_origins.entry(edge.to.clone()).or_default();
                            let entry = target_map.entry(pname).or_default();
                            for o in origins {
                                if !entry.contains(&o) {
                                    entry.push(o);
                                    callee_changed = true;
                                }
                            }
                        }
                    }
                } else {
                    for (arg_idx, arg) in cs.args.iter().enumerate() {
                        let origins = resolve_extracted_arg(arg, &caller_params, &locals);
                        let (callee_param_name, callee_param_type) = callee_node
                            .and_then(|n| n.inputs.get(arg_idx))
                            .map(|p| (Some(p.name.clone()), Some(p.type_name.clone())))
                            .unwrap_or((None, None));

                        edge_bindings.push(ArgFlowBinding {
                            from_node_id: edge.from.clone(),
                            to_node_id: edge.to.clone(),
                            call_site_line: edge.call_site_line,
                            arg_index: arg_idx,
                            caller_expression: arg.raw_expr.clone(),
                            callee_param_name: callee_param_name.clone(),
                            callee_param_type,
                            root_origins: origins.clone(),
                        });

                        if let Some(pname) = callee_param_name {
                            let target_map = node_param_origins.entry(edge.to.clone()).or_default();
                            let entry = target_map.entry(pname).or_default();
                            for o in origins {
                                if !entry.contains(&o) {
                                    entry.push(o);
                                    callee_changed = true;
                                }
                            }
                        }
                    }
                }
            }

            if callee_changed || !node_local_origins.contains_key(&edge.to) {
                queue.push_back(edge.to.clone());
            }
        }
    }

    // 3. Build per-node DataFlow summaries & return origins
    let mut node_flows: HashMap<String, NodeDataFlow> = HashMap::new();
    for node_id in map.nodes.keys() {
        let param_map = node_param_origins.get(node_id).cloned().unwrap_or_default();
        let locals = node_local_origins.get(node_id).cloned().unwrap_or_default();

        let mut incoming_param_origins: Vec<(String, Vec<DataFlowOrigin>)> =
            param_map.clone().into_iter().collect();
        incoming_param_origins.sort_by(|a, b| a.0.cmp(&b.0));

        let mut return_origins = Vec::new();
        let mut transformations = Vec::new();

        if let Some(ext_method) = symbol_table.extracted_method(node_id) {
            for lf in &ext_method.local_flows {
                if let Some(ref call_m) = lf.source_call_method {
                    transformations.push(format!("{} = {}()", lf.target_var, call_m));
                }
            }
            for rf in &ext_method.return_flows {
                if let Some(ref ident) = rf.returned_ident {
                    if let Some(origs) = locals.get(ident).or_else(|| param_map.get(ident)) {
                        for o in origs {
                            if !return_origins.contains(o) {
                                return_origins.push(o.clone());
                            }
                        }
                    }
                } else if rf.returned_call_method.is_some() {
                    if let Some(out_edges) = edges_by_from.get(node_id.as_str()) {
                        for edge in out_edges {
                            if edge.call_site_line == rf.line {
                                let o = DataFlowOrigin::CallReturn {
                                    from_node_id: edge.to.clone(),
                                    call_site_line: edge.call_site_line,
                                };
                                if !return_origins.contains(&o) {
                                    return_origins.push(o);
                                }
                            }
                        }
                    }
                }
            }
        }

        node_flows.insert(
            node_id.clone(),
            NodeDataFlow {
                node_id: node_id.clone(),
                incoming_param_origins,
                return_origins,
                transformations,
            },
        );
    }

    let response_origins = node_flows
        .get(&endpoint.entry_node_id)
        .map(|nf| nf.return_origins.clone())
        .unwrap_or_default();

    DataFlowGraph {
        entry_bindings,
        edge_bindings,
        node_flows,
        response_origins,
    }
}

fn resolve_extracted_arg(
    arg: &ExtractedArg,
    param_origins: &HashMap<String, Vec<DataFlowOrigin>>,
    local_origins: &HashMap<String, Vec<DataFlowOrigin>>,
) -> Vec<DataFlowOrigin> {
    if arg.is_auth_claim {
        return vec![DataFlowOrigin::AuthClaim {
            expression: arg.raw_expr.clone(),
        }];
    }

    if let Some(ref root) = arg.root_ident {
        let base_origins = local_origins
            .get(root)
            .or_else(|| param_origins.get(root))
            .cloned()
            .unwrap_or_else(|| {
                vec![DataFlowOrigin::NodeParam {
                    param_name: root.clone(),
                }]
            });

        if arg.member_path.is_empty() {
            return base_origins;
        }

        let path_str = arg.member_path.join(".");
        return base_origins
            .into_iter()
            .map(|o| match o {
                DataFlowOrigin::HttpBody { field_path: None } => DataFlowOrigin::HttpBody {
                    field_path: Some(path_str.clone()),
                },
                DataFlowOrigin::HttpBody {
                    field_path: Some(existing),
                } => DataFlowOrigin::HttpBody {
                    field_path: Some(format!("{existing}.{path_str}")),
                },
                DataFlowOrigin::ConstructedDto { field_origins, .. } => {
                    // Unwrap single-arg query/command DTO field access like query.Id
                    field_origins
                        .first()
                        .map(|(_, inner)| inner.clone())
                        .unwrap_or(DataFlowOrigin::NodeParam {
                            param_name: format!("{root}.{path_str}"),
                        })
                }
                other => other,
            })
            .collect();
    }

    if let Some(ref dto_name) = arg.constructed_type {
        let mut field_origins = Vec::new();
        for (idx, carg) in arg.constructor_args.iter().enumerate() {
            for o in resolve_extracted_arg(carg, param_origins, local_origins) {
                field_origins.push((format!("arg{idx}"), o));
            }
        }
        return vec![DataFlowOrigin::ConstructedDto {
            dto_name: dto_name.clone(),
            field_origins,
        }];
    }

    let trimmed = arg.raw_expr.trim();
    if trimmed.starts_with('"')
        || trimmed.starts_with('\'')
        || trimmed == "true"
        || trimmed == "false"
        || trimmed == "null"
        || trimmed.parse::<f64>().is_ok()
    {
        return vec![DataFlowOrigin::Literal {
            preview: trimmed.to_string(),
        }];
    }

    vec![DataFlowOrigin::Unknown {
        expression: arg.raw_expr.clone(),
    }]
}
