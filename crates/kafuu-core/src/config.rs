//! Strongly typed `kafuu.toml` configuration parser, env-var expansion, and validation.

use crate::error::{KafuuError, KafuuResult};
use crate::model::{NodeRole, ShareProtocol};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Top-level `kafuu.toml` configuration structure.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct KafuuConfig {
    /// Project and framework detection settings.
    pub project: ProjectConfig,
    /// Target backend server and contract locations.
    pub server: ServerConfig,
    /// Authentication headers injected during HTTP probing.
    pub auth: AuthConfig,
    /// Path and query parameter fixture values.
    pub fixtures: FixturesConfig,
    /// Runtime HTTP runner and edge-case fuzzer settings.
    pub testing: TestingConfig,
    /// Readiness evaluation thresholds and policies.
    pub thresholds: ThresholdsConfig,
    /// Optional static architecture boundary rules and role overrides.
    pub architecture: ArchitectureSection,
    /// Optional Cloudflare Quick Tunnel sharing defaults.
    pub share: ShareConfig,
    /// Optional live execution-path & per-function telemetry settings.
    pub telemetry: TelemetryConfig,
}

/// Project-level framework selection settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ProjectConfig {
    /// Framework override (`"auto"`, `"aspnet-core"`, or `"nestjs"`).
    pub framework: String,
}

impl Default for ProjectConfig {
    fn default() -> Self {
        Self {
            framework: "auto".to_string(),
        }
    }
}

/// Target server and contract source configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ServerConfig {
    /// Base URL of the running backend under test.
    pub base_url: String,
    /// Optional file path or HTTP URL to an OpenAPI 3.0/3.1 spec.
    pub openapi_source: Option<String>,
    /// Workspace-relative directory for baseline response snapshots.
    pub snapshots_dir: String,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:5000".to_string(),
            openapi_source: None,
            snapshots_dir: ".kafuu/snapshots".to_string(),
        }
    }
}

/// Authentication headers applied to HTTP probe requests.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct AuthConfig {
    /// Header name -> value pairs (supports `${ENV_VAR}` expansion).
    pub headers: BTreeMap<String, String>,
}

/// Parameter substitution fixtures for route and query placeholders.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct FixturesConfig {
    /// Parameter name -> value pairs (supports `${ENV_VAR}` expansion).
    pub params: BTreeMap<String, String>,
}

/// Runtime HTTP probing and safe edge-case fuzzing configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct TestingConfig {
    /// Number of unmeasured warmup requests before timing samples.
    pub warmup_requests: usize,
    /// Number of timed sample requests (`>= 1`).
    pub sample_requests: usize,
    /// Opt-in flag to run safe edge-case fuzz probes.
    pub enable_edge_fuzzing: bool,
    /// Opt-in flag allowing fuzz probes on mutating HTTP verbs.
    pub allow_mutating_fuzz: bool,
    /// Glob patterns of routes excluded from edge-case fuzzing.
    pub exclude_fuzz_routes: Vec<String>,
    /// Per-request HTTP timeout in milliseconds (`>= 50`).
    pub timeout_ms: u64,
}

impl Default for TestingConfig {
    fn default() -> Self {
        Self {
            warmup_requests: 1,
            sample_requests: 5,
            enable_edge_fuzzing: false,
            allow_mutating_fuzz: false,
            exclude_fuzz_routes: Vec::new(),
            timeout_ms: 5000,
        }
    }
}

/// Handling policy for undocumented extra fields in JSON responses.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UndocumentedFieldPolicy {
    /// Ignore extra fields not present in the contract schema.
    Ignore,
    /// Emit a `Warning` verdict when undocumented extra fields appear.
    #[default]
    Warn,
    /// Emit a `Fail` verdict when undocumented extra fields appear.
    Fail,
}

