//! Usage-limit lookup. Asks only the Claude and Codex CLIs for their limits and builds the answer for `GET /v1/usage`.
//! It does not call a model. It reads only the fields needed for the limits from the output; the raw text is included neither in the response nor in the logs.
//! The answer is remembered briefly (`Timing::cache`), and when requests overlap, the CLI runs only once.
//! When a lookup fails for any reason other than being signed out, the last successful answer is returned for
//! up to `Timing::stale`, marked `stale` and with the time it was received.

use std::future::Future;
use std::path::Path;
use std::pin::pin;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local, Utc};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::Mutex;
use tokio::time::{Instant, timeout};

use crate::models::Sources;
use crate::proc;
use crate::usage_text;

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
/// Asked only when `/usage` gave no limits. Of its answer only `loggedIn` is read.
const CLAUDE_AUTH_ARGS: [&str; 3] = ["auth", "status", "--json"];

/// How long an answer is remembered, the minimum interval that allows a forced refresh, and how long the last
/// successful answer may stand in for a failed lookup.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub cache: Duration,
    pub min_refresh: Duration,
    pub stale: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            cache: Duration::from_secs(60),
            min_refresh: Duration::from_secs(10),
            stale: Duration::from_secs(3600),
        }
    }
}

/// Failure causes. The wording is fixed and does not include the CLI's raw text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    NotFound,
    CannotRun,
    Timeout,
    NotLoggedIn,
    /// Signed in (or not known to be signed out), but no limits came back.
    Unavailable,
    BadFormat,
}

impl Failure {
    fn message(self) -> &'static str {
        match self {
            Failure::NotFound => "The executable was not found.",
            Failure::CannotRun => "It cannot be run.",
            Failure::Timeout => "Timed out.",
            Failure::NotLoggedIn => "Sign-in is required.",
            Failure::Unavailable => "Usage information is temporarily unavailable.",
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
    /// When the limits were received (Unix milliseconds).
    pub fetched: u64,
    /// The limits are from an earlier lookup because the latest one failed.
    pub stale: bool,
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
                    "fetched": p.fetched, "stale": p.stale, "limits": limits,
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
    cache: Mutex<Cache>,
}

#[derive(Default)]
struct Cache {
    report: Option<(Instant, Arc<Report>)>,
    /// The last successful answer of each provider, and when it was received.
    good: Vec<(Instant, Provider)>,
}

impl Usage {
    pub fn new(sources: Sources) -> Self {
        Self::with_timing(sources, Timing::default())
    }

    pub fn with_timing(sources: Sources, timing: Timing) -> Self {
        Usage { sources, timing, cache: Mutex::default() }
    }

    /// Returns the remembered answer or looks it up again. `refresh` only rebuilds answers older than `min_refresh`.
    pub async fn get(&self, refresh: bool) -> Arc<Report> {
        let mut cache = self.cache.lock().await;
        if let Some((at, report)) = cache.report.as_ref() {
            let age = at.elapsed();
            if age < self.timing.cache && (!refresh || age < self.timing.min_refresh) {
                return report.clone();
            }
        }
        let (mut report, signed_out) = self.fetch().await;
        for p in &mut report.providers {
            if p.error.is_none() {
                cache.good.retain(|(_, g)| g.engine != p.engine);
                cache.good.push((Instant::now(), p.clone()));
            } else if signed_out.contains(&p.engine) {
                // The next account's limits are not these.
                cache.good.retain(|(_, g)| g.engine != p.engine);
            } else if let Some((at, good)) = cache.good.iter().find(|(_, g)| g.engine == p.engine)
                && at.elapsed() < self.timing.stale
                && let Some(old) = stale(good, report.time)
            {
                *p = old;
            }
        }
        let report = Arc::new(report);
        cache.report = Some((Instant::now(), report.clone()));
        report
    }

