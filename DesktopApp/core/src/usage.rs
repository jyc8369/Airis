//! Subscription usage (GET /v1/usage). Converts the response into the shape the screen uses directly.
//! Reset times are sent as the instant they happen (epoch milliseconds); the screen formats them in local time.
use serde::Serialize;
use serde_json::Value;

use crate::api::Error;

#[derive(Serialize, Debug, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Normal,
    Warn,
    Danger,
}

/// 80% and above is a warning; 95% and above is danger.
pub fn level(percent: f64) -> Level {
    if percent >= 95.0 {
        Level::Danger
    } else if percent >= 80.0 {
        Level::Warn
    } else {
        Level::Normal
    }
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Limit {
    pub name: String,
    pub percent: f64,
    pub percent_text: String,
    pub level: Level,
    /// When the limit resets, in epoch milliseconds. None when the server does not say.
    pub resets_at: Option<i64>,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Provider {
    pub engine: String,
    pub name: String,
    pub ok: bool,
    pub error: Option<String>,
    pub plan: Option<String>,
    pub limits: Vec<Limit>,
}

/// Result the screen draws. status: ready | old | offline | error
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct View {
    pub status: &'static str,
    pub message: Option<String>,
    pub providers: Vec<Provider>,
}

fn engine_name(engine: &str) -> String {
    match engine {
        "claude" => "Claude".into(),
        "codex" => "Codex".into(),
        "grok" => "Grok".into(),
        other => other.into(),
    }
}

/// Converts one server response into per-engine card shapes. None if the shape is wrong.
pub fn parse(value: &Value) -> Option<Vec<Provider>> {
    let list = value.get("providers")?.as_array()?;
    let mut out = Vec::new();
    for item in list {
        let engine = item.get("engine")?.as_str()?.to_string();
        let ok = item.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let error = item.get("error").and_then(Value::as_str).map(str::to_string);
        let plan = item.get("plan").and_then(Value::as_str).filter(|p| !p.is_empty()).map(str::to_string);
        let limits = item
            .get("limits")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(limit).collect())
            .unwrap_or_default();
        out.push(Provider { name: engine_name(&engine), engine, ok, error, plan, limits });
    }
    Some(out)
}

fn limit(row: &Value) -> Option<Limit> {
    let name = row.get("name")?.as_str()?.to_string();
    let raw = row.get("used_percent")?.as_f64()?;
    let percent = if raw.is_finite() { raw.clamp(0.0, 100.0) } else { 0.0 };
    let resets_at = row.get("resets_at").and_then(Value::as_i64);
    Some(Limit {
        name,
        percent,
        percent_text: format!("{}% used", percent.round() as i64),
        level: level(percent),
        resets_at,
    })
}

/// Converts one server result into a screen result.
pub fn view(result: Result<Value, Error>) -> View {
    match result {
        Ok(value) => match parse(&value) {
            Some(providers) => View { status: "ready", message: None, providers },
            None => View {
                status: "error",
                message: Some("Can't read the usage reply.".into()),
                providers: vec![],
            },
        },
        Err(Error::Missing) => View {
            status: "old",
            message: Some("This server has no usage feature. Update the server.".into()),
            providers: vec![],
        },
        Err(Error::Offline) => View {
            status: "offline",
            message: Some(Error::Offline.to_string()),
            providers: vec![],
        },
        Err(other) => View { status: "error", message: Some(other.to_string()), providers: vec![] },
    }
}
