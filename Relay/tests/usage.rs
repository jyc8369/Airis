//! Tests usage lookup with fake CLI scripts. Does not start the real CLI.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use airis_relay::models::Sources;
use airis_relay::usage::{Timing, Usage};
use serde_json::{Value, json};

const CLAUDE_OK: &str = r#"echo run >> @DIR@/claude-runs
echo '{"type":"system","subtype":"init"}'
echo '{"type":"assistant","message":{"usage_report":{"rate_limits":{"limits":[{"kind":"session","percent":94,"resets_at":"2027-01-01T21:58:16Z","group":"","scope":{}},{"kind":"weekly_all","percent":23,"resets_at":"2027-01-03T00:00:00Z","group":"weekly","scope":{}}]}}}}'"#;

const CODEX_OK: &str = r#"read init
echo '{"method":"thread/started","params":{}}'
echo '{"id":1,"result":{}}'
read initialized
read request
echo '{"id":2,"result":{"rateLimits":{"limitId":"codex","planType":"plus","primary":{"usedPercent":12,"windowDurationMins":300,"resetsAt":1798000000},"secondary":{"usedPercent":40,"windowDurationMins":10080,"resetsAt":1798600000}}}}'"#;


fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("u-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The scripts run in the temp folder like the CLIs do, so `@DIR@` is replaced with this test folder's absolute path.
fn script(path: &Path, body: &str) {
    let dir = path.parent().unwrap().display().to_string();
    let body = body.replace("@DIR@", &dir);
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Config that replaces the two CLIs with the fake scripts in this folder.
fn sources(dir: &Path, timeout: Duration) -> Sources {
    let mut s = Sources::new(dir);
    s.claude_bin = dir.join("claude");
    s.codex_bin = dir.join("codex");
    s.usage_timeout = timeout;
    s
}

fn runs(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("claude-runs")).map_or(0, |s| s.lines().count())
}

fn provider<'a>(report: &'a Value, engine: &str) -> &'a Value {
    report["providers"].as_array().unwrap().iter().find(|p| p["engine"] == engine).unwrap()
}

#[tokio::test]
async fn both_providers_report_limits() {
    let dir = temp();
    script(&dir.join("claude"), CLAUDE_OK);
    script(&dir.join("codex"), CODEX_OK);
    let usage = Usage::new(sources(&dir, Duration::from_secs(10)));

    let report = usage.get(false).await.json();
    let names: Vec<&str> = report["providers"].as_array().unwrap().iter().map(|p| p["engine"].as_str().unwrap()).collect();
    assert_eq!(names, ["claude", "codex"]);
    assert!(report["time"].as_u64().is_some());

    let claude = provider(&report, "claude");
    assert_eq!(claude["ok"], true);
    assert_eq!(claude["error"], Value::Null);
    assert_eq!(claude["plan"], Value::Null);
    assert!(claude["fetched"].as_u64().is_some());
    assert_eq!(
        claude["limits"],
        json!([
            {"name": "5-hour", "used_percent": 94.0, "resets_at": 1_798_840_696_000u64},
            {"name": "Weekly", "used_percent": 23.0, "resets_at": 1_798_934_400_000u64},
        ])
    );

    let codex = provider(&report, "codex");
    assert_eq!(codex["ok"], true);
    assert_eq!(codex["plan"], "plus");
    assert_eq!(
        codex["limits"],
        json!([
            {"name": "5-hour", "used_percent": 12.0, "resets_at": 1_798_000_000_000u64},
            {"name": "Weekly", "used_percent": 40.0, "resets_at": 1_798_600_000_000u64},
        ])
    );
}

#[tokio::test]
async fn failing_and_hanging_providers_do_not_break_the_others() {
    let dir = temp();
    // A failing Claude returns its raw output, but that must not appear in the response.
    script(&dir.join("claude"), "echo SECRET-RAW-OUTPUT\nexit 3");
    // Codex does not answer. Its child processes must also be killed.
    script(&dir.join("codex"), "sleep 30 &\necho $! > @DIR@/codex-child\nwait");
    let usage = Usage::new(sources(&dir, Duration::from_secs(1)));

    let started = Instant::now();
    let report = usage.get(false).await.json();
    assert!(started.elapsed() < Duration::from_secs(8), "{:?}", started.elapsed());

    let claude = provider(&report, "claude");
    assert_eq!(claude["ok"], false);
    assert_eq!(claude["error"], "Usage information is temporarily unavailable.");
    assert_eq!(claude["limits"], json!([]));
    assert_eq!(claude["plan"], Value::Null);

    let codex = provider(&report, "codex");
    assert_eq!((codex["ok"].as_bool(), codex["error"].as_str()), (Some(false), Some("Timed out.")));
    assert_eq!(codex["limits"], json!([]));

    assert!(!report.to_string().contains("SECRET-RAW-OUTPUT"));

    if let Ok(pid) = std::fs::read_to_string(dir.join("codex-child")) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).unwrap_or_default();
        assert!(stat.is_empty() || stat.contains(") Z "), "{stat}");
    }
}

#[tokio::test]
async fn missing_binary_is_reported_without_paths() {
    let dir = temp();
    script(&dir.join("codex"), CODEX_OK);
    let usage = Usage::new(sources(&dir, Duration::from_secs(5)));

    let report = usage.get(false).await.json();
    let claude = provider(&report, "claude");
    assert_eq!((claude["ok"].as_bool(), claude["error"].as_str()), (Some(false), Some("The executable was not found.")));
    assert!(!report.to_string().contains(dir.to_str().unwrap()));
}