/// Readiness evaluation thresholds for latency, payload size, and contract drift.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ThresholdsConfig {
    /// Median latency (ms) at or below which Pillar 2 passes.
    pub latency_pass_median_ms: u64,
    /// Median latency (ms) at or below which Pillar 2 warns (above fails).
    pub latency_warn_median_ms: u64,
    /// Maximum response payload size in kilobytes before warning/failing (`>= 1`).
    pub max_payload_kb: usize,
    /// Policy for undocumented extra fields in response payloads.
    pub undocumented_fields: UndocumentedFieldPolicy,
}

impl Default for ThresholdsConfig {
    fn default() -> Self {
        Self {
            latency_pass_median_ms: 200,
            latency_warn_median_ms: 500,
            max_payload_kb: 256,
            undocumented_fields: UndocumentedFieldPolicy::Warn,
        }
    }
}

/// Static architecture linting rules and node-role overrides.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ArchitectureSection {
    /// Architecture boundary rules configuration.
    pub rules: ArchitectureRulesConfig,
    /// Optional glob pattern -> `NodeRole` overrides.
    pub role_overrides: BTreeMap<String, NodeRole>,
}

/// Static architecture boundary rules configuration.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ArchitectureRulesConfig {
    /// Opt-in toggle for static architecture boundary linting.
    pub enabled: bool,
    /// List of forbidden direct call-graph transitions (`from -> to`).
    pub forbid_calls: Vec<ForbiddenCallRule>,
}

/// Single forbidden call transition between two architectural roles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ForbiddenCallRule {
    /// Caller architectural role.
    pub from: NodeRole,
    /// Forbidden callee architectural role.
    pub to: NodeRole,
}

/// Optional Cloudflare Quick Tunnel sharing configuration (`[share]`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct ShareConfig {
    /// Optional explicit path to the `cloudflared` executable (defaults to `PATH` lookup).
    pub cloudflared_path: Option<String>,
    /// Transport protocol passed to `cloudflared tunnel --protocol` (`"http2"`, `"quic"`, or `"auto"`).
    pub protocol: ShareProtocol,
    /// Default read-only restriction for remote shared sessions.
    pub default_read_only: bool,
    /// Require an ephemeral access token/PIN for remote visitors by default.
    pub require_token: bool,
    /// Maximum seconds to wait for Cloudflare to assign a `*.trycloudflare.com` URL (`>= 5`).
    pub startup_timeout_secs: u64,
}

impl Default for ShareConfig {
    fn default() -> Self {
        Self {
            cloudflared_path: None,
            protocol: ShareProtocol::Http2,
            default_read_only: false,
            require_token: true,
            startup_timeout_secs: 20,
        }
    }
}

/// Optional live execution-path and per-function telemetry configuration (`[telemetry]`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct TelemetryConfig {
    /// Enable built-in local OTLP/HTTP JSON collector (`POST /v1/traces`) and `Server-Timing` parsing.
    pub enabled: bool,
    /// Inject W3C `traceparent` and `X-Kafuu-Trace-Id` headers on interactive `http/execute` requests.
    pub inject_traceparent: bool,
    /// Max milliseconds to wait after an HTTP response for async OTLP spans to flush (`0..=2000`).
    pub span_wait_ms: u64,
    /// Maximum number of recent traces retained in memory (`>= 10`).
    pub max_retained_traces: usize,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            inject_traceparent: true,
            span_wait_ms: 120,
            max_retained_traces: 200,
        }
    }
}

