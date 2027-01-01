//! Usage-limit lookup. Asks only the Claude, Codex, and Grok CLIs for their limits and builds the answer for `GET /v1/usage`.
//! It does not call a model. It reads only the fields needed for the limits from the output; the raw text is included neither in the response nor in the logs.
//! The answer is remembered briefly (`Timing::cache`), and when requests overlap, the CLI runs only once.

use std::future::Future;
use std::path::Path;
use std::pin::pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex;
use tokio::time::{Instant, timeout};

use crate::models::Sources;
use crate::proc;

/// Byte limit for CLI output.
const OUTPUT_CAP: u64 = 4 * 1024 * 1024;
/// Time to wait for the output of a child that has exited. This is for when a background process still holds the pipe.
const DRAIN: Duration = Duration::from_millis(300);
const CLAUDE_ARGS: [&str; 10] = [
    "-p",
    "/usage",
    "--output-format",
    "stream-json",
    "--verbose",
    "--tools",
    "",
    "--strict-mcp-config",
    "--safe-mode",
    "--no-session-persistence",
];

/// How long an answer is remembered, and the minimum interval that allows a forced refresh.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub cache: Duration,
    pub min_refresh: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing { cache: Duration::from_secs(60), min_refresh: Duration::from_secs(10) }
    }
}

/// Failure causes. The wording is fixed and does not include the CLI's raw text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    NotFound,
    CannotRun,
    Timeout,
    NotLoggedIn,
    BadFormat,
}

impl Failure {
    fn message(self) -> &'static str {
        match self {
            Failure::NotFound => "The executable was not found.",
            Failure::CannotRun => "It cannot be run.",
            Failure::Timeout => "Timed out.",
            Failure::NotLoggedIn => "Sign-in is required, or usage information cannot be retrieved.",
            Failure::BadFormat => "Unknown response format.",
        }
    }
}

/// One limit. `used_percent` is 0..100, and `resets_at` is Unix milliseconds.
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    pub name: String,
    pub used_percent: f64,
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Provider {
    pub engine: &'static str,
    /// A short sentence if it failed. `None` on success.
    pub error: Option<&'static str>,
    pub plan: Option<String>,
    pub fetched: u64,
    pub limits: Vec<Limit>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub time: u64,
    pub providers: Vec<Provider>,
}

impl Report {
    pub fn json(&self) -> Value {
        let providers: Vec<Value> = self
            .providers
            .iter()
            .map(|p| {
                let limits: Vec<Value> = p
                    .limits
                    .iter()
                    .map(|l| json!({"name": l.name, "used_percent": l.used_percent, "resets_at": l.resets_at}))
                    .collect();
                json!({
                    "engine": p.engine, "ok": p.error.is_none(), "error": p.error, "plan": p.plan,
                    "fetched": p.fetched, "limits": limits,
                })
            })
            .collect();
        json!({"time": self.time, "providers": providers})
    }
}

/// The parsed result for one CLI.
struct Snapshot {
    plan: Option<String>,
    limits: Vec<Limit>,
}

/// The usage lookup. Runs the three CLIs as the executables in the same `Sources`.
pub struct Usage {
    sources: Sources,
    timing: Timing,
    /// Because the lock is held during the lookup, overlapping requests wait for one lookup and receive the same answer.
    cache: Mutex<Option<(Instant, Arc<Report>)>>,
}

impl Usage {
    pub fn new(sources: Sources) -> Self {
        Self::with_timing(sources, Timing::default())
    }

    pub fn with_timing(sources: Sources, timing: Timing) -> Self {
        Usage { sources, timing, cache: Mutex::new(None) }
    }

    /// Returns the remembered answer or looks it up again. `refresh` only rebuilds answers older than `min_refresh`.
    pub async fn get(&self, refresh: bool) -> Arc<Report> {
        let mut cache = self.cache.lock().await;
        if let Some((at, report)) = cache.as_ref() {
            let age = at.elapsed();
            if age < self.timing.cache && (!refresh || age < self.timing.min_refresh) {
                return report.clone();
            }
        }
        let report = Arc::new(self.fetch().await);
        *cache = Some((Instant::now(), report.clone()));
        report
    }

