//! airis-browser-host: Chrome Native Messaging on stdin/stdout, WebSocket to the server.
//! stdout carries only protocol frames; logs go to stderr.

mod link;
mod update;

use std::path::PathBuf;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

pub const PROTOCOL: &str = "0.1";
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_INBOUND: usize = 64 * 1024 * 1024;
const NATIVE_HOST_NAME: &str = "app.airis.browser";

#[derive(Deserialize)]
struct FileConfig {
    server: String,
    extension_dir: String,
}

pub struct Config {
    pub server: String,
    pub extension_dir: PathBuf,
}

fn load_config() -> Result<Config, String> {
    let path = match std::env::var_os("AIRIS_BROWSER_HOST_CONFIG") {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => std::env::current_exe()
            .map_err(|e| format!("cannot find the executable path: {e}"))?
            .with_file_name("airis-browser-host.json"),
    };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let file: FileConfig = serde_json::from_str(&text).map_err(|e| format!("{} is not valid: {e}", path.display()))?;
    if !file.server.starts_with("ws://") {
        return Err("server must be a ws:// URL".to_string());
    }
    if file.extension_dir.trim().is_empty() {
        return Err("extension_dir is empty".to_string());
    }
    Ok(Config { server: file.server, extension_dir: PathBuf::from(file.extension_dir) })
}

/// Encode one Native Messaging frame: 4-byte little-endian length, then UTF-8 JSON.
pub fn encode(value: &Value) -> Vec<u8> {
    let body = value.to_string().into_bytes();
    let mut out = Vec::with_capacity(body.len() + 4);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// Read one raw frame. `Ok(None)` means stdin closed.
async fn read_raw<R: tokio::io::AsyncRead + Unpin>(input: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    match input.read_exact(&mut header).await {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_INBOUND {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut body = vec![0u8; len];
    input.read_exact(&mut body).await?;
    Ok(Some(body))
}

#[tokio::main]
async fn main() {
    let config = match load_config() {
        Ok(config) => config,
        Err(message) => {
            eprintln!("airis-browser-host: {message}");
            std::process::exit(2);
        }
    };
    eprintln!("airis-browser-host {HOST_VERSION} for {NATIVE_HOST_NAME}");

    // stdin reader: frames from the extension, until stdin closes.
    let (ext_in_tx, mut ext_in_rx) = mpsc::unbounded_channel::<Value>();
    tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        loop {
            match read_raw(&mut stdin).await {
                Ok(Some(body)) => match serde_json::from_slice::<Value>(&body) {
                    Ok(value) => {
                        if ext_in_tx.send(value).is_err() {
                            break;
                        }
                    }
                    Err(e) => eprintln!("airis-browser-host: ignoring invalid JSON from extension: {e}"),
                },
                Ok(None) => break,
                Err(e) => {
                    eprintln!("airis-browser-host: stdin read failed: {e}");
                    break;
                }
            }
        }
    });

    // stdout writer: the only thing that writes to stdout.
    let (ext_out_tx, mut ext_out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    tokio::spawn(async move {
        let mut stdout = tokio::io::stdout();
        while let Some(bytes) = ext_out_rx.recv().await {
            if stdout.write_all(&bytes).await.is_err() || stdout.flush().await.is_err() {
                break;
            }
        }
    });

    // The extension must say hello first. Anything else before that is ignored.
    let hello = loop {
        match tokio::time::timeout(Duration::from_secs(3600), ext_in_rx.recv()).await {
            Ok(Some(value)) if value.get("type").and_then(Value::as_str) == Some("hello") => break value,
            Ok(Some(other)) => eprintln!("airis-browser-host: ignoring {other} before hello"),
            _ => {
                eprintln!("airis-browser-host: extension closed before hello");
                return;
            }
        }
    };
    link::run(config, hello, ext_in_rx, ext_out_tx).await;
    eprintln!("airis-browser-host: extension closed the connection, exiting");
}