/// Expands `${VAR_NAME}` and `${VAR_NAME:-fallback}` placeholders using `lookup`.
///
/// Fails with `KafuuError::Config` if a variable has no fallback and `lookup` returns `None`.
pub fn expand_env_vars_with<F>(raw: &str, lookup: F) -> KafuuResult<String>
where
    F: Fn(&str) -> Option<String>,
{
    let re = Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)(?::-([^}]*))?\}")
        .map_err(|e| KafuuError::Config(format!("failed to compile env var regex: {e}")))?;

    let mut out = String::with_capacity(raw.len());
    let mut last_end = 0;

    for caps in re.captures_iter(raw) {
        let Some(full_match) = caps.get(0) else {
            continue;
        };
        out.push_str(&raw[last_end..full_match.start()]);

        let var_name = caps.get(1).map_or("", |m| m.as_str());
        let fallback = caps.get(2).map(|m| m.as_str());

        match lookup(var_name) {
            Some(val) => out.push_str(&val),
            None => match fallback {
                Some(default_val) => out.push_str(default_val),
                None => {
                    return Err(KafuuError::Config(format!(
                        "missing environment variable '{var_name}' referenced in config"
                    )));
                }
            },
        }

        last_end = full_match.end();
    }

    out.push_str(&raw[last_end..]);
    Ok(out)
}

impl KafuuConfig {
    /// Parses `KafuuConfig` from TOML text, expands `${ENV_VAR}` placeholders post-parse,
    /// and validates all configuration invariants.
    pub fn from_toml_str_with_env<F>(toml_text: &str, lookup: F) -> KafuuResult<Self>
    where
        F: Fn(&str) -> Option<String>,
    {
        let mut config: Self = toml::from_str(toml_text)
            .map_err(|e| KafuuError::Config(format!("invalid TOML configuration: {e}")))?;

        config.server.base_url = expand_env_vars_with(&config.server.base_url, &lookup)?;
        if let Some(ref source) = config.server.openapi_source {
            config.server.openapi_source = Some(expand_env_vars_with(source, &lookup)?);
        }

        for val in config.auth.headers.values_mut() {
            *val = expand_env_vars_with(val, &lookup)?;
        }
        for val in config.fixtures.params.values_mut() {
            *val = expand_env_vars_with(val, &lookup)?;
        }
        if let Some(ref bin_path) = config.share.cloudflared_path {
            config.share.cloudflared_path = Some(expand_env_vars_with(bin_path, &lookup)?);
        }

        config.validate()?;
        Ok(config)
    }

    /// Validates all numeric and enum invariants of the configuration.
    pub fn validate(&self) -> KafuuResult<()> {
        if self.testing.sample_requests < 1 {
            return Err(KafuuError::Config(
                "testing.sample_requests must be >= 1".to_string(),
            ));
        }
        if self.testing.timeout_ms < 50 {
            return Err(KafuuError::Config(
                "testing.timeout_ms must be >= 50".to_string(),
            ));
        }
        if self.thresholds.latency_pass_median_ms > self.thresholds.latency_warn_median_ms {
            return Err(KafuuError::Config(
                "thresholds.latency_pass_median_ms must be <= thresholds.latency_warn_median_ms"
                    .to_string(),
            ));
        }
        if self.thresholds.max_payload_kb < 1 {
            return Err(KafuuError::Config(
                "thresholds.max_payload_kb must be >= 1".to_string(),
            ));
        }
        if self.share.startup_timeout_secs < 5 {
            return Err(KafuuError::Config(
                "share.startup_timeout_secs must be >= 5".to_string(),
            ));
        }
        if self.telemetry.span_wait_ms > 2000 {
            return Err(KafuuError::Config(
                "telemetry.span_wait_ms must be <= 2000".to_string(),
            ));
        }
        if self.telemetry.max_retained_traces < 10 {
            return Err(KafuuError::Config(
                "telemetry.max_retained_traces must be >= 10".to_string(),
            ));
        }
        if !matches!(
            self.project.framework.as_str(),
            "auto" | "aspnet-core" | "nestjs"
        ) {
            return Err(KafuuError::Config(format!(
                "project.framework must be one of 'auto', 'aspnet-core', or 'nestjs' (got '{}')",
                self.project.framework
            )));
        }
        Ok(())
    }

