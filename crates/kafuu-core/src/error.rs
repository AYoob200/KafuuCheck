use std::path::PathBuf;
use thiserror::Error;

/// Unified result alias used across all `kafuu-core` subsystems.
pub type KafuuResult<T> = Result<T, KafuuError>;

/// Canonical error taxonomy for the KafuuCheck core engine.
#[derive(Debug, Error)]
pub enum KafuuError {
    /// Target workspace has not been indexed yet.
    #[error("workspace has not been indexed yet")]
    WorkspaceNotIndexed,

    /// Workspace directory does not exist or cannot be accessed.
    #[error("invalid workspace path '{path}': {reason}")]
    InvalidWorkspace { path: PathBuf, reason: String },

    /// Configuration file (`kafuu.toml`) parsing, validation, or env-var interpolation error.
    #[error("configuration error: {0}")]
    Config(String),

    /// Requested endpoint ID was not found in the active workspace index.
    #[error("endpoint not found: '{endpoint_id}'")]
    EndpointNotFound { endpoint_id: String },

    /// Invalid input parameter supplied by caller.
    #[error("invalid parameter: {0}")]
    InvalidInput(String),

    /// Static parser or Tree-sitter query failure.
    #[error("parser error in '{file}': {reason}")]
    Parser { file: String, reason: String },

    /// Contract loading (OpenAPI or baseline snapshot) or schema compilation failure.
    #[error("contract error: {0}")]
    Contract(String),

    /// Runtime HTTP probe execution failure (unreachable server, DNS, TLS, or timeout).
    #[error("HTTP probe failed for '{url}': {reason}")]
    HttpProbe { url: String, reason: String },

    /// Standard filesystem I/O failure with path context.
    #[error("I/O error at '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    /// JSON serialization or deserialization failure.
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    /// Security boundary violation (e.g. path traversal outside workspace root).
    #[error("security violation: {0}")]
    SecurityViolation(String),
}