    async fn fetch(&self) -> Report {
        let s = &self.sources;
        let t = s.usage_timeout;
        let (claude, codex, grok) = tokio::join!(
            bounded(t, claude(&s.claude_bin)),
            bounded(t, codex(&s.codex_bin)),
            bounded(t, grok(&s.grok_bin)),
        );
        Report {
            time: now_ms(),
            providers: vec![provider("claude", claude), provider("codex", codex), provider("grok", grok)],
        }
    }
}

fn now_ms() -> u64 {
    u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())).unwrap_or(u64::MAX)
}

/// If the time runs out, drops the future. The `Reaper` inside the dropped future kills the CLI's process tree.
async fn bounded(limit: Duration, run: impl Future<Output = Result<Snapshot, Failure>>) -> Result<Snapshot, Failure> {
    timeout(limit, run).await.unwrap_or(Err(Failure::Timeout))
}

fn provider(engine: &'static str, result: Result<Snapshot, Failure>) -> Provider {
    let fetched = now_ms();
    let result = result.and_then(|s| if s.limits.is_empty() { Err(Failure::BadFormat) } else { Ok(s) });
    match result {
        Ok(s) => Provider { engine, error: None, plan: s.plan, fetched, limits: s.limits },
        Err(f) => Provider { engine, error: Some(f.message()), plan: None, fetched, limits: Vec::new() },
    }
}

/// Clears the parent environment, passes only the allowlist, and starts it in a new process group in a temp folder.
/// Dropping the returned `Reaper` kills the process and everything it spawned.
fn spawn(bin: &Path, args: &[&str], stdin: Stdio) -> Result<(Child, proc::Reaper), Failure> {
    let marker = proc::new_marker();
    let mut cmd = Command::new(bin);
    cmd.args(args).current_dir(std::env::temp_dir()).stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::null());
    proc::prepare(&mut cmd, &marker);
    let child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { Failure::NotFound } else { Failure::CannotRun }
    })?;
    let pid = child.id().ok_or(Failure::BadFormat)?;
    let reaper = proc::Reaper::new(pid as i32, &marker);
    Ok((child, reaper))
}

/// Reads stdout to the end and waits for it to finish. A non-zero exit code is treated as a login problem.
async fn read_stdout(child: &mut Child) -> Result<Vec<u8>, Failure> {
    let stdout = child.stdout.take().ok_or(Failure::BadFormat)?;
    let mut buf = Vec::new();
    let mut reader = stdout.take(OUTPUT_CAP);
    let status = {
        let mut read = pin!(reader.read_to_end(&mut buf));
        tokio::select! {
            r = &mut read => {
                r.map_err(|_| Failure::BadFormat)?;
                child.wait().await.map_err(|_| Failure::BadFormat)?
            }
            status = child.wait() => {
                // The output of an exited child is received in full even if another process still holds the pipe.
                if let Ok(r) = timeout(DRAIN, &mut read).await {
                    r.map_err(|_| Failure::BadFormat)?;
                }
                status.map_err(|_| Failure::BadFormat)?
            }
        }
    };
    if buf.len() as u64 >= OUTPUT_CAP {
        return Err(Failure::BadFormat);
    }
    if !status.success() {
        return Err(Failure::NotLoggedIn);
    }
    Ok(buf)
}

async fn claude(bin: &Path) -> Result<Snapshot, Failure> {
    let (mut child, _reaper) = spawn(bin, &CLAUDE_ARGS, Stdio::null())?;
    let out = read_stdout(&mut child).await?;
    parse_claude(&String::from_utf8_lossy(&out))
}

async fn codex(bin: &Path) -> Result<Snapshot, Failure> {
    let (mut child, _reaper) = spawn(bin, &["app-server"], Stdio::piped())?;
    let result = read_codex(&mut child).await;
    let _ = child.kill().await;
    parse_codex(&result?)
}

async fn grok(bin: &Path) -> Result<Snapshot, Failure> {
    let (mut child, _reaper) = spawn(bin, &["usage", "--json"], Stdio::null())?;
    let out = read_stdout(&mut child).await?;
    parse_grok(&String::from_utf8_lossy(&out))
}