    /// Loads `kafuu.toml` for a workspace, falling back to `KafuuConfig::default()` if absent
    /// when `explicit_config` is `None`.
    pub fn load_for_workspace(
        workspace_root: &Path,
        explicit_config: Option<&Path>,
    ) -> KafuuResult<Self> {
        let target_path = match explicit_config {
            Some(path) => {
                if !path.is_file() {
                    return Err(KafuuError::Config(format!(
                        "explicit config file not found: '{}'",
                        path.display()
                    )));
                }
                path.to_path_buf()
            }
            None => {
                let default_path = workspace_root.join("kafuu.toml");
                if !default_path.is_file() {
                    let mut cfg = Self::default();
                    if let Some(detected) = detect_workspace_base_url(workspace_root) {
                        tracing::info!(base_url = %detected, "auto-detected workspace base_url");
                        cfg.server.base_url = detected;
                    }
                    return Ok(cfg);
                }
                default_path
            }
        };

        let contents = std::fs::read_to_string(&target_path).map_err(|e| {
            KafuuError::Config(format!(
                "failed to read config '{}': {e}",
                target_path.display()
            ))
        })?;

        let mut cfg = Self::from_toml_str_with_env(&contents, |key| std::env::var(key).ok())?;
        let has_explicit_base_url = toml::from_str::<toml::Value>(&contents)
            .ok()
            .and_then(|v| v.get("server")?.get("base_url").cloned())
            .is_some();
        if !has_explicit_base_url {
            if let Some(detected) = detect_workspace_base_url(workspace_root) {
                tracing::info!(base_url = %detected, "auto-detected workspace base_url");
                cfg.server.base_url = detected;
            }
        }
        Ok(cfg)
    }
}

/// Attempts to auto-detect a local backend `base_url` from standard project files:
/// 1. ASP.NET Core `Properties/launchSettings.json` (root or nested up to depth 3)
/// 2. `.env` / `.env.local` `PORT=<port>`
/// 3. NestJS `src/main.ts` `.listen(<port>)`
pub fn detect_workspace_base_url(workspace_root: &Path) -> Option<String> {
    if let Some(url) = detect_from_launch_settings(workspace_root) {
        return Some(url);
    }
    if let Some(url) = detect_from_dotenv(workspace_root) {
        return Some(url);
    }
    detect_from_nestjs_main_ts(workspace_root)
}

fn detect_from_launch_settings(workspace_root: &Path) -> Option<String> {
    let mut candidates = Vec::new();
    let direct = workspace_root
        .join("Properties")
        .join("launchSettings.json");
    if direct.is_file() {
        candidates.push(direct);
    } else {
        collect_launch_settings(workspace_root, 0, &mut candidates);
        candidates.sort();
    }

    for path in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let cleaned = raw.trim_start_matches('\u{feff}');
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(cleaned) else {
            continue;
        };
        let Some(profiles) = doc.get("profiles").and_then(serde_json::Value::as_object) else {
            continue;
        };

        let mut https_fallback = None;
        for profile in profiles.values() {
            let Some(app_url) = profile
                .get("applicationUrl")
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            for part in app_url.split(';') {
                let url = part.trim().trim_end_matches('/');
                if url.starts_with("http://") {
                    return Some(url.to_string());
                }
                if url.starts_with("https://") && https_fallback.is_none() {
                    https_fallback = Some(url.to_string());
                }
            }
        }
        if let Some(url) = https_fallback {
            return Some(url);
        }
    }
    None
}

fn collect_launch_settings(dir: &Path, depth: usize, out: &mut Vec<std::path::PathBuf>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if path.is_dir() {
            if matches!(
                name,
                "node_modules" | "bin" | "obj" | "target" | ".git" | ".vs" | "dist"
            ) {
                continue;
            }
            if name.eq_ignore_ascii_case("Properties") {
                let candidate = path.join("launchSettings.json");
                if candidate.is_file() {
                    out.push(candidate);
                }
            } else {
                collect_launch_settings(&path, depth + 1, out);
            }
        }
    }
}

