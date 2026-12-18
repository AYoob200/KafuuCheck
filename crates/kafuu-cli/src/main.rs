use clap::{Parser, Subcommand};
use kafuu_cli::check_cmd::{
    run_check_command, run_openapi_command, CheckOptions, OpenapiOptions, OutputFormat,
};
use kafuu_cli::rpc;
use kafuu_cli::rpc::handlers::RpcSession;
use kafuu_cli::rpc::server::ServeOptions;
use kafuu_core::model::{ShareProtocol, ShareTarget};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

const CLI_LOGO: &str = r#"
    /\
   /  \    KafuuCheck — Zero-Injection API & Data-Flow Studio
  | o  |   Windows (DOS) / macOS / Linux
  |o  *|
   \  /
    \/
"#;

#[derive(Debug, Parser)]
#[command(
    name = "kafuu",
    version,
    before_help = CLI_LOGO,
    about = "KafuuCheck multi-context backend inspector and readiness evaluator"
)]
struct Cli {
    /// Run as an LSP-framed JSON-RPC 2.0 server over stdin/stdout
    #[arg(long)]
    stdio: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ShareTargetArg {
    Studio,
    Api,
}

impl From<ShareTargetArg> for ShareTarget {
    fn from(val: ShareTargetArg) -> Self {
        match val {
            ShareTargetArg::Studio => Self::Studio,
            ShareTargetArg::Api => Self::Api,
        }
    }
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum ShareProtocolArg {
    Http2,
    Quic,
    Auto,
}

impl From<ShareProtocolArg> for ShareProtocol {
    fn from(val: ShareProtocolArg) -> Self {
        match val {
            ShareProtocolArg::Http2 => Self::Http2,
            ShareProtocolArg::Quic => Self::Quic,
            ShareProtocolArg::Auto => Self::Auto,
        }
    }
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run HTTP + WebSocket JSON-RPC server with embedded Web UI
    Serve {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// Port to bind (auto-selects a free port if omitted)
        #[arg(long)]
        port: Option<u16>,
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        /// Do not automatically open the Web UI in the default browser
        #[arg(long)]
        no_open: bool,
        /// Start an ephemeral Cloudflare Quick Tunnel to share this session
        #[arg(long)]
        share: bool,
        /// What to expose via the Quick Tunnel (studio UI+proxy or target API directly)
        #[arg(long, value_enum, default_value_t = ShareTargetArg::Studio)]
        share_target: ShareTargetArg,
        /// Transport protocol for `cloudflared` (defaults to `[share].protocol` in kafuu.toml, or `http2`)
        #[arg(long, value_enum)]
        share_protocol: Option<ShareProtocolArg>,
        /// Custom access token/PIN for remote visitors (auto-generated if omitted)
        #[arg(long)]
        share_token: Option<String>,
        /// Disable token/PIN authentication for remote visitors (unsafe)
        #[arg(long, conflicts_with = "share_token")]
        share_no_auth: bool,
        /// Restrict remote visitors to read-only operations (blocks source snippets and mutating requests)
        #[arg(long)]
        share_read_only: bool,
        /// Explicit path to the `cloudflared` executable
        #[arg(long)]
        cloudflared_bin: Option<PathBuf>,
    },
    /// Run headless readiness check against a workspace
    Check {
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        openapi: Option<String>,
        #[arg(long)]
        endpoint: Option<String>,
        #[arg(long, value_enum, default_value_t = OutputFormat::Table)]
        format: OutputFormat,
        #[arg(long)]
        output: Option<PathBuf>,
        #[arg(long)]
        fuzz: bool,
        #[arg(long)]
        static_only: bool,
        #[arg(long)]
        fail_on_warn: bool,
        /// Print ASCII call-tree per endpoint (table format)
        #[arg(long)]
        show_calls: bool,
        /// Print cross-function data-flow lineage per endpoint (table format)
        #[arg(long)]
        show_flow: bool,
    },
    /// Export code-inferred OpenAPI 3.1.0 specification from workspace source code
    Openapi {
        #[arg(long, default_value = ".")]
        workspace: PathBuf,
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        spec_version: Option<String>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    let cli = Cli::parse();

    if cli.stdio {
        let session = Arc::new(RpcSession::new());
        if let Err(err) = rpc::stdio::run_stdio_loop(session).await {
            tracing::error!(error = %err, "stdio RPC loop failed");
            return ExitCode::from(2);
        }
        return ExitCode::SUCCESS;
    }

    match cli.command {
        Some(Commands::Serve {
            host,
            port,
            workspace,
            config,
            no_open,
            share,
            share_target,
            share_protocol,
            share_token,
            share_no_auth,
            share_read_only,
            cloudflared_bin,
        }) => {
            eprintln!("{CLI_LOGO}");
            let opts = ServeOptions {
                host,
                port,
                workspace: Some(workspace),
                config,
                open_browser: !no_open,
                share,
                share_target: share_target.into(),
                share_protocol: share_protocol.map(Into::into),
                share_token,
                share_no_auth,
                share_read_only,
                cloudflared_bin,
            };
            if let Err(err) = rpc::server::run_serve_command(opts).await {
                tracing::error!(error = %err, "serve command failed");
                return ExitCode::from(2);
            }
            ExitCode::SUCCESS
        }
        Some(Commands::Check {
            workspace,
            config,
            base_url,
            openapi,
            endpoint,
            format,
            output,
            fuzz,
            static_only,
            fail_on_warn,
            show_calls,
            show_flow,
        }) => {
            run_check_command(CheckOptions {
                workspace,
                config,
                base_url,
                openapi,
                endpoint,
                format,
                output,
                fuzz,
                static_only,
                fail_on_warn,
                show_calls,
                show_flow,
            })
            .await
        }
        Some(Commands::Openapi {
            workspace,
            config,
            title,
            spec_version,
            out,
        }) => run_openapi_command(OpenapiOptions {
            workspace,
            config,
            title,
            version: spec_version,
            out,
        }),
        None => {
            tracing::info!("no mode specified; use --stdio, serve, or check (see --help)");
            ExitCode::SUCCESS
        }
    }
}
