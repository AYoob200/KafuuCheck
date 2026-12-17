//! Domain models for ephemeral Cloudflare Quick Tunnel team sharing.

use serde::{Deserialize, Serialize};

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
}

impl TunnelStatus {
    /// Returns a copy of this status with host-only secrets stripped for remote callers.
    pub fn redacted_for_remote(&self) -> Self {
        let mut cloned = self.clone();
        cloned.share_url_with_token = None;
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
            target_url: Some("http://127.0.0.1:7070".to_string()),
            read_only: true,
            auth_enabled: true,
            share_url_with_token: Some(
                "https://bright-fox.trycloudflare.com/?token=secret".to_string(),
            ),
            started_at_epoch_ms: Some(1_797_510_000_000),
        };

        let redacted = status.redacted_for_remote();
        assert!(redacted.share_url_with_token.is_none());
        assert_eq!(redacted.public_url, status.public_url);
        assert_eq!(redacted.active, true);
        assert_eq!(redacted.read_only, true);
    }
}