    /// The new answer, and the engines that said they are signed out.
    async fn fetch(&self) -> (Report, Vec<&'static str>) {
        let s = &self.sources;
        let t = s.usage_timeout;
        let (claude, codex) = tokio::join!(
            bounded(t, claude(&s.claude_bin)),
            bounded(t, codex(&s.codex_bin)),
        );
        let signed_out = [("claude", &claude), ("codex", &codex)]
            .into_iter()
            .filter(|(_, r)| matches!(r, Err(Failure::NotLoggedIn)))
            .map(|(engine, _)| engine)
            .collect();
        let report = Report {
            time: now_ms(),
            providers: vec![provider("claude", claude), provider("codex", codex)],
        };
        (report, signed_out)
    }
}

/// The earlier answer marked as old. Limits whose reset has passed since are dropped, as their percentage is
/// certainly wrong; `None` if nothing is left. The mark is also put in `plan`, which the apps already show.
fn stale(good: &Provider, now: u64) -> Option<Provider> {
    let mut old = good.clone();
    old.limits.retain(|l| l.resets_at.is_none_or(|at| at > now));
    if old.limits.is_empty() {
        return None;
    }
    old.stale = true;
    let at = i64::try_from(old.fetched).ok().and_then(DateTime::from_timestamp_millis)?;
    let mark = format!("stale, as of {}", at.with_timezone(&Local).format("%b %-d %H:%M"));
    old.plan = Some(match old.plan {
        Some(plan) => format!("{plan} · {mark}"),
        None => mark,
    });
    Some(old)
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
        Ok(s) => Provider { engine, error: None, plan: s.plan, fetched, stale: false, limits: s.limits },
        Err(f) => Provider { engine, error: Some(f.message()), plan: None, fetched, stale: false, limits: Vec::new() },
    }
}

/// Clears the parent environment, passes only the allowlist, and starts it in a new process group in a temp folder.
/// Dropping the returned `Reaper` kills the process and everything it spawned.
fn spawn(bin: &Path, args: &[&str], stdin: Stdio) -> Result<(Child, proc::Reaper), Failure> {
    let marker = proc::new_marker();
    let mut cmd = Command::new(bin);
    cmd.args(args).current_dir(std::env::temp_dir()).stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::null());
    proc::prepare(&mut cmd, &marker);
    // A file that is being replaced at this moment (a CLI update) is busy for an instant, so it is tried again.
    let mut tries = 0;
    let child = loop {
        match cmd.spawn() {
            Ok(child) => break child,
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(Failure::NotFound),
            Err(_) => return Err(Failure::CannotRun),
        }
    };
    let pid = child.id().ok_or(Failure::BadFormat)?;
    let reaper = proc::Reaper::new(pid as i32, &marker);
    Ok((child, reaper))
}

/// Reads stdout to the end and waits for it to finish. Also says whether the exit code was zero.
async fn read_stdout(child: &mut Child) -> Result<(Vec<u8>, bool), Failure> {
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
    Ok((buf, status.success()))
}

async fn claude(bin: &Path) -> Result<Snapshot, Failure> {
    let (mut child, _reaper) = spawn(bin, &CLAUDE_ARGS, Stdio::null())?;
    let (out, success) = read_stdout(&mut child).await?;
    let result = if success {
        parse_claude(&String::from_utf8_lossy(&out), Utc::now())
    } else {
        Err(Failure::Unavailable)
    };
    match result {
        Err(Failure::Unavailable | Failure::BadFormat) if claude_signed_out(bin).await => Err(Failure::NotLoggedIn),
        other => other,
    }
}

/// True only if the CLI itself says it is signed out.
async fn claude_signed_out(bin: &Path) -> bool {
    let Ok((mut child, _reaper)) = spawn(bin, &CLAUDE_AUTH_ARGS, Stdio::null()) else {
        return false;
    };
    // The command exits non-zero when signed out, so the exit code is not looked at.
    let Ok((out, _)) = read_stdout(&mut child).await else {
        return false;
    };
    serde_json::from_slice::<Value>(&out).is_ok_and(|v| v["loggedIn"] == false)
}

async fn codex(bin: &Path) -> Result<Snapshot, Failure> {
    let (mut child, _reaper) = spawn(bin, &["app-server"], Stdio::piped())?;
    let result = read_codex(&mut child).await;
    let _ = child.kill().await;
    parse_codex(&result?)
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

/// The cause when the output ends without a response.
async fn exited(child: &mut Child) -> Failure {
    match timeout(DRAIN, child.wait()).await {
        Ok(Ok(status)) if !status.success() => Failure::Unavailable,
        _ => Failure::BadFormat,
    }
}

async fn send(stdin: &mut ChildStdin, msg: Value) -> Result<(), Failure> {
    let mut line = msg.to_string();
    line.push('\n');
    stdin.write_all(line.as_bytes()).await.map_err(|_| Failure::BadFormat)?;
    stdin.flush().await.map_err(|_| Failure::BadFormat)
}

/// Returns the result of the response whose id matches. `None` if the output ends without a response.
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
            return Err(rpc_failure(&v["error"]));
        }
        return Ok(Some(v["result"].clone()));
    }
}

