//! Async Cloudflare Quick Tunnel (`cloudflared`) process manager.

use anyhow::{bail, Context, Result};
use kafuu_core::model::{ShareProtocol, ShareTarget, TunnelStatus};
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
const MAX_STARTUP_RECENT_LINES: usize = 12;
const MAX_RETAINED_WARNINGS: usize = 5;

/// Launch configuration for starting an ephemeral Cloudflare Quick Tunnel.
#[derive(Debug, Clone)]
pub struct TunnelLaunchSpec {
    /// Target mode (`studio` or `api`).
    pub target: ShareTarget,
    /// Transport protocol passed via `--protocol` (`http2`, `quic`, or `auto`).
    pub protocol: ShareProtocol,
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

#[derive(Debug, Default)]
struct TunnelDiagnostics {
    last_error: Option<String>,
    warnings: VecDeque<String>,
}

impl TunnelDiagnostics {
    fn record_error(&mut self, msg: String) {
        self.last_error = Some(msg.clone());
        if self.warnings.back().map(String::as_str) != Some(msg.as_str()) {
            if self.warnings.len() >= MAX_RETAINED_WARNINGS {
                self.warnings.pop_front();
            }
            self.warnings.push_back(msg);
        }
    }

    fn clear_active_error(&mut self) {
        self.last_error = None;
    }
}

struct ActiveTunnel {
    child: Child,
    stderr_task: JoinHandle<()>,
    status: TunnelStatus,
    diagnostics: Arc<Mutex<TunnelDiagnostics>>,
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
        cmd.args([
            "tunnel",
            "--protocol",
            spec.protocol.as_cli_arg(),
            "--url",
            &spec.target_url,
            "--no-autoupdate",
        ])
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
        let recent_lines = Arc::new(Mutex::new(VecDeque::<String>::with_capacity(
            MAX_STARTUP_RECENT_LINES,
        )));
        let diagnostics = Arc::new(Mutex::new(TunnelDiagnostics::default()));

