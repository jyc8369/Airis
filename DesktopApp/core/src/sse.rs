//! Reading `/v1/events` and reconnecting.
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::Value;

use crate::api::{Api, Error};
use crate::contract::{self, Side, Verdict};

const MAX_EVENT: usize = 8 * 1024 * 1024;

/// Takes byte chunks and pulls out `data:` events.
#[derive(Default)]
pub struct Parser {
    line: Vec<u8>,
    data: String,
}

impl Parser {
    /// Returns Err for an event that is too large. The connection must be made again.
    #[allow(clippy::result_unit_err)]
    pub fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, ()> {
        let mut out = Vec::new();
        for &byte in chunk {
            if byte != b'\n' {
                self.line.push(byte);
                if self.line.len() > MAX_EVENT {
                    return Err(());
                }
                continue;
            }
            if self.line.last() == Some(&b'\r') {
                self.line.pop();
            }
            if self.line.is_empty() {
                if !self.data.is_empty() {
                    out.push(std::mem::take(&mut self.data));
                }
            } else if let Some(rest) = self.line.strip_prefix(b"data:") {
                let rest = rest.strip_prefix(b" ").unwrap_or(rest);
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(&String::from_utf8_lossy(rest));
                if self.data.len() > MAX_EVENT {
                    return Err(());
                }
            }
            self.line.clear();
        }
        Ok(out)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Signal {
    /// Connected. The receiver rereads the list and the open conversation.
    Connected,
    Offline,
    Unauthorized,
    /// The server's API contract version differs from the app's. Stops the connection.
    Mismatch { server: Option<String>, side: Side },
    Event(Value),
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Ping interval requested from the server (seconds).
    pub ping: u64,
    /// If nothing arrives for this long, the connection is considered dropped.
    pub idle: Duration,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            ping: 30,
            idle: Duration::from_secs(75),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
        }
    }
}

/// Reconnects with an interval that grows after each drop. If the server refuses (401), it stops,
/// and it also stops if the API contract version differs. The version is checked before every read.
pub async fn run(api: Api, timing: Timing, mut sink: impl FnMut(Signal) + Send) {
    let mut wait = timing.backoff_min;
    loop {
        match contract::verify(&api).await {
            Ok(Verdict::Mismatch { server, side }) => {
                sink(Signal::Mismatch { server, side });
                return;
            }
            Err(Error::Unauthorized) => {
                sink(Signal::Unauthorized);
                return;
            }
            Err(_) => sink(Signal::Offline),
            Ok(Verdict::Match) => match api.events(timing.ping).await {
                Ok(response) => {
                    sink(Signal::Connected);
                    let mut stream = response.bytes_stream();
                    let mut parser = Parser::default();
                    while let Ok(Some(Ok(chunk))) = tokio::time::timeout(timing.idle, stream.next()).await {
                        // If anything was received, the connection was alive.
                        wait = timing.backoff_min;
                        let Ok(events) = parser.push(&chunk) else { break };
                        for data in events {
                            if let Ok(value) = serde_json::from_str(&data) {
                                sink(Signal::Event(value));
                            }
                        }
                    }
                    sink(Signal::Offline);
                }
                Err(Error::Unauthorized) => {
                    sink(Signal::Unauthorized);
                    return;
                }
                Err(_) => sink(Signal::Offline),
            },
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(timing.backoff_max);
    }
}