/// JSON-RPC conversation: initialize(1), initialized, account/rateLimits/read(2). Notifications and other ids are skipped.
async fn read_codex(child: &mut Child) -> Result<Value, Failure> {
    let mut stdin = child.stdin.take().ok_or(Failure::BadFormat)?;
    let stdout = child.stdout.take().ok_or(Failure::BadFormat)?;
    let mut lines = BufReader::new(stdout.take(OUTPUT_CAP)).lines();
    let init = json!({"id": 1, "method": "initialize",
        "params": {"clientInfo": {"name": "airis-relay", "version": env!("CARGO_PKG_VERSION")}}});
    send(&mut stdin, init).await?;
    if wait_for(&mut lines, 1).await?.is_none() {
        return Err(exited(child).await);
    }
    send(&mut stdin, json!({"method": "initialized"})).await?;
    send(&mut stdin, json!({"id": 2, "method": "account/rateLimits/read"})).await?;
    match wait_for(&mut lines, 2).await? {
        Some(result) => Ok(result),
        None => Err(exited(child).await),
    }
}

/// The cause when the output ends without a response. An abnormal exit is treated as a login problem.
async fn exited(child: &mut Child) -> Failure {
    match timeout(DRAIN, child.wait()).await {
        Ok(Ok(status)) if !status.success() => Failure::NotLoggedIn,
        _ => Failure::BadFormat,
    }
}

async fn send(stdin: &mut ChildStdin, msg: Value) -> Result<(), Failure> {
    let mut line = msg.to_string();
    line.push('\n');
    stdin.write_all(line.as_bytes()).await.map_err(|_| Failure::BadFormat)?;
    stdin.flush().await.map_err(|_| Failure::BadFormat)
}

/// Returns the result of the response whose id matches. `None` if the output ends without a response. A JSON-RPC error is a login problem.
async fn wait_for<R: AsyncBufRead + Unpin>(lines: &mut Lines<R>, id: u64) -> Result<Option<Value>, Failure> {
    loop {
        let Some(line) = lines.next_line().await.map_err(|_| Failure::BadFormat)? else {
            return Ok(None);
        };
        let Ok(v) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if v["id"].as_u64() != Some(id) || v.get("method").is_some() {
            continue;
        }
        if !v["error"].is_null() {
            return Err(Failure::NotLoggedIn);
        }
        return Ok(Some(v["result"].clone()));
    }
}

/// Finds `usage_report` in the output of `claude -p /usage --output-format stream-json` and parses it.
fn parse_claude(out: &str) -> Result<Snapshot, Failure> {
    let report = out
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .filter(|v| v["type"] == "assistant")
        .find_map(|v| {
            let r = if v["usage_report"].is_null() { v["message"]["usage_report"].clone() } else { v["usage_report"].clone() };
            (!r.is_null()).then_some(r)
        })
        .ok_or(Failure::BadFormat)?;
    let rate = &report["rate_limits"];
    let limits = rate["limits"].as_array().ok_or(Failure::NotLoggedIn)?;
    let mut found = Vec::new();
    let mut skipped = 0;
    for l in limits {
        let Some(used) = l["percent"].as_f64() else {
            skipped += 1;
            continue;
        };
        let kind = l["kind"].as_str().unwrap_or_default();
        let group = l["group"].as_str().unwrap_or_default();
        found.push(Limit {
            name: claude_name(kind, group, scope_label(&l["scope"])),
            used_percent: clamp(used),
            resets_at: l["resets_at"].as_str().and_then(parse_rfc3339_ms),
        });
    }
    if found.is_empty() && skipped > 0 {
        return Err(Failure::BadFormat);
    }
    Ok(Snapshot { plan: None, limits: found })
}

/// The display name of a limit that applies only to a specific model or feature.
fn scope_label(scope: &Value) -> Option<&str> {
    ["model", "surface"].iter().find_map(|key| scope[key]["display_name"].as_str())
}

fn claude_name(kind: &str, group: &str, scope: Option<&str>) -> String {
    match kind {
        "session" => "5-hour".into(),
        "weekly_all" => "Weekly".into(),
        _ => {
            let what = scope.filter(|s| !s.is_empty()).unwrap_or(kind);
            if group == "weekly" { format!("Weekly · {what}") } else { what.into() }
        }
    }
}