        let recent_lines_wait = Arc::clone(&recent_lines);
        let diagnostics_wait = Arc::clone(&diagnostics);
        let protocol = spec.protocol;
        let wait_result = tokio::time::timeout(spec.startup_timeout, async move {
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        tracing::debug!(line = %line, protocol = protocol.as_cli_arg(), "cloudflared stderr");
                        if is_retry_or_error_line(&line) || is_quic_failure_line(&line) {
                            tracing::warn!(line = %line, protocol = protocol.as_cli_arg(), "cloudflared startup warning/error");
                            let msg = format_surfaced_error(&line, protocol);
                            diagnostics_wait.lock().await.record_error(msg);
                        }
                        if let Some(url) = extract_trycloudflare_url(&line) {
                            return Ok((url, lines));
                        }
                        let mut guard = recent_lines_wait.lock().await;
                        if guard.len() >= MAX_STARTUP_RECENT_LINES {
                            guard.pop_front();
                        }
                        guard.push_back(line);
                    }
                    Ok(None) => {
                        let tail_lines: Vec<String> =
                            recent_lines_wait.lock().await.iter().cloned().collect();
                        let suffix = format_startup_failure_details(&tail_lines, protocol);
                        bail!(
                            "cloudflared exited before emitting a trycloudflare.com URL{suffix}"
                        );
                    }
                    Err(err) => {
                        bail!("failed reading cloudflared stderr: {err}");
                    }
                }
            }
        })
        .await;

        let (public_url, mut lines) = match wait_result {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(err);
            }
            Err(_) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                let tail_lines: Vec<String> = recent_lines.lock().await.iter().cloned().collect();
                let suffix = format_startup_failure_details(&tail_lines, protocol);
                bail!(
                    "timed out after {}s waiting for cloudflared to assign a trycloudflare.com URL{suffix}",
                    spec.startup_timeout.as_secs()
                );
            }
        };

        // Continue draining stderr so the child process never blocks on a full pipe buffer,
        // while surfacing any runtime QUIC/retry errors into TunnelDiagnostics.
        let diagnostics_bg = Arc::clone(&diagnostics);
        let stderr_task = tokio::spawn(async move {
            while let Ok(Some(line)) = lines.next_line().await {
                if is_tunnel_registered_line(&line) {
                    tracing::info!(line = %line, protocol = protocol.as_cli_arg(), "cloudflared tunnel connection registered");
                    diagnostics_bg.lock().await.clear_active_error();
                } else if is_retry_or_error_line(&line) || is_quic_failure_line(&line) {
                    tracing::warn!(line = %line, protocol = protocol.as_cli_arg(), "cloudflared connection error");
                    let msg = format_surfaced_error(&line, protocol);
                    diagnostics_bg.lock().await.record_error(msg);
                } else {
                    tracing::trace!(line = %line, "cloudflared");
                }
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

        let (last_error, warnings) = {
            let diag = diagnostics.lock().await;
            (
                diag.last_error.clone(),
                diag.warnings.iter().cloned().collect(),
            )
        };

        let status = TunnelStatus {
            active: true,
            public_url: Some(public_url),
            target: spec.target,
            protocol: spec.protocol,
            target_url: Some(spec.target_url),
            read_only: spec.read_only,
            auth_enabled: spec.auth_enabled,
            share_url_with_token,
            started_at_epoch_ms,
            last_error,
            warnings,
        };

        let mut guard = self.active.lock().await;
        *guard = Some(ActiveTunnel {
            child,
            stderr_task,
            status: status.clone(),
            diagnostics,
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
            Ok(None) => {
                let mut status = active.status.clone();
                let diag = active.diagnostics.lock().await;
                status.last_error = diag.last_error.clone();
                status.warnings = diag.warnings.iter().cloned().collect();
                status
            }
            Ok(Some(exit_status)) => {
                let last_error = active.diagnostics.lock().await.last_error.clone();
                tracing::warn!(
                    ?exit_status,
                    last_error = ?last_error,
                    "cloudflared tunnel process exited unexpectedly"
                );
                active.stderr_task.abort();
                *guard = None;
                TunnelStatus::default()
            }
            Err(err) => {
                tracing::warn!(error = %err, "failed checking cloudflared process status");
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

/// Returns an actionable hint when QUIC/UDP fails on restrictive networks.
pub fn quic_fallback_hint() -> &'static str {
    "Hint: QUIC/UDP (port 7844) appears blocked or unreliable on this network. Retry with --share-protocol http2 or set [share] protocol = \"http2\" in kafuu.toml."
}

fn is_quic_failure_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    (lower.contains("quic")
        && (lower.contains("fail")
            || lower.contains("err")
            || lower.contains("timeout")
            || lower.contains("unable")
            || lower.contains("retry")))
        || (lower.contains("udp") && lower.contains("7844"))
}

fn is_retry_or_error_line(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    lower.starts_with("err ")
        || lower.contains(" err ")
        || lower.contains("retrying connection")
        || lower.contains("failed to dial")
        || lower.contains("failed to serve quic")
        || lower.contains("register tunnel error")
        || lower.contains("unable to establish connection")
        || lower.contains("context deadline exceeded")
}

fn is_tunnel_registered_line(line: &str) -> bool {
    line.to_ascii_lowercase()
        .contains("registered tunnel connection")
}

fn format_surfaced_error(line: &str, protocol: ShareProtocol) -> String {
    let trimmed = line.trim();
    if is_quic_failure_line(trimmed) && protocol != ShareProtocol::Http2 {
        format!("{trimmed} (try --share-protocol http2)")
    } else {
        trimmed.to_string()
    }
}

fn format_startup_failure_details(tail_lines: &[String], protocol: ShareProtocol) -> String {
    let has_quic_failure = tail_lines.iter().any(|l| is_quic_failure_line(l));
    let mut out = String::new();
    if !tail_lines.is_empty() {
        out.push_str(": ");
        out.push_str(&tail_lines.join(" | "));
    }
    if has_quic_failure
        || (protocol != ShareProtocol::Http2
            && tail_lines.iter().any(|l| is_retry_or_error_line(l)))
    {
        out.push_str(". ");
        out.push_str(quic_fallback_hint());
    }
    out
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
                protocol: ShareProtocol::Http2,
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
                protocol: ShareProtocol::Http2,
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
        assert_eq!(status.protocol, ShareProtocol::Http2);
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
                protocol: ShareProtocol::Http2,
                target_url: "http://127.0.0.1:7070".to_string(),
                cloudflared_bin: Some(mock_bin),
                startup_timeout: Duration::from_millis(300),
                read_only: false,
                auth_enabled: false,
                share_token: None,
            })
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("timed out"), "unexpected error: {msg}");
        assert!(
            msg.contains("INF starting..."),
            "timeout error should surface stderr lines: {msg}"
        );
    }

    fn create_custom_mock_cloudflared(
        dir: &std::path::Path,
        name: &str,
        win_body: &str,
        unix_body: &str,
    ) -> PathBuf {
        #[cfg(target_os = "windows")]
        {
            let _ = unix_body;
            let script = dir.join(format!("{name}.cmd"));
            std::fs::write(&script, win_body).unwrap();
            script
        }
        #[cfg(not(target_os = "windows"))]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = win_body;
            let script = dir.join(format!("{name}.sh"));
            std::fs::write(&script, unix_body).unwrap();
            let mut perms = std::fs::metadata(&script).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script, perms).unwrap();
            script
        }
    }

    #[tokio::test]
    async fn passes_configured_protocol_arg_to_cloudflared() {
        let temp = tempfile::TempDir::new().unwrap();
        let args_file = temp.path().join("args.txt");
        let win_body = format!(
            "@echo off\r\necho %* > \"{}\"\r\n>&2 echo INF ^|  https://proto-check-01.trycloudflare.com   ^|\r\nping -n 30 127.0.0.1 >nul\r\n",
            args_file.display()
        );
        let unix_body = format!(
            "#!/bin/sh\necho \"$@\" > \"{}\"\necho 'INF |  https://proto-check-01.trycloudflare.com  |' >&2\nsleep 30\n",
            args_file.display()
        );
        let mock_bin =
            create_custom_mock_cloudflared(temp.path(), "mock-args", &win_body, &unix_body);
        let manager = TunnelManager::new();

        let status = manager
            .start(TunnelLaunchSpec {
                target: ShareTarget::Studio,
                protocol: ShareProtocol::Http2,
                target_url: "http://127.0.0.1:7070".to_string(),
                cloudflared_bin: Some(mock_bin),
                startup_timeout: Duration::from_secs(5),
                read_only: false,
                auth_enabled: false,
                share_token: None,
            })
            .await
            .unwrap();
        assert_eq!(status.protocol, ShareProtocol::Http2);
        let recorded = std::fs::read_to_string(&args_file).unwrap();
        assert!(
            recorded.contains("--protocol http2"),
            "expected '--protocol http2' in args, got: {recorded}"
        );
        manager.stop().await;
    }

    #[tokio::test]
    async fn timeout_error_surfaces_stderr_and_quic_hint() {
        let temp = tempfile::TempDir::new().unwrap();
        let win_body = "@echo off\r\n>&2 echo 2026-12-19T00:00:00Z ERR Failed to dial a quic connection error=\"timeout: no recent network activity\"\r\nping -n 30 127.0.0.1 >nul\r\n";
        let unix_body = "#!/bin/sh\necho '2026-12-19T00:00:00Z ERR Failed to dial a quic connection error=\"timeout\"' >&2\nsleep 30\n";
        let mock_bin =
            create_custom_mock_cloudflared(temp.path(), "mock-quic-fail", win_body, unix_body);
        let manager = TunnelManager::new();

        let err = manager
            .start(TunnelLaunchSpec {
                target: ShareTarget::Studio,
                protocol: ShareProtocol::Quic,
                target_url: "http://127.0.0.1:7070".to_string(),
                cloudflared_bin: Some(mock_bin),
                startup_timeout: Duration::from_millis(400),
                read_only: false,
                auth_enabled: false,
                share_token: None,
            })
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("timed out"), "unexpected error: {msg}");
        assert!(
            msg.contains("Failed to dial a quic connection"),
            "missing QUIC stderr line: {msg}"
        );
        assert!(
            msg.contains("--share-protocol http2"),
            "missing HTTP/2 hint: {msg}"
        );
    }

    #[tokio::test]
    async fn runtime_quic_retry_errors_surface_in_status_and_clear_on_registration() {
        let temp = tempfile::TempDir::new().unwrap();
        let win_body = "@echo off\r\n>&2 echo INF ^|  https://retry-demo-01.trycloudflare.com   ^|\r\n>&2 echo 2026-12-19T00:00:01Z ERR Failed to dial a quic connection\r\nping -n 2 127.0.0.1 >nul\r\n>&2 echo 2026-12-19T00:00:02Z INF Registered tunnel connection connIndex=0\r\nping -n 30 127.0.0.1 >nul\r\n";
        let unix_body = "#!/bin/sh\necho 'INF |  https://retry-demo-01.trycloudflare.com  |' >&2\necho '2026-12-19T00:00:01Z ERR Failed to dial a quic connection' >&2\nsleep 1\necho '2026-12-19T00:00:02Z INF Registered tunnel connection connIndex=0' >&2\nsleep 30\n";
        let mock_bin =
            create_custom_mock_cloudflared(temp.path(), "mock-runtime-retry", win_body, unix_body);
        let manager = TunnelManager::new();

        let _ = manager
            .start(TunnelLaunchSpec {
                target: ShareTarget::Studio,
                protocol: ShareProtocol::Auto,
                target_url: "http://127.0.0.1:7070".to_string(),
                cloudflared_bin: Some(mock_bin),
                startup_timeout: Duration::from_secs(5),
                read_only: false,
                auth_enabled: false,
                share_token: None,
            })
            .await
            .unwrap();

        // Poll briefly for the runtime QUIC error to be read by stderr_task.
        let mut saw_error = false;
        for _ in 0..20 {
            let st = manager.status().await;
            if let Some(ref err) = st.last_error {
                if err.contains("Failed to dial a quic connection")
                    && err.contains("--share-protocol http2")
                {
                    saw_error = true;
                    assert!(!st.warnings.is_empty());
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            saw_error,
            "expected runtime QUIC error to surface in status()"
        );

        // Poll for registration line to clear last_error while keeping warnings history.
        let mut cleared = false;
        for _ in 0..40 {
            let st = manager.status().await;
            if st.last_error.is_none() && !st.warnings.is_empty() {
                cleared = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            cleared,
            "expected Registered tunnel connection to clear active last_error"
        );
        manager.stop().await;
    }
}