/// A JSON-RPC error means signed out only if it says so (`codex account authentication required …`).
fn rpc_failure(error: &Value) -> Failure {
    let message = error["message"].as_str().unwrap_or_default().to_ascii_lowercase();
    let signed_out = ["authentication required", "login required", "not logged in", "unauthorized"].iter().any(|m| message.contains(m));
    if signed_out { Failure::NotLoggedIn } else { Failure::Unavailable }
}

/// Reads the output of `claude -p /usage --output-format stream-json`: the structured `usage_report`, or, when that
/// has no limits, the text of the `result` line.
fn parse_claude(out: &str, now: DateTime<Utc>) -> Result<Snapshot, Failure> {
    let lines: Vec<Value> = out.lines().filter_map(|line| serde_json::from_str(line.trim()).ok()).collect();
    let report = lines.iter().filter(|v| v["type"] == "assistant").find_map(|v| {
        let r = if v["usage_report"].is_null() { &v["message"]["usage_report"] } else { &v["usage_report"] };
        (!r.is_null()).then_some(r)
    });
    let structured = report.map(structured_limits);
    if let Some(Ok(found)) = &structured
        && !found.is_empty()
    {
        return Ok(Snapshot { plan: None, limits: found.clone() });
    }
    let text = lines.iter().find(|v| v["type"] == "result").and_then(|v| v["result"].as_str()).unwrap_or_default();
    let found: Vec<Limit> = usage_text::parse(text, now)
        .into_iter()
        .map(|l| Limit {
            name: claude_name(l.kind, if l.kind == "session" { "session" } else { "weekly" }, l.scope.as_deref()),
            used_percent: clamp(l.used_percent),
            resets_at: l.resets_at.and_then(|t| u64::try_from(t.timestamp_millis()).ok()),
        })
        .collect();
    if !found.is_empty() {
        return Ok(Snapshot { plan: None, limits: found });
    }
    if text.contains("Please run /login") {
        return Err(Failure::NotLoggedIn);
    }
    match structured {
        Some(Err(f)) => Err(f),
        Some(Ok(_)) => Err(Failure::Unavailable),
        None => Err(Failure::BadFormat),
    }
}

fn structured_limits(report: &Value) -> Result<Vec<Limit>, Failure> {
    let limits = report["rate_limits"]["limits"].as_array().ok_or(Failure::Unavailable)?;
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
    Ok(found)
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
        return Err(Failure::Unavailable);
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
        let snap = parse_claude(out, Utc::now()).unwrap();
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
    fn claude_text_stands_in_for_missing_limits() {
        let now: DateTime<Utc> = "2027-01-02T13:47:00Z".parse().unwrap();
        let text = "Current session: 29% used · 2h 46m of 5h · resets Jan 2, 10am (America/Regina)\nCurrent week (all models): 3% used · day 1 of 7 · resets Jan 9, 5am (America/Regina)";
        for limits in [Value::Null, json!([])] {
            let out = format!(
                "{}\n{}",
                json!({"type": "assistant", "usage_report": {"rate_limits": {"limits": limits}}}),
                json!({"type": "result", "result": text}),
            );
            assert_eq!(
                parse_claude(&out, now).unwrap().limits,
                [
                    Limit { name: "5-hour".into(), used_percent: 29.0, resets_at: Some(1_798_905_600_000) },
                    Limit { name: "Weekly".into(), used_percent: 3.0, resets_at: Some(1_799_492_400_000) },
                ]
            );
        }
        let none = json!({"type": "assistant", "usage_report": {"rate_limits": {"limits": null}}}).to_string();
        assert_eq!(parse_claude(&none, now).err(), Some(Failure::Unavailable));
    }

    #[test]
    fn only_an_authentication_error_means_signed_out() {
        let signed_out = json!({"code": -32600, "message": "codex account authentication required to read rate limits"});
        assert_eq!(rpc_failure(&signed_out), Failure::NotLoggedIn);
        assert_eq!(rpc_failure(&json!({"message": "error sending request"})), Failure::Unavailable);
    }
}
