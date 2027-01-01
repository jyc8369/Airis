//! API contract version judgment. Does not start a server; only checks the values.
use std::cmp::Ordering;

use airis_core::contract::{API_VERSION, Side, Verdict, compare, judge, judge_against};

#[test]
fn matching_version_passes() {
    assert_eq!(judge(Some("0.1")), Verdict::Match);
    assert_eq!(judge(Some(" 0.1 ")), Verdict::Match);
    assert_eq!(API_VERSION, "0.1");
}

#[test]
fn older_server_means_update_the_server() {
    assert_eq!(
        judge(Some("0.0")),
        Verdict::Mismatch { server: Some("0.0".into()), side: Side::ServerOlder }
    );
}

#[test]
fn newer_server_means_update_the_app() {
    assert_eq!(
        judge(Some("0.2")),
        Verdict::Mismatch { server: Some("0.2".into()), side: Side::AppOlder }
    );
    assert_eq!(
        judge(Some("1.0")),
        Verdict::Mismatch { server: Some("1.0".into()), side: Side::AppOlder }
    );
}

#[test]
fn missing_field_blocks_without_direction() {
    assert_eq!(judge(None), Verdict::Mismatch { server: None, side: Side::Unknown });
    assert_eq!(judge(Some("  ")), Verdict::Mismatch { server: None, side: Side::Unknown });
}

#[test]
fn unreadable_version_blocks_without_direction() {
    assert_eq!(
        judge(Some("beta")),
        Verdict::Mismatch { server: Some("beta".into()), side: Side::Unknown }
    );
    // Same digits with different characters are still treated as different.
    assert_eq!(
        judge(Some("0.1.0")),
        Verdict::Mismatch { server: Some("0.1.0".into()), side: Side::Unknown }
    );
    // Parts separated by dots are compared as numbers, so 0.10 is newer than 0.1.
    assert_eq!(
        judge_against(Some("0.10"), "0.1"),
        Verdict::Mismatch { server: Some("0.10".into()), side: Side::AppOlder }
    );
}

#[test]
fn comparison_is_numeric_per_part() {
    assert_eq!(compare("0.9", "0.10"), Some(Ordering::Less));
    assert_eq!(compare("1.0", "0.99"), Some(Ordering::Greater));
    assert_eq!(compare("0.1", "0.1.0"), Some(Ordering::Equal));
    assert_eq!(compare("x", "0.1"), None);
}
