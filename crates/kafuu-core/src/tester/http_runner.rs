//! Warmed multi-sample `reqwest` HTTP probe runner with exact median latency calculation.

use crate::config::TestingConfig;
use crate::error::{KafuuError, KafuuResult};
use crate::model::{HttpMethod, ProbeMetrics};
use crate::tester::fixtures::PreparedRequest;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, CONTENT_ENCODING};
use serde_json::Value;
use std::time::{Duration, Instant};

/// Async HTTP probe runner using `reqwest` (`rustls-tls`).
#[derive(Debug, Clone)]
pub struct HttpRunner {
    client: reqwest::Client,
}

impl HttpRunner {
    /// Creates a new `HttpRunner` configured with `timeout_ms` and gzip decompression.
    pub fn new(timeout_ms: u64) -> KafuuResult<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(timeout_ms))
            .gzip(true)
            .build()
            .map_err(|e| KafuuError::HttpProbe {
                url: "<client-init>".to_string(),
                reason: e.to_string(),
            })?;
        Ok(Self { client })
    }

    /// Returns a reference to the underlying `reqwest::Client`.
    pub fn client(&self) -> &reqwest::Client {
        &self.client
    }

    /// Executes warmup requests (unmeasured) followed by `testing_cfg.sample_requests` timed requests.
    pub async fn run_endpoint_probe(
        &self,
        prepared: &PreparedRequest,
        testing_cfg: &TestingConfig,
    ) -> KafuuResult<ProbeMetrics> {
        // 1. Warmup phase
        for _ in 0..testing_cfg.warmup_requests {
            let _ = self.send_once(prepared).await?;
        }

        // 2. Measured sample phase
        let mut sample_latencies_ms = Vec::with_capacity(testing_cfg.sample_requests);
        let mut last_status = 0u16;
        let mut last_bytes = Vec::new();
        let mut last_encoding = None;

        for _ in 0..testing_cfg.sample_requests {
            let start = Instant::now();
            let resp = self.send_once(prepared).await?;
            let status = resp.status().as_u16();
            let encoding = resp
                .headers()
                .get(CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let bytes = resp.bytes().await.map_err(|e| KafuuError::HttpProbe {
                url: prepared.url.clone(),
                reason: format!("failed reading response body: {e}"),
            })?;
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

            sample_latencies_ms.push(elapsed_ms);
            last_status = status;
            last_bytes = bytes.to_vec();
            last_encoding = encoding;
        }

        let median_latency_ms = compute_median_ms(&sample_latencies_ms);
        let payload_bytes = last_bytes.len();
        let actual_body = parse_response_body(&last_bytes);

        Ok(ProbeMetrics {
            status_code: last_status,
            warmup_runs: testing_cfg.warmup_requests,
            sample_runs: testing_cfg.sample_requests,
            sample_latencies_ms,
            median_latency_ms,
            payload_bytes,
            content_encoding: last_encoding,
            actual_body,
        })
    }

    async fn send_once(&self, prepared: &PreparedRequest) -> KafuuResult<reqwest::Response> {
        let method = to_reqwest_method(prepared.method);
        let mut req = self.client.request(method, &prepared.url);

        let mut header_map = HeaderMap::new();
        for (k, v) in &prepared.headers {
            let name = HeaderName::from_bytes(k.as_bytes())
                .map_err(|e| KafuuError::InvalidInput(format!("invalid header name '{k}': {e}")))?;
            let val = HeaderValue::from_str(v).map_err(|e| {
                KafuuError::InvalidInput(format!("invalid header value for '{k}': {e}"))
            })?;
            header_map.insert(name, val);
        }
        req = req.headers(header_map);

        if let Some(ref body) = prepared.body {
            req = req.json(body);
        }

        req.send().await.map_err(|e| KafuuError::HttpProbe {
            url: prepared.url.clone(),
            reason: e.to_string(),
        })
    }
}

fn to_reqwest_method(method: HttpMethod) -> reqwest::Method {
    match method {
        HttpMethod::Get => reqwest::Method::GET,
        HttpMethod::Post => reqwest::Method::POST,
        HttpMethod::Put => reqwest::Method::PUT,
        HttpMethod::Delete => reqwest::Method::DELETE,
        HttpMethod::Patch => reqwest::Method::PATCH,
        HttpMethod::Head => reqwest::Method::HEAD,
        HttpMethod::Options => reqwest::Method::OPTIONS,
    }
}

fn parse_response_body(bytes: &[u8]) -> Value {
    if bytes.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()))
}

/// Computes the exact statistical median (`p50`) of `samples` using `f64::total_cmp`.
pub fn compute_median_ms(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    }
}
