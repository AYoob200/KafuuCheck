use crate::rpc::framing::MAX_FRAME_BYTES;
use crate::rpc::handlers::RpcSession;
use crate::rpc::protocol::{RpcId, RpcResponse, PARSE_ERROR};
use crate::rpc::share_guard::{share_auth_middleware, RequestOrigin};
use crate::rpc::telemetry::{custom_spans_handler, otlp_traces_handler};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Extension, State};
use axum::http::{header, StatusCode, Uri};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use kafuu_core::model::{ShareProtocol, ShareStartOptions, ShareTarget, TunnelStatus};
use kafuu_core::WorkspaceEngine;
use rust_embed::RustEmbed;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tower_http::cors::CorsLayer;

#[derive(RustEmbed)]
#[folder = "../../ui/dist/"]
pub struct EmbeddedUiAssets;

pub fn build_app_router(session: Arc<RpcSession>) -> Router {
    build_app_router_with_share(session)
}

pub fn build_app_router_with_share(session: Arc<RpcSession>) -> Router {
    let share_policy = session.share_policy();
    Router::new()
        .route("/health", get(health_handler))
        .route("/rpc", post(http_rpc_handler))
        .route("/ws", get(ws_upgrade_handler))
        .route("/v1/traces", post(otlp_traces_handler))
        .route("/telemetry/spans", post(custom_spans_handler))
        .route("/", get(index_handler))
        .fallback(static_asset_handler)
        .layer(DefaultBodyLimit::max(MAX_FRAME_BYTES))
        .layer(CorsLayer::permissive())
        .layer(middleware::from_fn_with_state(
            share_policy,
            share_auth_middleware,
        ))
        .with_state(session)
}

async fn health_handler() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        json!({
            "status": "ok",
            "service": "kafuucheck",
            "version": env!("CARGO_PKG_VERSION"),
        })
        .to_string(),
    )
}

async fn http_rpc_handler(
    State(session): State<Arc<RpcSession>>,
    origin: Option<Extension<RequestOrigin>>,
    body: Bytes,
) -> Response {
    let origin = origin.map_or(RequestOrigin::Local, |Extension(o)| o);
    let raw_json = match std::str::from_utf8(&body) {
        Ok(s) => s,
        Err(e) => {
            let err_resp = RpcResponse::error(
                RpcId::Null,
                PARSE_ERROR,
                format!("invalid UTF-8 RPC payload: {e}"),
            );
            let json_str = serde_json::to_string(&err_resp).unwrap_or_default();
            return (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                json_str,
            )
                .into_response();
        }
    };

    match session.dispatch_with_origin(raw_json, origin).await {
        Some(reply) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            reply,
        )
            .into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

async fn ws_upgrade_handler(
    ws: WebSocketUpgrade,
    State(session): State<Arc<RpcSession>>,
    origin: Option<Extension<RequestOrigin>>,
) -> impl IntoResponse {
    let origin = origin.map_or(RequestOrigin::Local, |Extension(o)| o);
    ws.on_upgrade(move |socket| handle_ws_client(socket, session, origin))
}

async fn handle_ws_client(mut socket: WebSocket, session: Arc<RpcSession>, origin: RequestOrigin) {
    while let Some(msg_res) = socket.recv().await {
        let msg = match msg_res {
            Ok(m) => m,
            Err(err) => {
                tracing::debug!(error = %err, "websocket client disconnected");
                break;
            }
        };

        match msg {
            Message::Text(raw_json) => {
                if let Some(reply) = session.dispatch_with_origin(&raw_json, origin).await {
                    if socket.send(Message::Text(reply)).await.is_err() {
                        break;
                    }
                }
            }
            Message::Binary(bytes) => {
                let raw_json = match std::str::from_utf8(&bytes) {
                    Ok(s) => s.to_string(),
                    Err(e) => {
                        let err_resp = RpcResponse::error(
                            RpcId::Null,
                            PARSE_ERROR,
                            format!("invalid UTF-8 websocket frame: {e}"),
                        );
                        if let Ok(text) = serde_json::to_string(&err_resp) {
                            let _ = socket.send(Message::Text(text)).await;
                        }
                        continue;
                    }
                };
                if let Some(reply) = session.dispatch_with_origin(&raw_json, origin).await {
                    if socket.send(Message::Text(reply)).await.is_err() {
                        break;
                    }
                }
            }
            Message::Ping(payload) => {
                if socket.send(Message::Pong(payload)).await.is_err() {
                    break;
                }
            }
            Message::Pong(_) => {}
            Message::Close(_) => break,
        }
    }
}

async fn index_handler() -> Response {
    serve_embedded_path("index.html")
}

async fn static_asset_handler(uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');
    let asset_path = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };
    serve_embedded_path(asset_path)
}

fn serve_embedded_path(asset_path: &str) -> Response {
    if let Some(file) = EmbeddedUiAssets::get(asset_path) {
        let mime = mime_guess::from_path(asset_path).first_or_octet_stream();
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, mime.as_ref().to_string())],
            file.data.into_owned(),
        )
            .into_response();
    }

    // SPA client-side route fallback when no file extension is present
    if !asset_path.contains('.') {
        if let Some(index) = EmbeddedUiAssets::get("index.html") {
            return (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                index.data.into_owned(),
            )
                .into_response();
        }
    }

    (StatusCode::NOT_FOUND, "Not Found").into_response()
}