fn detect_from_dotenv(workspace_root: &Path) -> Option<String> {
    for filename in [".env", ".env.local"] {
        let path = workspace_root.join(filename);
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((key, val)) = trimmed.split_once('=') else {
                continue;
            };
            if key.trim() == "PORT" {
                let clean_val = val
                    .split('#')
                    .next()
                    .unwrap_or(val)
                    .trim()
                    .trim_matches(&['"', '\''][..]);
                if let Ok(port) = clean_val.parse::<u16>() {
                    return Some(format!("http://127.0.0.1:{port}"));
                }
            }
        }
    }
    None
}

fn detect_from_nestjs_main_ts(workspace_root: &Path) -> Option<String> {
    let main_ts = workspace_root.join("src").join("main.ts");
    let raw = std::fs::read_to_string(main_ts).ok()?;
    let re = Regex::new(r"\.listen\(\s*(\d{2,5})\s*[,)]").ok()?;
    let caps = re.captures(&raw)?;
    let port: u16 = caps.get(1)?.as_str().parse().ok()?;
    Some(format!("http://127.0.0.1:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn default_config_passes_validation() {
        let cfg = KafuuConfig::default();
        assert!(cfg.validate().is_ok());
        assert_eq!(cfg.project.framework, "auto");
        assert_eq!(cfg.testing.sample_requests, 5);
        assert_eq!(
            cfg.thresholds.undocumented_fields,
            UndocumentedFieldPolicy::Warn
        );
    }

    #[test]
    fn example_toml_parses_with_empty_environment() {
        let example_toml = include_str!("../../../kafuu.example.toml");
        let cfg = KafuuConfig::from_toml_str_with_env(example_toml, |_| None).unwrap();
        assert_eq!(
            cfg.auth.headers.get("Authorization").map(String::as_str),
            Some("Bearer dev-placeholder-token")
        );
        assert_eq!(cfg.project.framework, "auto");
        assert_eq!(cfg.architecture.rules.forbid_calls.len(), 1);
    }

    #[test]
    fn env_var_expansion_supports_lookup_fallback_and_missing_error() {
        let resolved = expand_env_vars_with("Bearer ${TOKEN}", |k| {
            if k == "TOKEN" {
                Some("secret-123".to_string())
            } else {
                None
            }
        })
        .unwrap();
        assert_eq!(resolved, "Bearer secret-123");

        let fallback = expand_env_vars_with("Bearer ${VAR:-fallback}", |_| None).unwrap();
        assert_eq!(fallback, "Bearer fallback");

        let err = expand_env_vars_with("Bearer ${MISSING_VAR}", |_| None).unwrap_err();
        assert!(matches!(err, KafuuError::Config(_)));
    }

    #[test]
    fn unknown_toml_field_is_rejected() {
        let toml = r#"
[project]
framework = "auto"
typo_key = 123
"#;
        let err = KafuuConfig::from_toml_str_with_env(toml, |_| None).unwrap_err();
        assert!(matches!(err, KafuuError::Config(_)));
    }

    #[test]
    fn invalid_thresholds_fail_validation() {
        let toml = r#"
[thresholds]
latency_pass_median_ms = 600
latency_warn_median_ms = 500
"#;
        let err = KafuuConfig::from_toml_str_with_env(toml, |_| None).unwrap_err();
        assert!(matches!(err, KafuuError::Config(_)));
    }

    #[test]
    fn detects_base_url_from_aspnet_launch_settings_dotenv_and_nestjs_main() {
        // 1. ASP.NET Core Properties/launchSettings.json (nested, with UTF-8 BOM & https;http)
        let aspnet_dir = tempfile::TempDir::new().unwrap();
        let props = aspnet_dir.path().join("Api").join("Properties");
        std::fs::create_dir_all(&props).unwrap();
        std::fs::write(
            props.join("launchSettings.json"),
            "\u{feff}{\"profiles\":{\"https\":{\"applicationUrl\":\"https://localhost:7032;http://localhost:5032\"}}}",
        )
        .unwrap();
        let cfg = KafuuConfig::load_for_workspace(aspnet_dir.path(), None).unwrap();
        assert_eq!(cfg.server.base_url, "http://localhost:5032");

        // 2. .env PORT=3000
        let env_dir = tempfile::TempDir::new().unwrap();
        std::fs::write(
            env_dir.path().join(".env"),
            "NODE_ENV=dev\nPORT=3000 # api\n",
        )
        .unwrap();
        let env_cfg = KafuuConfig::load_for_workspace(env_dir.path(), None).unwrap();
        assert_eq!(env_cfg.server.base_url, "http://127.0.0.1:3000");

        // 3. NestJS src/main.ts app.listen(4100)
        let nest_dir = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(nest_dir.path().join("src")).unwrap();
        std::fs::write(
            nest_dir.path().join("src").join("main.ts"),
            "async function bootstrap() { await app.listen(4100); }",
        )
        .unwrap();
        let nest_cfg = KafuuConfig::load_for_workspace(nest_dir.path(), None).unwrap();
        assert_eq!(nest_cfg.server.base_url, "http://127.0.0.1:4100");
    }

    #[test]
    fn share_config_parses_defaults_expands_env_and_validates_timeout() {
        let default_cfg = KafuuConfig::from_toml_str_with_env("", |_| None).unwrap();
        assert_eq!(default_cfg.share, ShareConfig::default());
        assert_eq!(default_cfg.share.protocol, ShareProtocol::Http2);
        assert!(default_cfg.share.require_token);
        assert!(!default_cfg.share.default_read_only);
        assert_eq!(default_cfg.share.startup_timeout_secs, 20);

        let toml = r#"
[share]
cloudflared_path = "${CF_BIN:-/usr/local/bin/cloudflared}"
protocol = "quic"
default_read_only = true
require_token = false
startup_timeout_secs = 15
"#;
        let parsed = KafuuConfig::from_toml_str_with_env(toml, |_| None).unwrap();
        assert_eq!(
            parsed.share.cloudflared_path.as_deref(),
            Some("/usr/local/bin/cloudflared")
        );
        assert_eq!(parsed.share.protocol, ShareProtocol::Quic);
        assert!(parsed.share.default_read_only);
        assert!(!parsed.share.require_token);
        assert_eq!(parsed.share.startup_timeout_secs, 15);

        let auto_parsed =
            KafuuConfig::from_toml_str_with_env("[share]\nprotocol = \"auto\"\n", |_| None)
                .unwrap();
        assert_eq!(auto_parsed.share.protocol, ShareProtocol::Auto);

        let invalid_proto = "[share]\nprotocol = \"udp\"\n";
        assert!(matches!(
            KafuuConfig::from_toml_str_with_env(invalid_proto, |_| None).unwrap_err(),
            KafuuError::Config(_)
        ));

        let invalid_toml = r#"
[share]
startup_timeout_secs = 2
"#;
        let err = KafuuConfig::from_toml_str_with_env(invalid_toml, |_| None).unwrap_err();
        assert!(matches!(err, KafuuError::Config(_)));
    }

    #[test]
    fn telemetry_config_parses_defaults_and_validates_bounds() {
        let default_cfg = KafuuConfig::from_toml_str_with_env("", |_| None).unwrap();
        assert_eq!(default_cfg.telemetry, TelemetryConfig::default());
        assert!(default_cfg.telemetry.enabled);
        assert!(default_cfg.telemetry.inject_traceparent);
        assert_eq!(default_cfg.telemetry.span_wait_ms, 120);
        assert_eq!(default_cfg.telemetry.max_retained_traces, 200);

        let too_long = "[telemetry]\nspan_wait_ms = 5000\n";
        assert!(matches!(
            KafuuConfig::from_toml_str_with_env(too_long, |_| None).unwrap_err(),
            KafuuError::Config(_)
        ));

        let too_small = "[telemetry]\nmax_retained_traces = 2\n";
        assert!(matches!(
            KafuuConfig::from_toml_str_with_env(too_small, |_| None).unwrap_err(),
            KafuuError::Config(_)
        ));
    }
}
