//! API 계약 버전 판정. 서버를 띄우지 않고 값만 본다.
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
    // 숫자는 같지만 글자가 달라도 다르다고 본다.
    assert_eq!(
        judge(Some("0.1.0")),
        Verdict::Mismatch { server: Some("0.1.0".into()), side: Side::Unknown }
    );
    // 점으로 나눈 조각끼리 숫자로 비교하므로 0.10은 0.1보다 새것이다.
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
