//! Copyable `cURL` command generator for interactive HTTP requests.

use crate::model::RequestEcho;

const SENSITIVE_HEADERS: &[&str] = &["authorization", "x-api-key", "cookie", "x-auth-token"];

/// Builds a copyable POSIX-escaped `curl` command from a resolved `RequestEcho`.
pub fn build_curl_command(echo: &RequestEcho, mask_secrets: bool) -> String {
    let mut parts = vec![
        "curl".to_string(),
        "-X".to_string(),
        echo.method.as_str().to_string(),
        shell_quote(&echo.final_url),
    ];

    for (k, v) in &echo.headers {
        let val = if mask_secrets && SENSITIVE_HEADERS.contains(&k.to_lowercase().as_str()) {
            "***REDACTED***".to_string()
        } else {
            v.clone()
        };
        parts.push("-H".to_string());
        parts.push(shell_quote(&format!("{k}: {val}")));
    }

    if let Some(ref body) = echo.body_preview {
        parts.push("--data-raw".to_string());
        parts.push(shell_quote(body));
    }

    parts.join(" ")
}

fn shell_quote(s: &str) -> String {
    let escaped = s.replace('\'', "'\\''");
    format!("'{escaped}'")
}
