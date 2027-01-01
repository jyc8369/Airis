//! The WebSocket link to the server: connect, hello, forward frames both ways, reconnect with backoff.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::{Config, HOST_VERSION, encode, update};

const MAX_FRAME: usize = 1_000_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const BACKOFF_START: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

enum Ended {
    /// The server link dropped. Reconnect.
    Server,
    /// The extension side closed (stdin gone). Exit.
    Extension,
}

pub async fn run(
    config: Config,
    ext_hello: Value,
    mut ext_in: mpsc::UnboundedReceiver<Value>,
    ext_out: mpsc::UnboundedSender<Vec<u8>>,
) {
    // The host forwards the extension's hello as its own hello.
    let hello = json!({
        "type": "hello",
        "protocol": ext_hello.get("protocol").and_then(Value::as_str).unwrap_or_default(),
        "host_version": HOST_VERSION,
        "extension_version": ext_hello.get("extension_version").and_then(Value::as_str),
    });
    let mut backoff = BACKOFF_START;
    loop {
        match tokio::time::timeout(CONNECT_TIMEOUT, tokio_tungstenite::connect_async(config.server.as_str())).await {
            Ok(Ok((ws, _))) => {
                backoff = BACKOFF_START;
                eprintln!("airis-browser-host: connected to {}", config.server);
                send_ext(&ext_out, json!({ "type": "server", "connected": true }));
                let ended = session(ws, &hello, &config, &mut ext_in, &ext_out).await;
                send_ext(&ext_out, json!({ "type": "server", "connected": false }));
                if let Ended::Extension = ended {
                    return;
                }
                eprintln!("airis-browser-host: server link ended, reconnecting");
            }
            Ok(Err(e)) => eprintln!("airis-browser-host: connect to {} failed: {e}", config.server),
            Err(_) => eprintln!("airis-browser-host: connect to {} timed out", config.server),
        }
        if !wait_offline(&mut ext_in, backoff).await {
            return;
        }
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

/// Sleep for `duration`, but notice the extension closing. Returns false if it closed.
/// Frames from the extension while offline are dropped: the server has already failed those requests.
async fn wait_offline(ext_in: &mut mpsc::UnboundedReceiver<Value>, duration: Duration) -> bool {
    let deadline = tokio::time::sleep(duration);
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            _ = &mut deadline => return true,
            frame = ext_in.recv() => {
                if frame.is_none() {
                    return false;
                }
            }
        }
    }
}

fn send_ext(ext_out: &mpsc::UnboundedSender<Vec<u8>>, value: Value) {
    let _ = ext_out.send(encode(&value));
}

async fn session(
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    hello: &Value,
    config: &Config,
    ext_in: &mut mpsc::UnboundedReceiver<Value>,
    ext_out: &mpsc::UnboundedSender<Vec<u8>>,
) -> Ended {
    let (mut sink, mut stream) = ws.split();
    if sink.send(Message::Text(hello.to_string().into())).await.is_err() {
        return Ended::Server;
    }
    loop {
        tokio::select! {
            next = stream.next() => match next {
                Some(Ok(Message::Text(text))) => {
                    let (reply, reload) = handle_server_frame(text.as_str(), config, ext_out).await;
                    if let Some(reply) = reply
                        && sink.send(Message::Text(reply.into())).await.is_err()
                    {
                        return Ended::Server;
                    }
                    if reload {
                        send_ext(ext_out, json!({ "type": "reload" }));
                    }
                }
                Some(Ok(Message::Ping(payload))) => {
                    if sink.send(Message::Pong(payload)).await.is_err() {
                        return Ended::Server;
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return Ended::Server,
                Some(Ok(_)) => {}
            },
            frame = ext_in.recv() => match frame {
                Some(value) => {
                    if value.get("type").and_then(Value::as_str) == Some("response") {
                        if sink.send(Message::Text(value.to_string().into())).await.is_err() {
                            return Ended::Server;
                        }
                    } else {
                        eprintln!("airis-browser-host: ignoring extension frame {}", value.get("type").unwrap_or(&Value::Null));
                    }
                }
                None => return Ended::Extension,
            },
        }
    }
}

/// Handle one frame from the server. Returns the reply text, and whether to send a reload to the extension afterwards.
async fn handle_server_frame(text: &str, config: &Config, ext_out: &mpsc::UnboundedSender<Vec<u8>>) -> (Option<String>, bool) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        eprintln!("airis-browser-host: ignoring invalid JSON from server");
        return (None, false);
    };
    if value.get("type").and_then(Value::as_str) != Some("request") {
        return (None, false);
    }
    let Some(id) = value.get("id").cloned() else {
        return (None, false);
    };
    let method = value.get("method").and_then(Value::as_str).unwrap_or_default().to_string();

    if method == "update" {
        let package = value.get("params").and_then(|p| p.get("package")).cloned().unwrap_or(Value::Null);
        let dir = config.extension_dir.clone();
        let outcome = tokio::task::spawn_blocking(move || update::install(&dir, &package))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));
        return match outcome {
            Ok(version) => (Some(json!({ "type": "response", "id": id, "result": { "version": version } }).to_string()), true),
            Err(message) => (
                Some(json!({ "type": "response", "id": id, "error": { "code": "UPDATE_FAILED", "message": message } }).to_string()),
                false,
            ),
        };
    }

    // Everything else goes to the extension unchanged.
    let bytes = encode(&value);
    if bytes.len() - 4 >= MAX_FRAME {
        return (Some(error_reply(&id, "BAD_REQUEST", "the request is too large for the extension")), false);
    }
    if ext_out.send(bytes).is_err() {
        return (Some(error_reply(&id, "NOT_CONNECTED", "the extension is not connected")), false);
    }
    (None, false)
}

fn error_reply(id: &Value, code: &str, message: &str) -> String {
    json!({ "type": "response", "id": id, "error": { "code": code, "message": message } }).to_string()
}
