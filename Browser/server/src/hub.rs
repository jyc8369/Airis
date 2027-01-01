//! The single host link: attach/replace, request forwarding, response matching, timeouts.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::app::PROTOCOL;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
/// Frames to the extension must stay under 1 MB (Chrome's Native Messaging limit).
const MAX_FRAME: usize = 1_000_000;

#[derive(Debug, Clone)]
pub struct ToolError {
    pub code: String,
    pub message: String,
}

impl ToolError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.to_string(), message: message.into() }
    }
}

pub type Outcome = Result<Value, ToolError>;

pub struct HostHello {
    pub protocol: String,
    pub host_version: Option<String>,
    pub extension_version: Option<String>,
}

pub struct Status {
    pub connected: bool,
    pub host_version: Option<String>,
    pub extension_version: Option<String>,
}

struct HostLink {
    id: u64,
    hello: HostHello,
    out: mpsc::UnboundedSender<String>,
    close: Option<oneshot::Sender<()>>,
}

#[derive(Default)]
struct Inner {
    next_host_id: u64,
    next_request_id: u64,
    host: Option<HostLink>,
    pending: HashMap<u64, oneshot::Sender<Outcome>>,
}

impl Inner {
    /// Fail every waiting request. Called when the host drops or is replaced.
    fn fail_pending(&mut self) {
        for (_, tx) in self.pending.drain() {
            let _ = tx.send(Err(ToolError::new("NOT_CONNECTED", "the browser host disconnected")));
        }
    }
}

#[derive(Default)]
pub struct Hub {
    inner: Mutex<Inner>,
}

impl Hub {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("hub lock")
    }

    /// Register a host. A newer host replaces the older one, which is closed.
    pub async fn attach(&self, hello: HostHello, out: mpsc::UnboundedSender<String>, close: oneshot::Sender<()>) -> u64 {
        let mut inner = self.lock();
        if let Some(close) = inner.host.take().and_then(|mut old| old.close.take()) {
            let _ = close.send(());
        }
        inner.fail_pending();
        inner.next_host_id += 1;
        let id = inner.next_host_id;
        inner.host = Some(HostLink { id, hello, out, close: Some(close) });
        id
    }

    /// Forget a host when its connection ends. Only the current host clears the link.
    pub async fn detach(&self, id: u64) {
        let mut inner = self.lock();
        if inner.host.as_ref().is_some_and(|h| h.id == id) {
            inner.host = None;
            inner.fail_pending();
        }
    }

    pub async fn status(&self) -> Status {
        let inner = self.lock();
        match &inner.host {
            Some(host) => Status {
                connected: true,
                host_version: host.hello.host_version.clone(),
                extension_version: host.hello.extension_version.clone(),
            },
            None => Status {
                connected: false,
                host_version: None,
                extension_version: None,
            },
        }
    }

    /// Forward one tool call to the host and wait for its response.
    pub async fn call(&self, agent: &str, method: &str, params: Value) -> Outcome {
        let (request_id, rx) = {
            let mut inner = self.lock();
            let Some(host) = inner.host.as_ref() else {
                return Err(ToolError::new("NOT_CONNECTED", "the browser host is not connected"));
            };
            if host.hello.protocol != PROTOCOL && method != "update" {
                return Err(ToolError::new(
                    "PROTOCOL_MISMATCH",
                    format!("host protocol {} does not match server protocol {PROTOCOL}", host.hello.protocol),
                ));
            }
            let out = host.out.clone();
            inner.next_request_id += 1;
            let request_id = inner.next_request_id;
            let frame = json!({
                "type": "request",
                "id": request_id,
                "agent": agent,
                "method": method,
                "params": params,
            })
            .to_string();
            if method != "update" && frame.len() >= MAX_FRAME {
                return Err(ToolError::new("BAD_REQUEST", "the request is too large for the browser extension"));
            }
            let (tx, rx) = oneshot::channel();
            inner.pending.insert(request_id, tx);
            if out.send(frame).is_err() {
                inner.pending.remove(&request_id);
                return Err(ToolError::new("NOT_CONNECTED", "the browser host disconnected"));
            }
            (request_id, rx)
        };
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => Err(ToolError::new("NOT_CONNECTED", "the browser host disconnected")),
            Err(_) => {
                self.lock().pending.remove(&request_id);
                Err(ToolError::new("TIMEOUT", "the browser did not answer in 45 seconds"))
            }
        }
    }

    /// Handle one text frame from the host connection `id`.
    pub async fn handle_frame(&self, id: u64, text: &str) {
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return;
        };
        if value.get("type").and_then(Value::as_str) != Some("response") {
            return;
        }
        let Some(request_id) = value.get("id").and_then(Value::as_u64) else {
            return;
        };
        let outcome = if let Some(error) = value.get("error") {
            Err(ToolError::new(
                error.get("code").and_then(Value::as_str).unwrap_or("INTERNAL"),
                error.get("message").and_then(Value::as_str).unwrap_or("unknown error"),
            ))
        } else {
            Ok(value.get("result").cloned().unwrap_or(Value::Null))
        };
        let mut inner = self.lock();
        if inner.host.as_ref().is_some_and(|h| h.id == id)
            && let Some(tx) = inner.pending.remove(&request_id)
        {
            let _ = tx.send(outcome);
        }
    }
}
