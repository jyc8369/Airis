//! API 계약 버전 확인 (GET /v1/health). 앱과 서버의 `api` 값이 다르면 서버를 쓰지 못하게 막는다.
use std::cmp::Ordering;

use serde::Serialize;

use crate::api::{Api, Error};

/// 이 앱이 말하는 API 계약 버전. 서버는 `api` 값으로 알린다.
pub const API_VERSION: &str = "0.1";

/// 어느 쪽을 고쳐야 하는지. 숫자로 가릴 수 있을 때만 정한다.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    ServerOlder,
    AppOlder,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Match,
    /// `server`가 None이면 서버가 `api` 값을 보내지 않았다(예전 서버).
    Mismatch { server: Option<String>, side: Side },
}

pub fn judge(server: Option<&str>) -> Verdict {
    judge_against(server, API_VERSION)
}

/// [judge]와 같다. 앱 버전을 인자로 받는다.
pub fn judge_against(server: Option<&str>, app: &str) -> Verdict {
    let server = server.map(str::trim).filter(|s| !s.is_empty());
    if server == Some(app.trim()) {
        return Verdict::Match;
    }
    let side = match server.and_then(|s| compare(s, app)) {
        Some(Ordering::Less) => Side::ServerOlder,
        Some(Ordering::Greater) => Side::AppOlder,
        _ => Side::Unknown,
    };
    Verdict::Mismatch {
        server: server.map(str::to_string),
        side,
    }
}

/// 점으로 나눈 숫자끼리 비교한다. 숫자가 아니면 None.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    let x = numbers(a)?;
    let y = numbers(b)?;
    for i in 0..x.len().max(y.len()) {
        let p = x.get(i).copied().unwrap_or(0);
        let q = y.get(i).copied().unwrap_or(0);
        if p != q {
            return Some(p.cmp(&q));
        }
    }
    Some(Ordering::Equal)
}

fn numbers(version: &str) -> Option<Vec<u64>> {
    let text = version.trim();
    if text.is_empty() {
        return None;
    }
    text.split('.').map(|part| part.parse().ok()).collect()
}

/// 서버에 물어 판정한다. 닿지 못하면 Err(Offline)이고 불일치로 보지 않는다.
pub async fn verify(api: &Api) -> Result<Verdict, Error> {
    Ok(judge(api.health().await?.api.as_deref()))
}
