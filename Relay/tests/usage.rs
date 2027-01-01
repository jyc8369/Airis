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

const GROK_OK: &str = r#"echo '{"status":"ok","plan":"Premium","period":"weekly","usedPercent":61.3,"resetsAt":"2027-01-01T21:58:16Z"}'"#;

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

/// Config that replaces the three CLIs with the fake scripts in this folder.
fn sources(dir: &Path, timeout: Duration) -> Sources {
    let mut s = Sources::new(dir);
    s.claude_bin = dir.join("claude");
    s.codex_bin = dir.join("codex");
    s.grok_bin = dir.join("grok");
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
async fn all_three_providers_report_limits() {
    let dir = temp();
    script(&dir.join("claude"), CLAUDE_OK);
    script(&dir.join("codex"), CODEX_OK);
    script(&dir.join("grok"), GROK_OK);
    let usage = Usage::new(sources(&dir, Duration::from_secs(10)));

    let report = usage.get(false).await.json();
    let names: Vec<&str> = report["providers"].as_array().unwrap().iter().map(|p| p["engine"].as_str().unwrap()).collect();
    assert_eq!(names, ["claude", "codex", "grok"]);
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

    let grok = provider(&report, "grok");
    assert_eq!(grok["ok"], true);
    assert_eq!(grok["plan"], "Premium");
    assert_eq!(
        grok["limits"],
        json!([{"name": "Weekly", "used_percent": 61.3, "resets_at": 1_798_840_696_000u64}])
    );
}

#[tokio::test]
async fn failing_and_hanging_providers_do_not_break_the_others() {
    let dir = temp();
    // A failing Claude returns its raw output, but that must not appear in the response.
    script(&dir.join("claude"), "echo SECRET-RAW-OUTPUT\nexit 3");
    // Codex does not answer. Its child processes must also be killed.
    script(&dir.join("codex"), "sleep 30 &\necho $! > @DIR@/codex-child\nwait");
    script(&dir.join("grok"), GROK_OK);
    let usage = Usage::new(sources(&dir, Duration::from_secs(1)));

    let started = Instant::now();
    let report = usage.get(false).await.json();
    assert!(started.elapsed() < Duration::from_secs(8), "{:?}", started.elapsed());

    let claude = provider(&report, "claude");
    assert_eq!(claude["ok"], false);
    assert_eq!(claude["error"], "Sign-in is required, or usage information cannot be retrieved.");
    assert_eq!(claude["limits"], json!([]));
    assert_eq!(claude["plan"], Value::Null);

    let codex = provider(&report, "codex");
    assert_eq!((codex["ok"].as_bool(), codex["error"].as_str()), (Some(false), Some("Timed out.")));
    assert_eq!(codex["limits"], json!([]));

    assert_eq!(provider(&report, "grok")["ok"], true);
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
    script(&dir.join("grok"), GROK_OK);
    let usage = Usage::new(sources(&dir, Duration::from_secs(5)));

    let report = usage.get(false).await.json();
    let claude = provider(&report, "claude");
    assert_eq!((claude["ok"].as_bool(), claude["error"].as_str()), (Some(false), Some("The executable was not found.")));
    assert!(!report.to_string().contains(dir.to_str().unwrap()));
    assert_eq!(provider(&report, "grok")["ok"], true);
}

#[tokio::test]
async fn answers_are_cached_and_refresh_is_limited() {
    let dir = temp();
    script(&dir.join("claude"), CLAUDE_OK);
    script(&dir.join("codex"), CODEX_OK);
    script(&dir.join("grok"), GROK_OK);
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
        Timing { cache: Duration::from_secs(60), min_refresh: Duration::ZERO },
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
    script(&dir.join("grok"), GROK_OK);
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
