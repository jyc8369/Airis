//! Parsing of usage responses.
use airis_core::api::Error;
use airis_core::usage::{Level, level, parse, view};
use serde_json::json;

const NOW: i64 = 1_798_329_600_000; // 2026-12-27 00:00 UTC

#[test]
fn levels_switch_at_80_and_95() {
    assert_eq!(level(79.9), Level::Normal);
    assert_eq!(level(80.0), Level::Warn);
    assert_eq!(level(94.9), Level::Warn);
    assert_eq!(level(95.0), Level::Danger);
}

#[test]
fn parses_three_providers_and_clamps() {
    let body = json!({"time": NOW, "providers": [
        {"engine": "claude", "ok": true, "error": null, "plan": null, "fetched": NOW,
         "limits": [{"name": "5-hour", "used_percent": 94.0, "resets_at": NOW + 3_600_000},
                    {"name": "Weekly", "used_percent": 23.4, "resets_at": null}]},
        {"engine": "codex", "ok": false, "error": "Login required.", "plan": null, "fetched": NOW, "limits": []},
        {"engine": "future", "ok": true, "error": null, "plan": "Premium", "fetched": NOW,
         "limits": [{"name": "Weekly · Opus", "used_percent": 150.0, "resets_at": null}]}
    ]});
    let providers = parse(&body).unwrap();
    assert_eq!(providers.len(), 3);
    assert_eq!(providers[0].name, "Claude");
    assert_eq!(providers[0].limits[0].percent_text, "94% used");
    assert_eq!(providers[0].limits[0].level, Level::Warn);
    assert_eq!(providers[0].limits[0].resets_at, Some(NOW + 3_600_000));
    assert_eq!(providers[0].limits[1].resets_at, None);
    assert_eq!(providers[1].error.as_deref(), Some("Login required."));
    assert!(providers[1].limits.is_empty());
    assert_eq!(providers[2].name, "future");
    assert_eq!(providers[2].plan.as_deref(), Some("Premium"));
    assert_eq!(providers[2].limits[0].percent, 100.0);
}

#[test]
fn bad_shape_is_none() {
    assert!(parse(&json!({"nope": 1})).is_none());
    assert!(parse(&json!({"providers": [{"ok": true}]})).is_none());
}

#[test]
fn view_maps_failures() {
    let ok = view(Ok(json!({"providers": []})));
    assert_eq!(ok.status, "ready");
    assert_eq!(view(Err(Error::Missing)).status, "old");
    assert_eq!(view(Err(Error::Offline)).status, "offline");
    let other = view(Err(Error::Unauthorized));
    assert_eq!(other.status, "error");
    assert!(other.message.unwrap().contains("refused"));
}
