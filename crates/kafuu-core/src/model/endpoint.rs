//! HTTP endpoint metadata, method taxonomy, and guard/middleware descriptors.

use crate::error::KafuuError;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Standard HTTP request method supported by KafuuCheck endpoint discovery and probing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    /// HTTP GET method.
    Get,
    /// HTTP POST method.
    Post,
    /// HTTP PUT method.
    Put,
    /// HTTP DELETE method.
    Delete,
    /// HTTP PATCH method.
    Patch,
    /// HTTP HEAD method.
    Head,
    /// HTTP OPTIONS method.
    Options,
}

impl HttpMethod {
    /// Returns the canonical uppercase HTTP method string (`"GET"`, `"POST"`, etc.).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Patch => "PATCH",
            Self::Head => "HEAD",
            Self::Options => "OPTIONS",
        }
    }

    /// Returns `true` for state-mutating HTTP verbs (`POST`, `PUT`, `DELETE`, `PATCH`).
    pub fn is_mutating(&self) -> bool {
        matches!(self, Self::Post | Self::Put | Self::Delete | Self::Patch)
    }
}

impl fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HttpMethod {
    type Err = KafuuError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "GET" => Ok(Self::Get),
            "POST" => Ok(Self::Post),
            "PUT" => Ok(Self::Put),
            "DELETE" => Ok(Self::Delete),
            "PATCH" => Ok(Self::Patch),
            "HEAD" => Ok(Self::Head),
            "OPTIONS" => Ok(Self::Options),
            other => Err(KafuuError::InvalidInput(format!(
                "unsupported HTTP method '{other}'"
            ))),
        }
    }
}

/// Classification of an endpoint guard, filter, or middleware attachment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuardKind {
    /// Authentication or authorization guard (`[Authorize]`, `@UseGuards(...)`).
    Auth,
    /// Input validation pipe or attribute (`@UsePipes(...)`, `[ApiController]`).
    Validation,
    /// Request/response interceptor (`@UseInterceptors(...)`).
    Interceptor,
    /// Framework action/exception filter (`[ServiceFilter(...)]`, `@UseFilters(...)`).
    Filter,
    /// HTTP pipeline middleware.
    Middleware,
    /// Unclassified custom decorator or attribute.
    Custom,
}

/// Static metadata describing a single guard, filter, or middleware applied to an endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardInfo {
    /// Symbol or attribute name (e.g., `"Authorize"`, `"JwtAuthGuard"`).
    pub name: String,
    /// Semantic category of this guard.
    pub kind: GuardKind,
    /// Raw argument expressions captured from the decorator or attribute.
    pub arguments: Vec<String>,
}

/// Canonical metadata for a discovered HTTP endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointMeta {
    /// Deterministic endpoint identifier (`"{METHOD}:{canonical_route}"`).
    pub endpoint_id: String,
    /// HTTP method handled by this endpoint.
    pub http_method: HttpMethod,
    /// Original framework route template as written in source code.
    pub route_template: String,
    /// Canonicalized route template used for OpenAPI linking (`{}` placeholders).
    pub canonical_route: String,
    /// Framework identifier (e.g., `"aspnet_core"`, `"nestjs"`).
    pub framework: String,
    /// Source language identifier (e.g., `"csharp"`, `"typescript"`).
    pub language: String,
    /// Entry `FunctionNode::id` handling this endpoint.
    pub entry_node_id: String,
    /// Ordered list of guards, filters, and middlewares attached to this endpoint.
    pub guards_and_middlewares: Vec<GuardInfo>,
    /// Workspace-relative forward-slash path to the source file.
    pub file_path: String,
    /// 1-based line number of the endpoint handler declaration.
    pub line: usize,
}

impl EndpointMeta {
    /// Builds a deterministic endpoint ID from HTTP method and canonical route.
    pub fn build_endpoint_id(method: HttpMethod, canonical_route: &str) -> String {
        format!("{}:{}", method.as_str(), canonical_route)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn http_method_parsing_mutating_and_serialization() {
        assert_eq!("get".parse::<HttpMethod>().unwrap(), HttpMethod::Get);
        assert_eq!("Post".parse::<HttpMethod>().unwrap(), HttpMethod::Post);
        assert!("TRACE".parse::<HttpMethod>().is_err());

        assert!(!HttpMethod::Get.is_mutating());
        assert!(!HttpMethod::Head.is_mutating());
        assert!(!HttpMethod::Options.is_mutating());
        assert!(HttpMethod::Post.is_mutating());
        assert!(HttpMethod::Put.is_mutating());
        assert!(HttpMethod::Delete.is_mutating());
        assert!(HttpMethod::Patch.is_mutating());

        assert_eq!(serde_json::to_string(&HttpMethod::Get).unwrap(), r#""GET""#);
        assert_eq!(
            serde_json::to_string(&HttpMethod::Delete).unwrap(),
            r#""DELETE""#
        );
    }

    #[test]
    fn endpoint_id_builder_formats_method_and_route() {
        assert_eq!(
            EndpointMeta::build_endpoint_id(HttpMethod::Get, "/api/orders/{}"),
            "GET:/api/orders/{}"
        );
    }
}
