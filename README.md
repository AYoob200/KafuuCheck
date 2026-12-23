<div align="center">

<img src="assets/logo.png" alt="kafuu Logo" width="140" />

# kafuu

**A zero-injection, deterministic backend API Studio, Data-Flow Inspector, and 4-pillar readiness evaluator for C# / ASP.NET Core and TypeScript / NestJS APIs.**

[![Rust](https://img.shields.io/badge/Rust-1.78%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![Edition](https://img.shields.io/badge/Edition-2021-blue)](https://doc.rust-lang.org/edition-guide/)
[![Tree-sitter](https://img.shields.io/badge/AST-Tree--sitter-green)](https://tree-sitter.github.io/tree-sitter/)
[![Axum](https://img.shields.io/badge/Server-Axum%200.7-informational)](https://github.com/tokio-rs/axum)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](#contributing--license)

</div>

---

## About The Project

kafuu bridges static source-code analysis with live interactive HTTP testing and cross-function data-flow inspection in a single native Rust binary. Without requiring code instrumentation or external runtimes, it extracts endpoint contracts and DTO schemas directly from source code, traces how request parameters and payloads flow across functions, executes interactive API tests, and produces deterministic readiness verdicts and SARIF reports.

### Key Features

- **Multi-Language Static Call-Graph Mapping:** Native Tree-sitter AST extractors for **C# (ASP.NET Core, Minimal APIs, MediatR)** and **TypeScript (NestJS, `@nestjs/cqrs`)**, paired with a two-pass scoped symbol resolver and `petgraph` call-graph builder (`FunctionMap`).
- **Reverse Blast-Radius Analysis:** Given a source file and line number (`map/affectedEndpoints`), traces incoming callers across interfaces and CQRS/Mediator buses to identify every affected HTTP endpoint.
- **Contract Validation & Baseline Snapshots:** Supports OpenAPI 3.0.x / 3.1.x (JSON & YAML) with cycle-safe `$ref` and `nullable` normalization, plus automatic local JSON Schema snapshot inference (`.kafuu/snapshots/`).
- **Warmed HTTP Probing & Safe Scoped Fuzzing:** Runs unmeasured warmup requests followed by timed samples to compute median (`p50`) latency and payload byte size, with opt-in, route-excluded sequential edge-case fuzzing and stack-trace / SQL leak detection.
- **Deterministic 4-Pillar Readiness Scorecard:** Evaluates `ContractAccuracy`, `LatencyThreshold`, `PayloadEfficiency`, and `ErrorPredictability` into `Pass`, `Warning`, `Fail`, or `Skipped`—strictly decoupled from static architecture lints.
- **Four Execution Surfaces in One Binary (`kafuu`):**
  - `serve` — Local `axum` HTTP (`POST /rpc`) + WebSocket (`GET /ws`) JSON-RPC 2.0 server with the embedded offline **API & Data-Flow Studio** (`rust-embed`).
  - `check` — Headless CLI/CI gate with `table`, `json`, OASIS `sarif` v2.1.0, and `--show-calls` / `--show-flow` call & data-flow trees.
  - `openapi` — Export a code-inferred OpenAPI `3.1.0` JSON specification directly from source code.
  - `--stdio` — LSP `Content-Length`-framed JSON-RPC 2.0 sidecar over `stdin`/`stdout` with logs isolated to `stderr`.

---

## Architecture & Tech Stack

kafuu is structured as a two-crate Cargo workspace separating pure analysis logic from transport hosts:

```text
KafuuCheck/
├── crates/
│   ├── kafuu-core/    # Pure, transport-agnostic engine library (`WorkspaceEngine`)
│   └── kafuu-cli/     # Unified `kafuu` binary (`serve`, `check`, `openapi`, `--stdio`)
├── ui/dist/           # Embedded offline-capable Web UI shell (`rust-embed`)
└── kafuu.example.toml # Documented configuration template
```

| Layer | Technologies |
| :--- | :--- |
| **Core Language & Async Runtime** | Rust (`1.78+`, Edition 2021), `tokio`, `rayon`, `ignore`, `thiserror`, `tracing` |
| **Static AST & Graph Engine** | `tree-sitter`, `tree-sitter-c-sharp`, `tree-sitter-typescript`, `petgraph`, `globset` |
| **Contracts & HTTP Probing** | `serde`, `serde_json`, `serde_yaml`, `toml`, `jsonschema` (offline), `reqwest` (`rustls-tls`) |
| **CLI, Server & Embedded UI** | `clap`, `axum` (HTTP + WebSockets), `tower-http`, `rust-embed`, `mime_guess`, HTML5/JS |
| **Target Backend Stacks** | C# / ASP.NET Core (Controllers, Minimal APIs, MediatR), TypeScript / NestJS (`@nestjs/cqrs`) |

---

## Download

**Latest Release:** [`v2.4.2`](https://github.com/AYoob200/KafuuCheck/releases/tag/v2.4.2) — Prebuilt binaries for Windows and Linux are published on [GitHub Releases](https://github.com/AYoob200/KafuuCheck/releases/latest):

- **Windows GUI Setup Installer (Recommended, x86_64):** [kafuucheck-setup-windows-x86_64.exe](https://github.com/AYoob200/KafuuCheck/releases/latest/download/kafuucheck-setup-windows-x86_64.exe) — Per-user installer (no admin required) that adds `kafuu` to `PATH`, registers **"Open in KafuuCheck Studio"** in the folder right-click menu, creates Start Menu / Desktop shortcuts, and supports clean uninstall from Windows Settings.
- **Windows Portable Binary (x86_64):** [kafuucheck-windows-x86_64.exe](https://github.com/AYoob200/KafuuCheck/releases/latest/download/kafuucheck-windows-x86_64.exe)
- **Linux (x86_64 binary):** [kafuucheck-linux-x86_64](https://github.com/AYoob200/KafuuCheck/releases/latest/download/kafuucheck-linux-x86_64)
- **Linux (x86_64 `.tar.gz`, preserves permissions):** [kafuucheck-linux-x86_64.tar.gz](https://github.com/AYoob200/KafuuCheck/releases/latest/download/kafuucheck-linux-x86_64.tar.gz)

On Linux, make the standalone binary executable after downloading:

```bash
chmod +x kafuucheck-linux-x86_64
./kafuucheck-linux-x86_64 --version
```

---

## Getting Started

### Prerequisites

- **Rust Toolchain:** `rustc` and `cargo` `>= 1.78` ([rustup.rs](https://rustup.rs/))
- **Git**

### Installation

1. Clone the repository:
   ```bash
   git clone https://github.com/AYoob200/KafuuCheck.git
   cd KafuuCheck
   ```

2. Build the release binary:
   ```bash
   cargo build --release -p kafuu-cli
   ```
   The compiled binary is written to `target/release/kafuu` (or `target/release/kafuu.exe` on Windows). Or install it globally with `cargo install --path crates/kafuu-cli`.

3. Verify the workspace test suite (100% offline using local `wiremock` and `axum` listeners):
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```

---

## Usage

### 1. Headless CLI / CI Check (`kafuu check`)

Run static-only call-graph, data-flow, and architecture inspection without a live server:

```bash
# Inspect the included ASP.NET Core sample fixture with call-tree & data-flow lineage
kafuu check --workspace crates/kafuu-core/tests/fixtures/aspnet_sample --static-only --show-calls --show-flow

# Export a code-inferred OpenAPI 3.1.0 specification directly from source code
kafuu openapi --workspace crates/kafuu-core/tests/fixtures/aspnet_sample --out openapi.json
```

Original check command:

```bash
# Inspect the included ASP.NET Core sample fixture
cargo run -p kafuu-cli -- check \
  --workspace crates/kafuu-core/tests/fixtures/aspnet_sample \
  --static-only

# Inspect the NestJS sample fixture with JSON output
cargo run -p kafuu-cli -- check \
  --workspace crates/kafuu-core/tests/fixtures/nestjs_sample \
  --static-only \
  --format json
```

Run live readiness evaluation against a running backend and export SARIF v2.1.0:

```bash
cargo run -p kafuu-cli -- check \
  --workspace /path/to/your-backend \
  --base-url http://127.0.0.1:5000 \
  --openapi openapi.json \
  --fuzz \
  --format sarif \
  --output kafuu.sarif
```

**Exit Codes:**
- `0`: All evaluated endpoints passed (and no warnings/architecture violations when `--fail-on-warn` is set).
- `1`: One or more endpoints failed (or warned under `--fail-on-warn`).
- `2`: Operational or setup error (invalid workspace, `kafuu.toml` error, invalid OpenAPI spec, unknown `--endpoint`, or unreachable `--base-url`).

### 2. Local Web UI & HTTP/WebSocket Server (`kafuu serve`)

Start the single-binary Studio server (auto-detects project port & opens the browser):

```bash
kafuu serve --workspace crates/kafuu-core/tests/fixtures/aspnet_sample
```

#### Instant Team Sharing (`kafuu serve --share`)

Share your local Studio session (or target backend) with QA and Backend teammates over an ephemeral `https://*.trycloudflare.com` URL using [Cloudflare Quick Tunnels](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/do-more-with-tunnels/trycloudflare/) (requires `cloudflared` on `PATH` or configured via `--cloudflared-bin` / `[share] cloudflared_path`):

```bash
# Share KafuuCheck Studio with an auto-generated access token (recommended)
kafuu serve --workspace /path/to/your-backend --share

# Share in read-only mode (hides source snippets & blocks POST/PUT/PATCH/DELETE)
kafuu serve --workspace /path/to/your-backend --share --share-read-only

# Share the target local API directly (for Postman, curl, or mobile testing)
kafuu serve --workspace /path/to/your-backend --share --share-target api

# Override the cloudflared transport protocol (defaults to http2; also supports auto or quic)
kafuu serve --workspace /path/to/your-backend --share --share-protocol auto
```

Quick Tunnels default to `--protocol http2` (TCP/443) so corporate firewalls or strict NATs blocking QUIC/UDP port `7844` don't break sharing; you can override this via `--share-protocol` or `[share] protocol = "http2" | "auto" | "quic"` in `kafuu.toml`. If `cloudflared` encounters startup timeouts or runtime QUIC/retry errors, KafuuCheck surfaces the underlying stderr warnings (with an HTTP/2 fallback hint) in CLI logs, timeout errors, and the Studio Share modal/live banner. You can also start, copy, and stop Quick Tunnels on demand using the **Share** button in the Studio topbar. The tunnel automatically shuts down when `kafuu serve` exits.

#### Live Execution Path ("Hide Unreached") & Per-Function Timing

After running a request in **Try It Out**, switch to **Data-Flow & Call Graph**:
- **Zero-Injection Mode (Default):** Click **Hide Unreached** to hide untaken branches (`NotFound`, `Failure`, etc.), view `#1`/`#2`/`#3` step order numbers, and inspect branch outcomes with zero backend changes.
- **Exact Per-Function Timing (Opt-In):** `kafuu serve` exposes a built-in local OTLP/HTTP JSON collector at `POST /v1/traces` (and parses W3C `Server-Timing` headers directly from HTTP responses). Point your local backend's `OTEL_EXPORTER_OTLP_TRACES_ENDPOINT` to `http://127.0.0.1:<port>/v1/traces` (or click **⏱ Timing Setup** in the Data-Flow toolbar) to see exact **Inclusive ms**, **Self ms**, and **`%` latency bars** on every function node.

Or bind an explicit port with `cargo run`:

```bash
cargo run -p kafuu-cli -- serve \
  --workspace crates/kafuu-core/tests/fixtures/aspnet_sample \
  --host 127.0.0.1 \
  --port 7070
```

Open `http://127.0.0.1:7070` in your browser, or query the endpoints directly:
- `GET /` — Embedded API & Data-Flow Studio UI
- `GET /health` — Server health check
- `POST /rpc` — JSON-RPC 2.0 over HTTP
- `GET /ws` — Full-duplex JSON-RPC 2.0 over WebSocket

### 3. IDE Sidecar Mode (`kafuu --stdio`)

```bash
cargo run -p kafuu-cli -- --stdio
```

Reads and writes LSP `Content-Length`-framed JSON-RPC 2.0 messages over `stdin`/`stdout`, with `tracing` diagnostics isolated to `stderr`.

### 4. Configuration (`kafuu.toml`)

Copy [`kafuu.example.toml`](./kafuu.example.toml) to `kafuu.toml` in your target repository root:

```toml
[project]
framework = "auto" # "auto" | "aspnet-core" | "nestjs"

[server]
base_url = "http://127.0.0.1:5000"
openapi_source = "openapi.json"
snapshots_dir = ".kafuu/snapshots"

[auth.headers]
Authorization = "Bearer ${KAFUU_API_TOKEN:-dev-placeholder-token}"

[testing]
warmup_requests = 1
sample_requests = 5
enable_edge_fuzzing = false
allow_mutating_fuzz = false
exclude_fuzz_routes = ["/api/auth/*"]
timeout_ms = 5000

[thresholds]
latency_pass_median_ms = 200
latency_warn_median_ms = 500
max_payload_kb = 256
undocumented_fields = "warn" # "ignore" | "warn" | "fail"

[share]
protocol = "http2" # "http2" (default, firewall-friendly) | "auto" | "quic"
default_read_only = false
require_token = true
startup_timeout_secs = 20
```

---

## Contributing & License

Contributions are welcome. Before opening a pull request, ensure formatting, lints, and all tests pass:

1. Fork the repository and create a feature branch (`git checkout -b feat/my-feature`).
2. Implement your changes with unit/integration tests.
3. Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`.
4. Commit your changes and open a Pull Request.

Distributed under the **MIT License**. See [LICENSE](./LICENSE) for the full text.

---

## Contact

**Ayoub Al-Shouyoukh**

- GitHub: `github.com/AYoob200`
- LinkedIn: `linkedin.com/in/ayeob-alshwekh/`
- Email: `ayoobalshwekh@gmail.com`
