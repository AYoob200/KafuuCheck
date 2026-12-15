//! `petgraph`-backed `WorkspaceGraph`, `FunctionMap` subgraph builder, and reverse blast radius.

use crate::error::{KafuuError, KafuuResult};
use crate::indexer::symbol_table::SymbolTable;
use crate::model::{
    CallEdge, DataFlowGraph, DispatchKind, EdgeConfidence, EndpointMeta, FunctionMap, FunctionNode,
    MapConfidenceSummary,
};
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::EdgeRef;
use petgraph::Direction;
use std::collections::{HashMap, HashSet, VecDeque};

/// Edge weight stored inside `WorkspaceGraph`'s `petgraph::DiGraph`.
#[derive(Debug, Clone)]
pub struct CallEdgeWeight {
    /// 1-based line number of the call site in the caller.
    pub call_site_line: usize,
    /// Resolution mechanism.
    pub dispatch_kind: DispatchKind,
    /// Static confidence tier.
    pub confidence: EdgeConfidence,
}

/// Workspace-wide directed call graph backed by `petgraph::DiGraph`.
#[derive(Debug, Clone)]
pub struct WorkspaceGraph {
    graph: DiGraph<FunctionNode, CallEdgeWeight>,
    node_indices: HashMap<String, NodeIndex>,
}

impl WorkspaceGraph {
    /// Builds the workspace-wide `DiGraph` from a `SymbolTable`.
    pub fn build(symbol_table: &SymbolTable) -> Self {
        let mut graph = DiGraph::new();
        let mut node_indices = HashMap::new();

        let mut sorted_ids: Vec<&String> = symbol_table.nodes.keys().collect();
        sorted_ids.sort();

        for id in sorted_ids {
            if let Some(node) = symbol_table.nodes.get(id) {
                let idx = graph.add_node(node.clone());
                node_indices.insert(id.clone(), idx);
            }
        }

        let user_node_ids: Vec<String> = symbol_table
            .nodes
            .values()
            .filter(|n| n.is_user_code)
            .map(|n| n.id.clone())
            .collect();

        for caller_id in user_node_ids {
            let Some(&caller_idx) = node_indices.get(&caller_id) else {
                continue;
            };
            let calls = symbol_table.resolve_calls_for_node(&caller_id);
            for call in calls {
                let target_idx = if let Some(&existing_idx) = node_indices.get(&call.target_node.id)
                {
                    existing_idx
                } else {
                    let id = call.target_node.id.clone();
                    let idx = graph.add_node(call.target_node);
                    node_indices.insert(id, idx);
                    idx
                };

                graph.add_edge(
                    caller_idx,
                    target_idx,
                    CallEdgeWeight {
                        call_site_line: call.call_site_line,
                        dispatch_kind: call.dispatch_kind,
                        confidence: call.confidence,
                    },
                );
            }
        }

        Self {
            graph,
            node_indices,
        }
    }

    /// Extracts a reachable `FunctionMap` subgraph starting from `endpoint.entry_node_id`,
    /// distinguishing true back-edge cycles (`is_cycle = true`) from DAG diamond convergence.
    pub fn build_function_map(&self, endpoint: &EndpointMeta) -> KafuuResult<FunctionMap> {
        let Some(&entry_idx) = self.node_indices.get(&endpoint.entry_node_id) else {
            return Err(KafuuError::EndpointNotFound {
                endpoint_id: endpoint.endpoint_id.clone(),
            });
        };

        let mut nodes = HashMap::new();
        let mut edges = Vec::new();
        let mut active_ancestors = HashSet::new();
        let mut expanded_nodes = HashSet::new();

        if let Some(entry_node) = self.graph.node_weight(entry_idx) {
            nodes.insert(entry_node.id.clone(), entry_node.clone());
            active_ancestors.insert(entry_node.id.clone());
            expanded_nodes.insert(entry_node.id.clone());
            self.dfs_subgraph(
                entry_idx,
                &mut active_ancestors,
                &mut expanded_nodes,
                &mut nodes,
                &mut edges,
            );
            active_ancestors.remove(&entry_node.id);
        }

        edges.sort_by(|a, b| {
            a.from
                .cmp(&b.from)
                .then_with(|| a.call_site_line.cmp(&b.call_site_line))
                .then_with(|| a.to.cmp(&b.to))
        });

        let map_confidence = MapConfidenceSummary::from_edges(&edges);

        Ok(FunctionMap {
            endpoint: endpoint.clone(),
            nodes,
            edges,
            map_confidence,
            data_flow: DataFlowGraph::default(),
        })
    }

