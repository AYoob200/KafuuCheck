//! Async Cloudflare Quick Tunnel (`cloudflared`) process manager.

use anyhow::{bail, Context, Result};
use kafuu_core::model::{ShareTarget, TunnelStatus};
use std::collections::VecDeque;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

const TRYCLOUDFLARE_SUFFIX: &str = ".trycloudflare.com";

/// Launch configuration for starting an ephemeral Cloudflare Quick Tunnel.
#[derive(Debug, Clone)]
pub struct TunnelLaunchSpec {
    /// Target mode (`studio` or `api`).
    pub target: ShareTarget,
    /// Local HTTP URL that `cloudflared` forwards traffic to.
    pub target_url: String,
    /// Optional explicit path to the `cloudflared` binary.
    pub cloudflared_bin: Option<PathBuf>,
    /// Maximum time to wait for `cloudflared` to emit a `*.trycloudflare.com` URL.
    pub startup_timeout: Duration,
    /// Whether remote guests are restricted to read-only operations.
    pub read_only: bool,
    /// Whether token/PIN authentication is enabled for remote guests.
    pub auth_enabled: bool,
    /// Optional access token appended to `share_url_with_token`.
    pub share_token: Option<String>,
}

struct ActiveTunnel {
    child: Child,
    stderr_task: JoinHandle<()>,
    status: TunnelStatus,
}

/// Thread-safe manager owning at most one active `cloudflared` Quick Tunnel child process.
#[derive(Default)]
pub struct TunnelManager {
    active: Arc<Mutex<Option<ActiveTunnel>>>,
}

impl std::fmt::Debug for TunnelManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TunnelManager").finish_non_exhaustive()
    }
}

impl TunnelManager {
    /// Creates a new idle `TunnelManager`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a new `cloudflared` Quick Tunnel and waits until its `*.trycloudflare.com` URL appears.
    pub async fn start(&self, spec: TunnelLaunchSpec) -> Result<TunnelStatus> {
        {
            let mut guard = self.active.lock().await;
            if let Some(existing) = guard.as_mut() {
                if matches!(existing.child.try_wait(), Ok(None)) {
                    bail!("a share tunnel is already running; stop it first");
                }
                existing.stderr_task.abort();
                *guard = None;
            }
        }

        let bin = spec
            .cloudflared_bin
            .clone()
            .unwrap_or_else(|| PathBuf::from("cloudflared"));

        let mut cmd = Command::new(&bin);
        cmd.args(["tunnel", "--url", &spec.target_url, "--no-autoupdate"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                bail!(
                    "cloudflared executable not found ('{}'). {}",
                    bin.display(),
                    cloudflared_install_hint()
                );
            }
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("failed to spawn cloudflared at '{}'", bin.display())
                });
            }
        };

        let stderr = child
            .stderr
            .take()
            .context("cloudflared stderr pipe was not captured")?;
        let mut lines = BufReader::new(stderr).lines();

        let wait_result = tokio::time::timeout(spec.startup_timeout, async {
            let mut recent_lines: VecDeque<String> = VecDeque::with_capacity(12);
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        tracing::debug!(line = %line, "cloudflared stderr");
                        if let Some(url) = extract_trycloudflare_url(&line) {
                            return Ok(url);
                        }
                        if recent_lines.len() >= 12 {
                            recent_lines.pop_front();
                        }
                        recent_lines.push_back(line);
                    }
                    Ok(None) => {
                        let tail = recent_lines.into_iter().collect::<Vec<_>>().join(" | ");
                        bail!("cloudflared exited before emitting a trycloudflare.com URL: {tail}");
                    }
                    Err(err) => {
                        bail!("failed reading cloudflared stderr: {err}");
                    }
                }
            }
        })
        .await;

        let public_url = match wait_result {
            Ok(Ok(url)) => url,
            Ok(Err(err)) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(err);
            }
            Err(_) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                bail!(
                    "timed out after {}s waiting for cloudflared to assign a trycloudflare.com URL",
                    spec.startup_timeout.as_secs()
                );
            }
        };

        // Continue draining stderr so the child process never blocks on a full pipe buffer.
        let stderr_task = tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::trace!(line = %line, "cloudflared");
            }
        });

        let share_url_with_token = if spec.auth_enabled {
            spec.share_token
                .as_deref()
                .map(|tok| format!("{public_url}/?token={tok}"))
        } else {
            None
        };

        let started_at_epoch_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));

        let status = TunnelStatus {
            active: true,
            public_url: Some(public_url),
            target: spec.target,
            target_url: Some(spec.target_url),
            read_only: spec.read_only,
            auth_enabled: spec.auth_enabled,
            share_url_with_token,
            started_at_epoch_ms,
        };

        let mut guard = self.active.lock().await;
        *guard = Some(ActiveTunnel {
            child,
            stderr_task,
            status: status.clone(),
        });

        Ok(status)
    }

    /// Stops any active `cloudflared` tunnel process cleanly.
    pub async fn stop(&self) -> bool {
        let mut guard = self.active.lock().await;
        let Some(mut active) = guard.take() else {
            return false;
        };
        drop(guard);

        active.stderr_task.abort();
        let _ = active.child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(3), active.child.wait()).await;
        true
    }

    /// Returns the current `TunnelStatus`, clearing stale state if `cloudflared` exited.
    pub async fn status(&self) -> TunnelStatus {
        let mut guard = self.active.lock().await;
        let Some(active) = guard.as_mut() else {
            return TunnelStatus::default();
        };

        match active.child.try_wait() {
            Ok(None) => active.status.clone(),
            Ok(Some(_)) | Err(_) => {
                active.stderr_task.abort();
                *guard = None;
                TunnelStatus::default()
            }
        }
    }
}

