use crate::rpc::framing::MAX_FRAME_BYTES;
use crate::rpc::handlers::RpcSession;
use crate::rpc::protocol::{RpcId, RpcResponse, PARSE_ERROR};
use crate::rpc::share_guard::{share_auth_middleware, RequestOrigin};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Extension, State};
use axum::http::{header, StatusCode, Uri};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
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

pub async fn run_serve_command(
    host: &str,
    port: Option<u16>,
    workspace: Option<PathBuf>,
    config: Option<PathBuf>,
    open_browser: bool,
) -> anyhow::Result<()> {
    let session = Arc::new(RpcSession::new());

    if let Some(ws_path) = workspace {
        let ws_clone = ws_path.clone();
        let (engine, summary) =
            tokio::task::spawn_blocking(move || WorkspaceEngine::index(ws_clone, config)).await??;
        tracing::info!(
            files = summary.files_scanned,
            endpoints = summary.endpoints_found,
            base_url = %engine.config().server.base_url,
            "pre-indexed workspace for serve mode"
        );
        session.set_engine(engine).await;
    }

    let listener = bind_with_auto_port(host, port).await?;
    let actual_addr = listener.local_addr()?;
    let url = format!("http://{actual_addr}");
    tracing::info!(%url, "kafuu serve listening");

    if open_browser {
        open_in_browser(&url);
    }

    let router = build_app_router(session);
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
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
