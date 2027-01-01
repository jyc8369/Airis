//! API contract version check (GET /v1/health). If the app's and the server's `api` values differ, the server is blocked from being used.
use std::cmp::Ordering;

use serde::Serialize;

use crate::api::{Api, Error};

/// API contract version this app speaks. The server reports it in `api`.
pub const API_VERSION: &str = "0.1";

/// Which side needs fixing. Only decided when the numbers can tell.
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
    /// If `server` is None, the server did not send an `api` value (an older server).
    Mismatch { server: Option<String>, side: Side },
}

pub fn judge(server: Option<&str>) -> Verdict {
    judge_against(server, API_VERSION)
}

/// Same as [judge]. Takes the app version as an argument.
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

/// Compares dot-separated numbers. None if they are not numbers.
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

/// Asks the server and judges. If it cannot be reached, Err(Offline) is returned and it is not treated as a mismatch.
pub async fn verify(api: &Api) -> Result<Verdict, Error> {
    Ok(judge(api.health().await?.api.as_deref()))
}
