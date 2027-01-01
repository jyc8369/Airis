//! Subscription usage (GET /v1/usage). Converts the response into the shape the screen uses directly.
//! Reset times are shown in KST (UTC+9).
use serde::Serialize;
use serde_json::Value;

use crate::api::Error;

const ZONE_MS: i64 = 9 * 3600 * 1000;
const MINUTE_MS: i64 = 60 * 1000;
const DAY_MS: i64 = 24 * 3600 * 1000;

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
    pub reset: Option<String>,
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
pub fn parse(value: &Value, now_ms: i64) -> Option<Vec<Provider>> {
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
            .map(|rows| rows.iter().filter_map(|row| limit(row, now_ms)).collect())
            .unwrap_or_default();
        out.push(Provider { name: engine_name(&engine), engine, ok, error, plan, limits });
    }
    Some(out)
}

fn limit(row: &Value, now_ms: i64) -> Option<Limit> {
    let name = row.get("name")?.as_str()?.to_string();
    let raw = row.get("used_percent")?.as_f64()?;
    let percent = if raw.is_finite() { raw.clamp(0.0, 100.0) } else { 0.0 };
    let reset = row
        .get("resets_at")
        .and_then(Value::as_i64)
        .map(|at| reset_text(now_ms, at));
    Some(Limit {
        name,
        percent,
        percent_text: format!("{}% used", percent.round() as i64),
        level: level(percent),
        reset,
    })
}

/// "Resets in 3h 12m". If a day or more is left, the date and time.
pub fn reset_text(now_ms: i64, at_ms: i64) -> String {
    let left = at_ms - now_ms;
    if left <= MINUTE_MS {
        return "Resets soon".into();
    }
    if left < DAY_MS {
        let minutes = left / MINUTE_MS;
        let (hours, mins) = (minutes / 60, minutes % 60);
        return match (hours, mins) {
            (0, m) => format!("Resets in {m}m"),
            (h, 0) => format!("Resets in {h}h"),
            (h, m) => format!("Resets in {h}h {m}m"),
        };
    }
    let (y, mo, d, h, mi) = civil(at_ms + ZONE_MS);
    let (now_y, ..) = civil(now_ms + ZONE_MS);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mon = MONTHS[(mo - 1) as usize];
    if y == now_y {
        format!("Resets {mon} {d} at {h:02}:{mi:02}")
    } else {
        format!("Resets {mon} {d}, {y} at {h:02}:{mi:02}")
    }
}

/// Milliseconds → (year, month, day, hour, minute). Date math uses the inverse of days-from-civil.
fn civil(ms: i64) -> (i64, i64, i64, i64, i64) {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, rem / 3600, rem % 3600 / 60)
}

/// Converts one server result into a screen result.
pub fn view(result: Result<Value, Error>, now_ms: i64) -> View {
    match result {
        Ok(value) => match parse(&value, now_ms) {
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
