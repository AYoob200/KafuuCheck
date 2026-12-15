//! HTTP endpoint metadata, method taxonomy, and guard/middleware descriptors.

use crate::error::KafuuError;
use crate::model::dto::FieldConstraint;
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

/// Location of an HTTP request parameter in a Swagger operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParamLocation {
    /// Route path segment (`{id}`).
    Path,
    /// URL query string parameter (`?page=1`).
    Query,
    /// HTTP request header (`X-Tenant-Id`).
    Header,
    /// HTTP cookie parameter.
    Cookie,
}

/// Typed HTTP parameter bound to an endpoint handler.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointParameter {
    /// External HTTP parameter name (e.g., `"id"`, `"X-Tenant-Id"`).
    pub name: String,
    /// Bound parameter identifier in source code.
    pub code_param_name: String,
    /// HTTP parameter location (`Path`, `Query`, `Header`, `Cookie`).
    pub location: ParamLocation,
    /// Declared parameter type name (e.g., `"Guid"`, `"int"`, `"string"`).
    pub type_name: String,
    /// `true` if required by the HTTP contract.
    pub required: bool,
    /// Optional default value text.
    pub default_value: Option<String>,
    /// Optional parameter documentation.
    pub description: Option<String>,
    /// Validation constraints extracted from code or OpenAPI.
    #[serde(default)]
    pub constraints: Vec<FieldConstraint>,
}

/// Request body schema and sample payload metadata for an endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestBodyMeta {
    /// Media type (e.g., `"application/json"`, `"multipart/form-data"`).
    pub content_type: String,
    /// Bound DTO type name in source code, if known.
    pub dto_type_name: Option<String>,
    /// Bound function parameter name in source code, if known.
    pub code_param_name: Option<String>,
    /// `true` if request body is required.
    pub required: bool,
    /// Compiled JSON Schema for the request body.
    pub json_schema: Option<serde_json::Value>,
    /// Pre-filled sample JSON payload for interactive testing.
    pub sample_json: Option<serde_json::Value>,
}

/// Canonical metadata for a discovered HTTP endpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Framework identifier (e.g., `"aspnet-core"`, `"nestjs"`).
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
    /// Swagger grouping tag (e.g., `"Orders"`, `"Auth"`).
    #[serde(default)]
    pub tag: String,
    /// Short operation summary from doc comments or `@ApiOperation`.
    #[serde(default)]
    pub summary: Option<String>,
    /// Detailed operation description.
    #[serde(default)]
    pub description: Option<String>,
    /// `true` if marked `[Obsolete]` or `@deprecated`.
    #[serde(default)]
    pub deprecated: bool,
    /// `true` if protected by an auth guard (`[Authorize]`, `@UseGuards`).
    #[serde(default)]
    pub requires_auth: bool,
    /// Typed path/query/header/cookie parameters.
    #[serde(default)]
    pub parameters: Vec<EndpointParameter>,
    /// Request body metadata, if any.
    #[serde(default)]
    pub request_body: Option<RequestBodyMeta>,
    /// Unwrapped success response DTO type name, if known.
    #[serde(default)]
    pub response_type: Option<String>,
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

    #[test]
    fn v1_endpoint_meta_json_deserializes_with_v2_defaults() {
        let v1_json = serde_json::json!({
            "endpointId": "GET:/api/orders/{}",
            "httpMethod": "GET",
            "routeTemplate": "/api/orders/{id}",
            "canonicalRoute": "/api/orders/{}",
            "framework": "aspnet-core",
            "language": "csharp",
            "entryNodeId": "OrdersController.cs::OrdersController::GetById(Guid)",
            "guardsAndMiddlewares": [],
            "filePath": "OrdersController.cs",
            "line": 12
        });

        let decoded: EndpointMeta = serde_json::from_value(v1_json).unwrap();
        assert_eq!(decoded.tag, "");
        assert!(!decoded.requires_auth);
        assert!(decoded.parameters.is_empty());
        assert!(decoded.request_body.is_none());
    }
}