/// Parses the result of `account/rateLimits/read`. Includes the windows of all buckets; the `codex` bucket gets no name.
fn parse_codex(result: &Value) -> Result<Snapshot, Failure> {
    if !result.is_object() {
        return Err(Failure::BadFormat);
    }
    let buckets: Vec<&Value> = match result["rateLimitsByLimitId"].as_object() {
        Some(map) if !map.is_empty() => map.values().collect(),
        _ => vec![&result["rateLimits"]],
    };
    let buckets: Vec<&Value> = buckets.into_iter().filter(|b| !b.is_null()).collect();
    if buckets.is_empty() {
        return Err(Failure::NotLoggedIn);
    }
    let main = buckets.iter().find(|b| b["limitId"].as_str() == Some("codex")).unwrap_or(&buckets[0]);
    let plan = main["planType"].as_str().map(str::to_owned);
    let mut found = Vec::new();
    let mut skipped = 0;
    for b in &buckets {
        let id = b["limitId"].as_str();
        let suffix = b["limitName"].as_str().or(id).filter(|_| id != Some("codex"));
        for window in ["primary", "secondary"] {
            let w = &b[window];
            let Some(used) = w["usedPercent"].as_f64() else {
                skipped += usize::from(!w.is_null());
                continue;
            };
            let base = codex_window_name(w["windowDurationMins"].as_i64());
            let name = match suffix {
                Some(label) => format!("{base} · {label}"),
                None => base,
            };
            let resets_at = w["resetsAt"]
                .as_i64()
                .and_then(|s| u64::try_from(s).ok())
                .and_then(|s| s.checked_mul(1000));
            found.push(Limit { name, used_percent: clamp(used), resets_at });
        }
    }
    if found.is_empty() && skipped > 0 {
        return Err(Failure::BadFormat);
    }
    Ok(Snapshot { plan, limits: found })
}

/// A name decided by the window length in minutes. 300 minutes is 5 hours, 10080 minutes is weekly.
fn codex_window_name(minutes: Option<i64>) -> String {
    match minutes {
        Some(300) => "5-hour".into(),
        Some(10080) => "Weekly".into(),
        Some(n) => format!("{n} min"),
        None => "Unknown period".into(),
    }
}

/// Reads only `{"status","plan","period","usedPercent","resetsAt"}` from `grok usage --json`.
fn parse_grok(out: &str) -> Result<Snapshot, Failure> {
    // A single multi-line indented JSON object arrives. Even if a notice line is prepended, it is read from the first `{`.
    let start = out.find('{').ok_or(Failure::BadFormat)?;
    let v = serde_json::Deserializer::from_str(&out[start..])
        .into_iter::<Value>()
        .next()
        .and_then(Result::ok)
        .ok_or(Failure::BadFormat)?;
    if v["status"].as_str() != Some("ok") {
        return Err(Failure::NotLoggedIn);
    }
    let used = v["usedPercent"].as_f64().ok_or(Failure::BadFormat)?;
    let name = match v["period"].as_str() {
        Some("daily") => "Daily",
        Some("weekly") => "Weekly",
        Some("monthly") => "Monthly",
        _ => "Unknown period",
    };
    Ok(Snapshot {
        plan: v["plan"].as_str().map(str::to_owned),
        limits: vec![Limit {
            name: name.into(),
            used_percent: clamp(used),
            resets_at: v["resetsAt"].as_str().and_then(parse_rfc3339_ms),
        }],
    })
}

fn clamp(used: f64) -> f64 {
    used.clamp(0.0, 100.0)
}

/// Converts an RFC 3339 time (`2027-01-01T21:58:16Z`; fractions and offsets such as `+09:00` are allowed) to Unix milliseconds.
pub fn parse_rfc3339_ms(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        let text = s.get(range)?;
        (!text.is_empty() && text.bytes().all(|c| c.is_ascii_digit())).then(|| text.parse().ok())?
    };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b't' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (hour, minute, second) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let mut i = 19;
    let mut millis = 0;
    if b.get(i) == Some(&b'.') {
        let start = i + 1;
        i = start;
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
        if i == start {
            return None;
        }
        // Uses only millisecond precision.
        let frac = &s[start..i.min(start + 3)];
        millis = digits(start..start + frac.len())? * 10_i64.pow(3 - frac.len() as u32);
    }
    let offset = match b.get(i)? {
        b'Z' | b'z' => {
            i += 1;
            0
        }
        sign @ (b'+' | b'-') => {
            if b.get(i + 3) != Some(&b':') {
                return None;
            }
            let (oh, om) = (digits(i + 1..i + 3)?, digits(i + 4..i + 6)?);
            i += 6;
            let secs = oh * 3600 + om * 60;
            if *sign == b'+' { secs } else { -secs }
        }
        _ => return None,
    };
    if i != b.len() {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset;
    u64::try_from(secs.checked_mul(1000)?.checked_add(millis)?).ok()
}

