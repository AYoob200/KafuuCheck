//! Canonical route normalizer bridging ASP.NET Core, NestJS, and OpenAPI templates.

/// Normalized route pair containing both a human-readable display route and canonical join key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedRoute {
    /// Clean human-readable route preserving parameter names, e.g. `"/api/orders/{id}"`.
    pub display_route: String,
    /// Canonical join key with lowercase static segments and `{}` parameter placeholders,
    /// e.g. `"/api/orders/{}"`.
    pub canonical_route: String,
}

fn strip_controller_suffix(controller_name: &str) -> String {
    let trimmed = controller_name.trim();
    if trimmed.len() >= "controller".len()
        && trimmed[trimmed.len() - "controller".len()..].eq_ignore_ascii_case("controller")
    {
        trimmed[..trimmed.len() - "controller".len()].to_ascii_lowercase()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

fn expand_tokens(
    segment: &str,
    controller_name: Option<&str>,
    action_name: Option<&str>,
) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut rest = segment;

    while let Some(open_idx) = rest.find('[') {
        out.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx..];
        if let Some(close_idx) = after_open.find(']') {
            let token = &after_open[1..close_idx];
            if token.eq_ignore_ascii_case("controller") {
                if let Some(ctrl) = controller_name {
                    out.push_str(&strip_controller_suffix(ctrl));
                } else {
                    out.push_str("[controller]");
                }
            } else if token.eq_ignore_ascii_case("action") {
                if let Some(action) = action_name {
                    out.push_str(&action.trim().to_ascii_lowercase());
                } else {
                    out.push_str("[action]");
                }
            } else {
                out.push_str(&after_open[..=close_idx]);
            }
            rest = &after_open[close_idx + 1..];
        } else {
            out.push_str(after_open);
            rest = "";
            break;
        }
    }

    out.push_str(rest);
    out
}

fn normalize_braced_param(seg: &str) -> String {
    let inner = &seg[1..seg.len() - 1];
    let no_catchall = inner.trim_start_matches('*');
    let before_constraint = no_catchall
        .split([':', '='])
        .next()
        .unwrap_or(no_catchall)
        .trim();
    let clean = before_constraint.trim_end_matches('?');
    format!("{{{clean}}}")
}

fn normalize_colon_param(seg: &str) -> String {
    let inner = &seg[1..];
    let before_regex = inner.split('(').next().unwrap_or(inner).trim();
    let clean = before_regex.trim_end_matches('?');
    format!("{{{clean}}}")
}

/// Normalizes a controller prefix + method route into `NormalizedRoute`.
pub fn normalize_route(
    controller_prefix: Option<&str>,
    method_route: Option<&str>,
    controller_name: Option<&str>,
    action_name: Option<&str>,
) -> NormalizedRoute {
    let prefix = controller_prefix.map(str::trim).unwrap_or("");
    let method = method_route.map(str::trim).unwrap_or("");

    let combined = if method.starts_with('/') || method.starts_with("~/") || prefix.is_empty() {
        method.to_string()
    } else if method.is_empty() {
        prefix.to_string()
    } else {
        format!(
            "{}/{}",
            prefix.trim_end_matches('/'),
            method.trim_start_matches('/')
        )
    };

    let expanded = expand_tokens(&combined, controller_name, action_name);

    let mut display_segments = Vec::new();
    let mut canonical_segments = Vec::new();

    for raw_seg in expanded.split('/') {
        let seg = raw_seg.trim();
        if seg.is_empty() || seg == "~" {
            continue;
        }

        if seg.starts_with('{') && seg.ends_with('}') && seg.len() >= 2 {
            display_segments.push(normalize_braced_param(seg));
            canonical_segments.push("{}".to_string());
        } else if seg.starts_with(':') && seg.len() >= 2 {
            display_segments.push(normalize_colon_param(seg));
            canonical_segments.push("{}".to_string());
        } else if seg == "*" {
            display_segments.push("*".to_string());
            canonical_segments.push("{}".to_string());
        } else {
            display_segments.push(seg.to_string());
            canonical_segments.push(seg.to_ascii_lowercase());
        }
    }

    if display_segments.is_empty() {
        NormalizedRoute {
            display_route: "/".to_string(),
            canonical_route: "/".to_string(),
        }
    } else {
        NormalizedRoute {
            display_route: format!("/{}", display_segments.join("/")),
            canonical_route: format!("/{}", canonical_segments.join("/")),
        }
    }
}

/// Normalizes an OpenAPI path template (e.g. `"/api/Orders/{order_id}/"`) into `NormalizedRoute`.
pub fn normalize_openapi_path(openapi_path: &str) -> NormalizedRoute {
    normalize_route(None, Some(openapi_path), None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn normalizes_aspnet_controller_tokens_and_constraints() {
        let norm = normalize_route(
            Some("api/[controller]"),
            Some("{id:guid}"),
            Some("OrdersController"),
            Some("GetById"),
        );
        assert_eq!(norm.display_route, "/api/orders/{id}");
        assert_eq!(norm.canonical_route, "/api/orders/{}");
    }

    #[test]
    fn normalizes_aspnet_override_route() {
        let norm = normalize_route(
            Some("api/[controller]"),
            Some("~/healthz"),
            Some("OrdersController"),
            None,
        );
        assert_eq!(norm.display_route, "/healthz");
        assert_eq!(norm.canonical_route, "/healthz");
    }

    #[test]
    fn normalizes_nestjs_colon_params_and_regex_groups() {
        let norm = normalize_route(
            Some("api/orders"),
            Some(":orderId(\\d+)/items/:itemId?"),
            None,
            None,
        );
        assert_eq!(norm.display_route, "/api/orders/{orderId}/items/{itemId}");
        assert_eq!(norm.canonical_route, "/api/orders/{}/items/{}");
    }

    #[test]
    fn openapi_path_matches_aspnet_and_nestjs_canonical_routes() {
        let openapi = normalize_openapi_path("/api/Orders/{order_id}/");
        assert_eq!(openapi.canonical_route, "/api/orders/{}");

        let aspnet = normalize_route(
            Some("api/[controller]"),
            Some("{id:guid}"),
            Some("OrdersController"),
            None,
        );
        let nest = normalize_route(Some("api/orders"), Some(":id"), None, None);

        assert_eq!(openapi.canonical_route, aspnet.canonical_route);
        assert_eq!(openapi.canonical_route, nest.canonical_route);
    }
}