    /// Extracts a `FunctionMap` and populates its cross-function `DataFlowGraph`.
    pub fn extract_function_map_with_dataflow(
        &self,
        endpoint: &EndpointMeta,
        symbol_table: &SymbolTable,
    ) -> KafuuResult<FunctionMap> {
        let mut map = self.build_function_map(endpoint)?;
        map.data_flow =
            crate::indexer::dataflow_builder::build_endpoint_dataflow(endpoint, &map, symbol_table);
        Ok(map)
    }

    fn dfs_subgraph(
        &self,
        from_idx: NodeIndex,
        active_ancestors: &mut HashSet<String>,
        expanded_nodes: &mut HashSet<String>,
        nodes: &mut HashMap<String, FunctionNode>,
        edges: &mut Vec<CallEdge>,
    ) {
        let Some(from_node) = self.graph.node_weight(from_idx) else {
            return;
        };
        let from_id = from_node.id.clone();

        let mut outgoing: Vec<_> = self
            .graph
            .edges_directed(from_idx, Direction::Outgoing)
            .collect();
        outgoing.sort_by(|a, b| {
            let ta = self
                .graph
                .node_weight(a.target())
                .map_or("", |n| n.id.as_str());
            let tb = self
                .graph
                .node_weight(b.target())
                .map_or("", |n| n.id.as_str());
            a.weight()
                .call_site_line
                .cmp(&b.weight().call_site_line)
                .then_with(|| ta.cmp(tb))
        });

        for edge_ref in outgoing {
            let to_idx = edge_ref.target();
            let Some(to_node) = self.graph.node_weight(to_idx) else {
                continue;
            };
            let to_id = to_node.id.clone();
            nodes.insert(from_id.clone(), from_node.clone());
            nodes.insert(to_id.clone(), to_node.clone());

            let weight = edge_ref.weight();
            if active_ancestors.contains(&to_id) {
                edges.push(CallEdge {
                    from: from_id.clone(),
                    to: to_id,
                    call_site_line: weight.call_site_line,
                    is_cycle: true,
                    dispatch_kind: weight.dispatch_kind,
                    confidence: weight.confidence,
                });
            } else {
                edges.push(CallEdge {
                    from: from_id.clone(),
                    to: to_id.clone(),
                    call_site_line: weight.call_site_line,
                    is_cycle: false,
                    dispatch_kind: weight.dispatch_kind,
                    confidence: weight.confidence,
                });

                if to_node.is_user_code && expanded_nodes.insert(to_id.clone()) {
                    active_ancestors.insert(to_id.clone());
                    self.dfs_subgraph(to_idx, active_ancestors, expanded_nodes, nodes, edges);
                    active_ancestors.remove(&to_id);
                }
            }
        }
    }

    /// Computes all HTTP endpoints transitively affected by an edit at `(rel_file_path, line)`.
    pub fn affected_endpoints(
        &self,
        endpoints: &[EndpointMeta],
        rel_file_path: &str,
        line: usize,
    ) -> Vec<EndpointMeta> {
        let normalized = rel_file_path
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_string();

        let target_node_idx = self
            .graph
            .node_indices()
            .filter_map(|idx| {
                let node = self.graph.node_weight(idx)?;
                if node.is_user_code
                    && node.file_path == normalized
                    && line >= node.line
                    && line <= node.end_line
                {
                    let span = node.end_line.saturating_sub(node.line);
                    Some((span, idx))
                } else {
                    None
                }
            })
            .min_by_key(|(span, _)| *span)
            .map(|(_, idx)| idx);

        let Some(start_idx) = target_node_idx else {
            return Vec::new();
        };

        let mut visited: HashSet<NodeIndex> = HashSet::new();
        let mut reachable_ids: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<NodeIndex> = VecDeque::new();

        visited.insert(start_idx);
        queue.push_back(start_idx);

        while let Some(curr) = queue.pop_front() {
            if let Some(node) = self.graph.node_weight(curr) {
                reachable_ids.insert(node.id.clone());
            }
            for edge in self.graph.edges_directed(curr, Direction::Incoming) {
                let caller = edge.source();
                if visited.insert(caller) {
                    queue.push_back(caller);
                }
            }
        }

        let mut affected: Vec<EndpointMeta> = endpoints
            .iter()
            .filter(|ep| reachable_ids.contains(&ep.entry_node_id))
            .cloned()
            .collect();
        affected.sort_by(|a, b| a.endpoint_id.cmp(&b.endpoint_id));
        affected
    }
}
