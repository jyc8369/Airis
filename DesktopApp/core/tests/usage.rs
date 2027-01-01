//! Parsing of usage responses and the reset-time text.
use airis_core::api::Error;
use airis_core::usage::{Level, level, parse, reset_text, view};
use serde_json::json;

const NOW: i64 = 1_798_329_600_000; // around 2026-12-27 00:00 UTC (KST 09:00)

#[test]
fn levels_switch_at_80_and_95() {
    assert_eq!(level(79.9), Level::Normal);
    assert_eq!(level(80.0), Level::Warn);
    assert_eq!(level(94.9), Level::Warn);
    assert_eq!(level(95.0), Level::Danger);
}

#[test]
fn reset_text_reads_plain_korean() {
    assert_eq!(reset_text(NOW, NOW + 3 * 3_600_000 + 12 * 60_000), "3시간 12분 뒤 초기화");
    assert_eq!(reset_text(NOW, NOW + 3_600_000), "1시간 뒤 초기화");
    assert_eq!(reset_text(NOW, NOW + 45 * 60_000), "45분 뒤 초기화");
    assert_eq!(reset_text(NOW, NOW + 10_000), "곧 초기화");
    // A day or more: a date. 2026-12-27 09:00 KST + 3 days = 12-30 09:00, + 5 hours = 14:00
    assert_eq!(reset_text(NOW, NOW + 3 * 86_400_000 + 5 * 3_600_000), "12월 30일 14:00 초기화");
    // For a date in the next year, the year is included.
    assert_eq!(reset_text(NOW, NOW + 7 * 86_400_000), "2027년 1월 3일 09:00 초기화");
}

#[test]
fn parses_three_providers_and_clamps() {
    let body = json!({"time": NOW, "providers": [
        {"engine": "claude", "ok": true, "error": null, "plan": null, "fetched": NOW,
         "limits": [{"name": "5시간", "used_percent": 94.0, "resets_at": NOW + 3_600_000},
                    {"name": "주간", "used_percent": 23.4, "resets_at": null}]},
        {"engine": "codex", "ok": false, "error": "로그인이 필요합니다.", "plan": null, "fetched": NOW, "limits": []},
        {"engine": "grok", "ok": true, "error": null, "plan": "Premium", "fetched": NOW,
         "limits": [{"name": "주간 · Opus", "used_percent": 150.0, "resets_at": null}]}
    ]});
    let providers = parse(&body, NOW).unwrap();
    assert_eq!(providers.len(), 3);
    assert_eq!(providers[0].name, "Claude");
    assert_eq!(providers[0].limits[0].percent_text, "94% 사용");
    assert_eq!(providers[0].limits[0].level, Level::Warn);
    assert_eq!(providers[0].limits[0].reset.as_deref(), Some("1시간 뒤 초기화"));
    assert_eq!(providers[0].limits[1].reset, None);
    assert_eq!(providers[1].error.as_deref(), Some("로그인이 필요합니다."));
    assert!(providers[1].limits.is_empty());
    assert_eq!(providers[2].plan.as_deref(), Some("Premium"));
    assert_eq!(providers[2].limits[0].percent, 100.0);
}

#[test]
fn bad_shape_is_none() {
    assert!(parse(&json!({"nope": 1}), NOW).is_none());
    assert!(parse(&json!({"providers": [{"ok": true}]}), NOW).is_none());
}

#[test]
fn view_maps_failures() {
    let ok = view(Ok(json!({"providers": []})), NOW);
    assert_eq!(ok.status, "ready");
    assert_eq!(view(Err(Error::Missing), NOW).status, "old");
    assert_eq!(view(Err(Error::Offline), NOW).status, "offline");
    let other = view(Err(Error::Unauthorized), NOW);
    assert_eq!(other.status, "error");
    assert!(other.message.unwrap().contains("거부"));
}
