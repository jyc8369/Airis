//! `/v1/events` 읽기와 다시 연결하기.
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::Value;

use crate::api::{Api, Error};
use crate::contract::{self, Side, Verdict};

const MAX_EVENT: usize = 8 * 1024 * 1024;

/// 바이트 조각을 받아 `data:` 이벤트를 꺼낸다.
#[derive(Default)]
pub struct Parser {
    line: Vec<u8>,
    data: String,
}

impl Parser {
    /// 너무 큰 이벤트면 Err. 연결을 새로 해야 한다.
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
    /// 연결됐다. 받는 쪽은 목록과 열린 대화를 다시 읽는다.
    Connected,
    Offline,
    Unauthorized,
    /// 서버의 API 계약 버전이 앱과 다르다. 연결을 멈춘다.
    Mismatch { server: Option<String>, side: Side },
    Event(Value),
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// 서버에 청하는 ping 간격(초).
    pub ping: u64,
    /// 이 시간 동안 아무것도 안 오면 끊긴 것으로 본다.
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

/// 끊길 때마다 늘어나는 간격으로 다시 연결한다. 서버가 거부하면(401) 멈추고,
/// API 계약 버전이 다르면 멈춘다. 읽기 전에 매번 버전을 확인한다.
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
                        // 무언가 받았으면 살아 있는 연결이었다.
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
