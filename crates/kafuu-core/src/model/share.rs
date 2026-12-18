//! Domain models for ephemeral Cloudflare Quick Tunnel team sharing.

use serde::{Deserialize, Serialize};

/// Transport protocol used by `cloudflared` when connecting to Cloudflare edge.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ShareProtocol {
    /// HTTP/2 over TCP/443 (recommended; avoids UDP/7844 firewall blocks).
    #[default]
    Http2,
    /// QUIC over UDP/7844.
    Quic,
    /// Let `cloudflared` auto-negotiate (tries QUIC first, then falls back).
    Auto,
}

impl ShareProtocol {
    /// Returns the exact `--protocol` CLI argument accepted by `cloudflared`.
    pub const fn as_cli_arg(self) -> &'static str {
        match self {
            Self::Http2 => "http2",
            Self::Quic => "quic",
            Self::Auto => "auto",
        }
    }
}

/// Target service exposed by an ephemeral Cloudflare Quick Tunnel.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ShareTarget {
    /// Expose the local KafuuCheck Studio (`kafuu serve`) HTTP/WS server.
    #[default]
    Studio,
    /// Expose the local target backend (`server.base_url`) directly.
    Api,
}

/// Live status snapshot of the active Cloudflare Quick Tunnel.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TunnelStatus {
    /// Whether a tunnel process is currently running.
    pub active: bool,
    /// Assigned public `https://*.trycloudflare.com` URL when active.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
    /// Selected target mode (`studio` or `api`).
    pub target: ShareTarget,
    /// Active `cloudflared` transport protocol (`http2`, `quic`, or `auto`).
    #[serde(default)]
    pub protocol: ShareProtocol,
    /// Local URL the tunnel forwards traffic to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_url: Option<String>,
    /// Whether remote guests are restricted to read-only / safe operations.
    pub read_only: bool,
    /// Whether token/PIN authentication is enforced for remote guests.
    pub auth_enabled: bool,
    /// One-click tokenized share URL; populated ONLY for local host callers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub share_url_with_token: Option<String>,
    /// Unix timestamp (ms) when the tunnel became ready.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_epoch_ms: Option<u64>,
    /// Most recent unresolved connection/retry error reported by `cloudflared` (host-only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Bounded recent warning/retry lines surfaced from `cloudflared` stderr (host-only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl TunnelStatus {
    /// Returns a copy of this status with host-only secrets and diagnostics stripped for remote callers.
    pub fn redacted_for_remote(&self) -> Self {
        let mut cloned = self.clone();
        cloned.share_url_with_token = None;
        cloned.last_error = None;
        cloned.warnings.clear();
        cloned
    }
}

/// Options accepted by the `share/start` JSON-RPC method.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ShareStartOptions {
    /// Optional target override (`studio` or `api`).
    #[serde(default)]
    pub target: Option<ShareTarget>,
    /// Optional `cloudflared` transport protocol override (`http2`, `quic`, or `auto`).
    #[serde(default)]
    pub protocol: Option<ShareProtocol>,
    /// Optional read-only restriction override.
    #[serde(default)]
    pub read_only: Option<bool>,
    /// Optional token requirement override.
    #[serde(default)]
    pub require_token: Option<bool>,
    /// Optional explicit access token/PIN.
    #[serde(default)]
    pub token: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn redacted_for_remote_strips_token_url() {
        let status = TunnelStatus {
            active: true,
            public_url: Some("https://bright-fox.trycloudflare.com".to_string()),
            target: ShareTarget::Studio,
            protocol: ShareProtocol::Http2,
            target_url: Some("http://127.0.0.1:7070".to_string()),
            read_only: true,
            auth_enabled: true,
            share_url_with_token: Some(
                "https://bright-fox.trycloudflare.com/?token=secret".to_string(),
            ),
            started_at_epoch_ms: Some(1_797_510_000_000),
            last_error: Some("ERR Failed to dial a quic connection".to_string()),
            warnings: vec!["WRN Retrying connection".to_string()],
        };

        let redacted = status.redacted_for_remote();
        assert!(redacted.share_url_with_token.is_none());
        assert!(redacted.last_error.is_none());
        assert!(redacted.warnings.is_empty());
        assert_eq!(redacted.public_url, status.public_url);
        assert_eq!(redacted.protocol, ShareProtocol::Http2);
        assert_eq!(redacted.active, true);
        assert_eq!(redacted.read_only, true);
    }

    #[test]
    fn share_protocol_defaults_to_http2_and_serializes_lowercase() {
        assert_eq!(ShareProtocol::default(), ShareProtocol::Http2);
        assert_eq!(ShareProtocol::Http2.as_cli_arg(), "http2");
        assert_eq!(ShareProtocol::Quic.as_cli_arg(), "quic");
        assert_eq!(ShareProtocol::Auto.as_cli_arg(), "auto");

        let parsed: ShareStartOptions =
            serde_json::from_str(r#"{"target":"studio","protocol":"quic"}"#).unwrap();
        assert_eq!(parsed.protocol, Some(ShareProtocol::Quic));
    }
}