/// Extracts an `https://<slug>.trycloudflare.com` URL from a `cloudflared` log line.
pub fn extract_trycloudflare_url(line: &str) -> Option<String> {
    let mut search_from = 0;
    while let Some(rel_idx) = line[search_from..].find("https://") {
        let start = search_from + rel_idx;
        let rest = &line[start + "https://".len()..];
        let slug_len = rest
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'.')
            .count();
        let host = &rest[..slug_len];
        if let Some(prefix) = host.strip_suffix(TRYCLOUDFLARE_SUFFIX) {
            if !prefix.is_empty()
                && !prefix.contains('.')
                && prefix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return Some(format!("https://{host}"));
            }
        }
        search_from = start + "https://".len();
    }
    None
}

/// Returns an OS-specific installation hint for `cloudflared`.
pub fn cloudflared_install_hint() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "Install cloudflared via: winget install --id Cloudflare.cloudflared"
    }
    #[cfg(target_os = "macos")]
    {
        "Install cloudflared via: brew install cloudflared"
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        "Install cloudflared from: https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_trycloudflare_url_from_banner_lines() {
        let banner = "2026-12-17T12:00:00Z INF |  https://bright-fox-42.trycloudflare.com   |";
        assert_eq!(
            extract_trycloudflare_url(banner).as_deref(),
            Some("https://bright-fox-42.trycloudflare.com")
        );

        assert_eq!(
            extract_trycloudflare_url("visit https://cloudflare.com for docs"),
            None
        );
        assert_eq!(
            extract_trycloudflare_url("https://.trycloudflare.com"),
            None
        );
    }

    #[tokio::test]
    async fn missing_binary_returns_install_hint() {
        let manager = TunnelManager::new();
        let err = manager
            .start(TunnelLaunchSpec {
                target: ShareTarget::Studio,
                target_url: "http://127.0.0.1:7070".to_string(),
                cloudflared_bin: Some(PathBuf::from("nonexistent-cloudflared-binary-xyz")),
                startup_timeout: Duration::from_secs(5),
                read_only: false,
                auth_enabled: true,
                share_token: Some("tok".to_string()),
            })
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("cloudflared"), "unexpected error: {msg}");
        assert!(
            msg.contains("Install cloudflared"),
            "missing install hint: {msg}"
        );
    }

    fn create_mock_cloudflared(dir: &std::path::Path, emit_url: bool) -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            let script = dir.join("mock-cloudflared.cmd");
            let body = if emit_url {
                "@echo off\r\necho INF +-------------------------------------------+\r\n>&2 echo INF ^|  https://mock-demo-01.trycloudflare.com   ^|\r\nping -n 30 127.0.0.1 >nul\r\n"
            } else {
                "@echo off\r\n>&2 echo INF starting...\r\nping -n 30 127.0.0.1 >nul\r\n"
            };
            std::fs::write(&script, body).unwrap();
            script
        }
        #[cfg(not(target_os = "windows"))]
        {
            use std::os::unix::fs::PermissionsExt;
            let script = dir.join("mock-cloudflared.sh");
            let body = if emit_url {
                "#!/bin/sh\necho 'INF |  https://mock-demo-01.trycloudflare.com  |' >&2\nsleep 30\n"
            } else {
                "#!/bin/sh\necho 'INF starting...' >&2\nsleep 30\n"
            };
            std::fs::write(&script, body).unwrap();
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
            script
        }
    }

    #[tokio::test]
    async fn start_status_and_stop_lifecycle_with_mock_script() {
        let temp = tempfile::TempDir::new().unwrap();
        let mock_bin = create_mock_cloudflared(temp.path(), true);
        let manager = TunnelManager::new();

        let status = manager
            .start(TunnelLaunchSpec {
                target: ShareTarget::Studio,
                target_url: "http://127.0.0.1:7070".to_string(),
                cloudflared_bin: Some(mock_bin),
                startup_timeout: Duration::from_secs(5),
                read_only: true,
                auth_enabled: true,
                share_token: Some("abc123".to_string()),
            })
            .await
            .unwrap();

        assert!(status.active);
        assert_eq!(
            status.public_url.as_deref(),
            Some("https://mock-demo-01.trycloudflare.com")
        );
        assert_eq!(
            status.share_url_with_token.as_deref(),
            Some("https://mock-demo-01.trycloudflare.com/?token=abc123")
        );
        assert!(manager.status().await.active);

        assert!(manager.stop().await);
        assert!(!manager.status().await.active);
        assert!(!manager.stop().await);
    }

    #[tokio::test]
    async fn start_times_out_when_no_url_emitted() {
        let temp = tempfile::TempDir::new().unwrap();
        let mock_bin = create_mock_cloudflared(temp.path(), false);
        let manager = TunnelManager::new();

        let err = manager
            .start(TunnelLaunchSpec {
                target: ShareTarget::Studio,
                target_url: "http://127.0.0.1:7070".to_string(),
                cloudflared_bin: Some(mock_bin),
                startup_timeout: Duration::from_millis(300),
                read_only: false,
                auth_enabled: false,
                share_token: None,
            })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("timed out"));
    }
}