#[tokio::test]
async fn answers_are_cached_and_refresh_is_limited() {
    let dir = temp();
    script(&dir.join("claude"), CLAUDE_OK);
    script(&dir.join("codex"), CODEX_OK);
    let usage = Usage::new(sources(&dir, Duration::from_secs(10)));

    let first = usage.get(false).await;
    let second = usage.get(false).await;
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(runs(&dir), 1);
    // If 10 seconds have not passed, refresh does not run the CLI either.
    let third = usage.get(true).await;
    assert!(Arc::ptr_eq(&first, &third));
    assert_eq!(runs(&dir), 1);

    // A looker with a refresh interval of 0 asks again.
    let eager = Usage::with_timing(
        sources(&dir, Duration::from_secs(10)),
        Timing { min_refresh: Duration::ZERO, ..Timing::default() },
    );
    eager.get(false).await;
    eager.get(true).await;
    assert_eq!(runs(&dir), 3);
}

#[tokio::test]
async fn overlapping_requests_share_one_round() {
    let dir = temp();
    script(&dir.join("claude"), &format!("sleep 0.3\n{CLAUDE_OK}"));
    script(&dir.join("codex"), CODEX_OK);
    let usage = Arc::new(Usage::new(sources(&dir, Duration::from_secs(10))));

    let calls: Vec<_> = (0..4)
        .map(|_| {
            let usage = usage.clone();
            tokio::spawn(async move { usage.get(false).await.json() })
        })
        .collect();
    let mut answers = Vec::new();
    for call in calls {
        answers.push(call.await.unwrap());
    }
    assert!(answers.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(runs(&dir), 1);
}

/// `/usage` answers whatever is in `usage-out`; `auth status` whatever is in `auth-out`.
const CLAUDE_FROM_FILES: &str = r#"if [ "$1" = auth ]; then cat @DIR@/auth-out; exit 0; fi
cat @DIR@/usage-out"#;

/// What the CLI printed when the bug was reproduced: no structured limits, the numbers only in the text.
const TEXT_ONLY: &str = r#"{"type":"assistant","usage_report":{"rate_limits":{"limits":null}}}
{"type":"result","result":"Current session: 29% used · 2h 46m of 5h · resets Jan 2, 10am (America/Regina)\nCurrent week (all models): 3% used · day 1 of 7 · resets Jan 9, 5am (America/Regina)"}"#;

const NOTHING: &str = r#"{"type":"assistant","usage_report":{"rate_limits":{"limits":null}}}
{"type":"result","result":"Estimated cost: $0.0000"}"#;

const NO_RESET: &str = r#"{"type":"result","result":"Current session: 29% used"}"#;

fn answers(dir: &Path, usage: &str, logged_in: bool) {
    std::fs::write(dir.join("usage-out"), format!("{usage}\n")).unwrap();
    std::fs::write(dir.join("auth-out"), format!("{{\"loggedIn\":{logged_in},\"email\":\"LEAK@example.com\"}}")).unwrap();
}

fn eager(dir: &Path, stale: Duration) -> Usage {
    script(&dir.join("claude"), CLAUDE_FROM_FILES);
    script(&dir.join("codex"), CODEX_OK);
    let timing = Timing { cache: Duration::ZERO, min_refresh: Duration::ZERO, stale };
    Usage::with_timing(sources(dir, Duration::from_secs(10)), timing)
}

async fn claude_of(usage: &Usage) -> Value {
    let report = usage.get(false).await.json();
    assert!(!report.to_string().contains("LEAK"));
    provider(&report, "claude").clone()
}

#[tokio::test]
async fn text_is_read_when_structured_limits_are_missing() {
    let dir = temp();
    let usage = eager(&dir, Duration::from_secs(3600));
    answers(&dir, TEXT_ONLY, true);
    let claude = claude_of(&usage).await;
    assert_eq!((claude["ok"].as_bool(), claude["stale"].as_bool()), (Some(true), Some(false)), "{claude}");
    assert_eq!(claude["limits"][0]["name"], "5-hour");
    assert_eq!(claude["limits"][0]["used_percent"], 29.0);
    assert_eq!(claude["limits"][1]["name"], "Weekly");
    assert!(claude["limits"][1]["resets_at"].is_u64());
}

#[tokio::test]
async fn last_answer_stands_in_marked_stale_until_signed_out() {
    let dir = temp();
    let usage = eager(&dir, Duration::from_secs(3600));
    answers(&dir, NO_RESET, true);
    let first = claude_of(&usage).await;

    answers(&dir, NOTHING, true);
    let old = claude_of(&usage).await;
    assert_eq!((old["ok"].as_bool(), old["stale"].as_bool(), &old["error"]), (Some(true), Some(true), &Value::Null));
    assert_eq!(old["limits"], first["limits"]);
    assert_eq!(old["fetched"], first["fetched"]);
    assert!(old["plan"].as_str().unwrap().starts_with("stale, as of "), "{old}");

    answers(&dir, NOTHING, false);
    let out = claude_of(&usage).await;
    assert_eq!((out["ok"].as_bool(), out["error"].as_str()), (Some(false), Some("Sign-in is required.")));
    // Signing out forgets the old numbers.
    answers(&dir, NOTHING, true);
    let after = claude_of(&usage).await;
    assert_eq!(after["error"], "Usage information is temporarily unavailable.");
}

#[tokio::test]
async fn stale_answers_are_bounded() {
    let dir = temp();
    let usage = eager(&dir, Duration::from_millis(200));
    answers(&dir, NO_RESET, true);
    claude_of(&usage).await;
    answers(&dir, NOTHING, true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let claude = claude_of(&usage).await;
    assert_eq!((claude["ok"].as_bool(), claude["stale"].as_bool()), (Some(false), Some(false)));
    assert_eq!(claude["limits"], json!([]));
}