/// Options for `kafuu serve`.
#[derive(Debug, Clone)]
pub struct ServeOptions {
    pub host: String,
    pub port: Option<u16>,
    pub workspace: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub open_browser: bool,
    pub share: bool,
    pub share_target: ShareTarget,
    pub share_protocol: Option<ShareProtocol>,
    pub share_token: Option<String>,
    pub share_no_auth: bool,
    pub share_read_only: bool,
    pub cloudflared_bin: Option<PathBuf>,
}

pub async fn run_serve_command(opts: ServeOptions) -> anyhow::Result<()> {
    let session = Arc::new(RpcSession::new());
    session
        .set_cloudflared_bin(opts.cloudflared_bin.clone())
        .await;

    let mut share_cfg = kafuu_core::config::ShareConfig::default();
    if let Some(ws_path) = opts.workspace {
        let ws_clone = ws_path.clone();
        let cfg_clone = opts.config.clone();
        let (engine, summary) =
            tokio::task::spawn_blocking(move || WorkspaceEngine::index(ws_clone, cfg_clone))
                .await??;
        share_cfg = engine.config().share.clone();
        tracing::info!(
            files = summary.files_scanned,
            endpoints = summary.endpoints_found,
            base_url = %engine.config().server.base_url,
            "pre-indexed workspace for serve mode"
        );
        session.set_engine(engine).await;
    }

    let listener = bind_with_auto_port(&opts.host, opts.port).await?;
    let actual_addr = listener.local_addr()?;
    let url = format!("http://{actual_addr}");
    session.set_local_studio_url(url.clone()).await;
    tracing::info!(%url, "kafuu serve listening");

    if opts.share {
        let require_token =
            !opts.share_no_auth && (opts.share_token.is_some() || share_cfg.require_token);
        let read_only = opts.share_read_only || share_cfg.default_read_only;
        let status = session
            .start_share_tunnel(ShareStartOptions {
                target: Some(opts.share_target),
                protocol: opts.share_protocol.or(Some(share_cfg.protocol)),
                read_only: Some(read_only),
                require_token: Some(require_token),
                token: opts.share_token.clone(),
            })
            .await?;
        print_share_banner(&status);
    }

    if opts.open_browser {
        open_in_browser(&url);
    }

    let router = build_app_router(Arc::clone(&session));
    let serve_result = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await;

    if session.stop_share_tunnel().await {
        tracing::info!("cloudflare quick tunnel stopped");
    }

    serve_result?;
    Ok(())
}

fn print_share_banner(status: &TunnelStatus) {
    let public_url = status.public_url.as_deref().unwrap_or("<unknown>");
    let target_url = status.target_url.as_deref().unwrap_or("<unknown>");
    let target_name = match status.target {
        ShareTarget::Studio => "studio",
        ShareTarget::Api => "api",
    };
    eprintln!("====================================================================");
    eprintln!("  KafuuCheck Live Share Active (Cloudflare Quick Tunnel)");
    eprintln!("  Public URL : {public_url}");
    if let Some(tok_url) = status.share_url_with_token.as_deref() {
        eprintln!("  Share Link : {tok_url}");
    }
    eprintln!("  Target     : {target_name} ({target_url})");
    eprintln!("  Protocol   : {}", status.protocol.as_cli_arg());
    if status.auth_enabled {
        eprintln!(
            "  Protection : Token Auth ENABLED | Read-Only: {}",
            status.read_only
        );
    } else {
        eprintln!(
            "  Protection : NONE (--share-no-auth) -- ANYONE WITH THE URL CAN ACCESS | Read-Only: {}",
            status.read_only
        );
    }
    eprintln!("  WARNING    : Your local session is temporarily reachable online.");
    eprintln!("               Press Ctrl+C to shut down the server and tunnel.");
    eprintln!("====================================================================");
}

async fn bind_with_auto_port(
    host: &str,
    requested_port: Option<u16>,
) -> anyhow::Result<TcpListener> {
    if let Some(p) = requested_port {
        return Ok(TcpListener::bind((host, p)).await?);
    }

    for candidate in [7070u16, 17070, 18080, 8080, 0] {
        match TcpListener::bind((host, candidate)).await {
            Ok(listener) => return Ok(listener),
            Err(err) => {
                tracing::debug!(
                    host,
                    port = candidate,
                    error = %err,
                    "port unavailable; trying next candidate"
                );
            }
        }
    }

    Ok(TcpListener::bind((host, 0)).await?)
}

fn open_in_browser(url: &str) {
    #[cfg(target_os = "windows")]
    let res = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();

    #[cfg(target_os = "macos")]
    let res = std::process::Command::new("open").arg(url).spawn();

    #[cfg(all(unix, not(target_os = "macos")))]
    let res = std::process::Command::new("xdg-open").arg(url).spawn();

    if let Err(err) = res {
        tracing::warn!(%url, error = %err, "failed to open browser automatically");
    }
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
    tracing::info!("shutdown signal received; stopping server");
}
