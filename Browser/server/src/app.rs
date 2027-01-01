//! HTTP routes: `/health`, `/host` (WebSocket from the host), `/mcp` (MCP Streamable HTTP).

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, State};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, oneshot};

use crate::access;
use crate::hub::{Hub, HostHello};
use crate::mcp;

pub const PROTOCOL: &str = "0.1";
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const PING_EVERY: Duration = Duration::from_secs(20);

pub struct AppState {
    pub bind: SocketAddr,
    pub host_ips: Vec<IpAddr>,
    pub extension_dir: Option<PathBuf>,
    pub hub: Hub,
    pub sessions: Mutex<HashSet<String>>,
}

pub type Shared = std::sync::Arc<AppState>;

pub fn router(state: Shared) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/host", get(host_socket))
        .route("/mcp", post(mcp_post))
        .with_state(state)
}

async fn health(State(state): State<Shared>, headers: HeaderMap) -> Response {
    if access::has_origin(&headers) {
        return forbidden();
    }
    let status = state.hub.status().await;
    Json(json!({
        "ok": true,
        "protocol": PROTOCOL,
        "connected": status.connected,
        "extension_version": status.extension_version,
    }))
    .into_response()
}

fn forbidden() -> Response {
    (StatusCode::FORBIDDEN, "forbidden").into_response()
}

/// The host may be loopback or one of the configured IPs.
fn host_peer_allowed(state: &AppState, peer: IpAddr) -> bool {
    peer.is_loopback() || state.host_ips.contains(&peer)
}

async fn host_socket(
    State(state): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    if access::has_origin(&headers) || !host_peer_allowed(&state, peer.ip()) {
        return forbidden();
    }
    upgrade.on_upgrade(move |socket| host_session(state, socket))
}

/// One host connection: hello first, then requests and responses until it drops or is replaced.
async fn host_session(state: Shared, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let hello = match tokio::time::timeout(HELLO_TIMEOUT, stream.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => parse_hello(text.as_str()),
        _ => None,
    };
    let Some(hello) = hello else {
        let _ = sink.send(Message::Close(None)).await;
        return;
    };

    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<String>();
    let (close_tx, mut close_rx) = oneshot::channel::<()>();
    let id = state.hub.attach(hello, out_tx, close_tx).await;

    let writer = tokio::spawn(async move {
        let mut ping = tokio::time::interval(PING_EVERY);
        ping.tick().await;
        loop {
            tokio::select! {
                next = out_rx.recv() => match next {
                    Some(text) => {
                        if sink.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    None => break,
                },
                _ = ping.tick() => {
                    if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                }
            }
        }
        let _ = sink.send(Message::Close(None)).await;
    });

    loop {
        tokio::select! {
            _ = &mut close_rx => break,
            next = stream.next() => match next {
                Some(Ok(Message::Text(text))) => state.hub.handle_frame(id, text.as_str()).await,
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    state.hub.detach(id).await;
    writer.abort();
}

fn parse_hello(text: &str) -> Option<HostHello> {
    let value: Value = serde_json::from_str(text).ok()?;
    if value.get("type")?.as_str()? != "hello" {
        return None;
    }
    Some(HostHello {
        protocol: value.get("protocol")?.as_str()?.to_string(),
        host_version: value.get("host_version").and_then(Value::as_str).map(str::to_string),
        extension_version: value.get("extension_version").and_then(Value::as_str).map(str::to_string),
    })
}

async fn mcp_post(
    State(state): State<Shared>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if access::has_origin(&headers) {
        return forbidden();
    }
    let ip = peer.ip();
    if !(ip.is_loopback() || ip == state.bind.ip()) {
        return forbidden();
    }
    let message: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(_) => return rpc_error(Value::Null, -32700, "parse error"),
    };
    if !message.is_object() {
        return rpc_error(Value::Null, -32600, "invalid request: batches are not supported");
    }
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return rpc_error(message.get("id").cloned().unwrap_or(Value::Null), -32600, "invalid request: no method");
    };
    let Some(id) = message.get("id").cloned() else {
        // A notification: accepted with no body.
        return StatusCode::ACCEPTED.into_response();
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);

    if method == "initialize" {
        let session = new_session_id();
        state.sessions.lock().expect("sessions lock").insert(session.clone());
        let result = json!({
            "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "airis-browser", "version": env!("CARGO_PKG_VERSION") },
        });
        let mut response = Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response();
        if let Ok(value) = HeaderValue::from_str(&session) {
            response.headers_mut().insert("mcp-session-id", value);
        }
        return response;
    }

    let session = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let known = session
        .as_ref()
        .is_some_and(|s| state.sessions.lock().expect("sessions lock").contains(s));
    if !known {
        return (StatusCode::BAD_REQUEST, "missing or unknown Mcp-Session-Id").into_response();
    }
    let session = session.unwrap_or_default();

    let result = match method {
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": mcp::tool_definitions() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
            let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            mcp::call_tool(&state, &session, &name, arguments).await
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    };
    match result {
        Ok(result) => Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response(),
        Err((code, message)) => rpc_error(id, code, &message),
    }
}

fn rpc_error(id: Value, code: i64, message: &str) -> Response {
    Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })).into_response()
}

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

fn new_session_id() -> String {
    let n = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(n.to_le_bytes());
    hasher.update(nanos.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher
        .finalize()
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}