/// Converts a Gregorian date to the number of days since 1970-01-01 (H. Hinnant's method).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00.5Z"), Some(500));
        assert_eq!(parse_rfc3339_ms("2000-03-01T00:00:00+01:00"), Some(951_865_200_000));
        assert_eq!(parse_rfc3339_ms("2027-01-01T21:58:16Z"), Some(1_798_840_696_000));
        assert_eq!(parse_rfc3339_ms("2027-01-01T21:58:16.123456789Z"), Some(1_798_840_696_123));
        assert_eq!(parse_rfc3339_ms("1969-12-31T23:59:59Z"), None);
        assert_eq!(parse_rfc3339_ms("2027-13-01T00:00:00Z"), None);
        assert_eq!(parse_rfc3339_ms("2027-01-01T00:00:00"), None);
        assert_eq!(parse_rfc3339_ms("2027-01-01T00:00:00+0100"), None);
        assert_eq!(parse_rfc3339_ms("soon"), None);
    }

    #[test]
    fn claude_limits_get_short_korean_names() {
        let out = concat!(
            r#"{"type":"system"}"#, "\n",
            r#"{"type":"assistant","message":{"usage_report":{"rate_limits":{"limits":["#,
            r#"{"kind":"session","percent":94.0,"group":"","scope":{},"resets_at":"2027-01-01T21:58:16Z"},"#,
            r#"{"kind":"weekly_all","percent":23,"group":"weekly","scope":{}},"#,
            r#"{"kind":"model","percent":150,"group":"weekly","scope":{"model":{"display_name":"Opus"}}},"#,
            r#"{"kind":"x","group":"","scope":{}}]}}}}"#,
        );
        let snap = parse_claude(out).unwrap();
        assert_eq!(snap.limits.len(), 3);
        assert_eq!(snap.limits[0], Limit { name: "5-hour".into(), used_percent: 94.0, resets_at: Some(1_798_840_696_000) });
        assert_eq!(snap.limits[1].name, "Weekly");
        assert_eq!(snap.limits[2], Limit { name: "Weekly · Opus".into(), used_percent: 100.0, resets_at: None });
    }

    #[test]
    fn codex_skips_notifications_and_names_secondary_bucket() {
        let result = json!({"rateLimitsByLimitId": {
            "codex": {"limitId": "codex", "planType": "plus", "primary": {"usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1798000000}},
            "spark": {"limitId": "spark", "limitName": "Spark", "secondary": {"usedPercent": 40, "windowDurationMins": 10080}},
        }});
        let snap = parse_codex(&result).unwrap();
        assert_eq!(snap.plan.as_deref(), Some("plus"));
        assert_eq!(snap.limits[0], Limit { name: "5-hour".into(), used_percent: 12.0, resets_at: Some(1_798_000_000_000) });
        assert_eq!(snap.limits[1], Limit { name: "Weekly · Spark".into(), used_percent: 40.0, resets_at: None });
    }

    #[test]
    fn grok_needs_status_ok() {
        let snap = parse_grok(r#"{"status":"ok","plan":"Premium","period":"weekly","usedPercent":61.3,"resetsAt":"2027-01-01T21:58:16Z","x":1}"#).unwrap();
        assert_eq!(snap.plan.as_deref(), Some("Premium"));
        assert_eq!(snap.limits[0].name, "Weekly");
        assert!(matches!(parse_grok(r#"{"status":"error"}"#), Err(Failure::NotLoggedIn)));
        assert!(matches!(parse_grok("noise"), Err(Failure::BadFormat)));
        let pretty = "{\n  \"status\": \"ok\",\n  \"period\": \"weekly\",\n  \"usedPercent\": 61.3\n}\n";
        assert_eq!(parse_grok(pretty).unwrap().limits[0].name, "Weekly");
    }
}
