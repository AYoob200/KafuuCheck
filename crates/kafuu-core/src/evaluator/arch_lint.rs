//! Opt-in static architecture boundary linter (decoupled from runtime readiness scorecards).

use crate::config::ArchitectureRulesConfig;
use crate::model::{ArchViolation, FunctionMap};

/// Evaluates `FunctionMap` edges against `ArchitectureRulesConfig::forbid_calls`.
pub fn lint_architecture(
    maps: &[FunctionMap],
    rules: &ArchitectureRulesConfig,
) -> Vec<ArchViolation> {
    if !rules.enabled || rules.forbid_calls.is_empty() {
        return Vec::new();
    }

    let mut violations = Vec::new();
    for map in maps {
        for edge in &map.edges {
            let Some(from_node) = map.nodes.get(&edge.from) else {
                continue;
            };
            let Some(to_node) = map.nodes.get(&edge.to) else {
                continue;
            };

            let forbidden = rules
                .forbid_calls
                .iter()
                .any(|rule| rule.from == from_node.role && rule.to == to_node.role);

            if forbidden {
                violations.push(ArchViolation {
                    endpoint_id: map.endpoint.endpoint_id.clone(),
                    from_node_id: from_node.id.clone(),
                    from_role: from_node.role,
                    to_node_id: to_node.id.clone(),
                    to_role: to_node.role,
                    file_path: from_node.file_path.clone(),
                    line: edge.call_site_line,
                    message: format!(
                        "forbidden call from {:?} '{}' to {:?} '{}'",
                        from_node.role, from_node.name, to_node.role, to_node.name
                    ),
                });
            }
        }
    }

    violations.sort_by(|a, b| {
        a.file_path
            .cmp(&b.file_path)
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.endpoint_id.cmp(&b.endpoint_id))
            .then_with(|| a.from_node_id.cmp(&b.from_node_id))
            .then_with(|| a.to_node_id.cmp(&b.to_node_id))
    });
    violations.dedup();
    violations
}
