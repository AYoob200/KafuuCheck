use clap::{Parser, Subcommand};
use kafuu_cli::check_cmd::{run_check_command, CheckOptions, OutputFormat};
use kafuu_cli::rpc;
use kafuu_cli::rpc::handlers::RpcSession;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "kafuu",
    version,
    about = "KafuuCheck multi-context backend inspector and readiness evaluator"
)]
struct Cli {
    /// Run as an LSP-framed JSON-RPC 2.0 server over stdin/stdout
    #[arg(long)]
    stdio: bool,

    #[command(subcommand)]
    command: Option<Commands>,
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
        }) => {
            if let Err(err) =
                rpc::server::run_serve_command(&host, port, Some(workspace), config, !no_open).await
            {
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
            })
            .await
        }
        None => {
            tracing::info!("no mode specified; use --stdio, serve, or check (see --help)");
            ExitCode::SUCCESS
        }
    }
}
