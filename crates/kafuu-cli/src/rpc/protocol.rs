use kafuu_core::KafuuError;
use serde::{Deserialize, Serialize};

pub const PARSE_ERROR: i32 = -32700;
pub const INVALID_REQUEST: i32 = -32600;
pub const METHOD_NOT_FOUND: i32 = -32601;
pub const INVALID_PARAMS: i32 = -32602;
pub const INTERNAL_ERROR: i32 = -32603;

pub const WORKSPACE_NOT_INDEXED: i32 = -32001;
pub const CONFIG_ERROR: i32 = -32002;
pub const CONTRACT_ERROR: i32 = -32003;
pub const HTTP_PROBE_ERROR: i32 = -32004;
pub const SECURITY_ERROR: i32 = -32005;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RpcId {
    Number(i64),
    String(String),
    Null,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RpcRequest {
    pub jsonrpc: String,
    pub id: Option<RpcId>,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct RpcErrorPayload {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

impl RpcErrorPayload {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn from_kafuu_error(err: KafuuError) -> Self {
        let message = err.to_string();
        let code = match err {
            KafuuError::WorkspaceNotIndexed => WORKSPACE_NOT_INDEXED,
            KafuuError::Config(_) => CONFIG_ERROR,
            KafuuError::Contract(_) => CONTRACT_ERROR,
            KafuuError::HttpProbe { .. } => HTTP_PROBE_ERROR,
            KafuuError::InvalidWorkspace { .. }
            | KafuuError::EndpointNotFound { .. }
            | KafuuError::InvalidInput(_) => INVALID_PARAMS,
            KafuuError::SecurityViolation(_) => SECURITY_ERROR,
            KafuuError::Parser { .. } | KafuuError::Io { .. } | KafuuError::Json(_) => {
                INTERNAL_ERROR
            }
        };
        Self::new(code, message)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RpcResponse {
    pub jsonrpc: &'static str,
    pub id: RpcId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcErrorPayload>,
}

impl RpcResponse {
    pub fn success(id: RpcId, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn error(id: RpcId, code: i32, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(RpcErrorPayload::new(code, message)),
        }
    }

    pub fn from_kafuu_error(id: RpcId, err: KafuuError) -> Self {
        Self {
            jsonrpc: "2.0",
            id,
            result: None,
            error: Some(RpcErrorPayload::from_kafuu_error(err)),
        }
    }
}
