//! Order of decision, verification and replacement for updates. Replacement is checked through failure recovery, in a temporary folder.
use std::fs;
use std::path::PathBuf;

use airis_core::update::{
    Attempts, Entry, Manifest, check_bytes, newer_code, newer_desktop, offered, reverse, same_team, sha256_hex,
    swap, team_id,
};
use serde_json::json;

/// An empty folder used only by this test. The process number and the name are mixed so names do not collide.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("airis-update-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn entry(version: &str, bytes: &[u8]) -> Entry {
    Entry { version: version.into(), code: None, size: bytes.len() as u64, sha256: sha256_hex(bytes) }
}

#[test]
fn sha256_matches_known_vector() {
    assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
}

#[test]
fn desktop_only_moves_up() {
    assert!(newer_desktop("0.1.1", "0.1.2"));
    assert!(newer_desktop("0.1.9", "0.1.10"), "숫자로 비교해야 한다");
    assert!(!newer_desktop("0.1.2", "0.1.2"), "같은 버전은 새 것이 아니다");
    assert!(!newer_desktop("0.1.2", "0.1.1"), "낮추지 않는다");
    assert!(!newer_desktop("0.1.2", "garbage"), "읽을 수 없는 버전은 새 것이 아니다");
}

#[test]
fn android_uses_version_code() {
    assert!(newer_code(5, 6));
    assert!(!newer_code(6, 6));
    assert!(!newer_code(6, 5));
}

#[test]
fn offered_filters_older_and_equal() {
    let e = entry("0.1.2", b"x");
    assert_eq!(offered("0.1.1", Some(&e)), Some(&e));
    assert_eq!(offered("0.1.2", Some(&e)), None);
    assert_eq!(offered("0.1.1", None), None);
}

#[test]
fn verify_checks_size_and_hash() {
    let good = b"airis binary".to_vec();
    let e = entry("0.1.2", &good);
    assert!(check_bytes(&good, &e).is_ok());
    assert!(check_bytes(&good[..5], &e).is_err(), "크기가 다르면 거절");
    let mut bad = good.clone();
    bad[0] ^= 1;
    assert!(check_bytes(&bad, &e).is_err(), "내용이 다르면 거절");
    let upper = Entry { sha256: e.sha256.to_ascii_uppercase(), ..e.clone() };
    assert!(check_bytes(&good, &upper).is_ok(), "검증값 대소문자는 가리지 않는다");
}

#[test]
fn manifest_parses_the_contract_shape() {
    let value = json!({
        "android": {"version": "0.1.2", "code": 6, "size": 3, "sha256": "aa"},
        "windows": {"version": "0.1.2", "size": 4, "sha256": "bb"},
    });
    let m = Manifest::from_value(&value).unwrap();
    assert_eq!(m.android.as_ref().unwrap().code, Some(6));
    assert_eq!(m.windows.as_ref().unwrap().code, None);
    assert!(m.macos.is_none(), "게시되지 않은 플랫폼은 없다");
    assert!(m.entry("macos").is_none());
    assert!(m.entry("linux").is_none());
    assert!(Manifest::from_value(&json!({"windows": {"version": "0.1.2"}})).is_none(), "필드가 빠지면 읽지 않는다");
}

#[test]
fn attempts_stop_repeating_the_same_version() {
    let mut a = Attempts::default();
    assert!(a.may_try("0.1.2"));
    a.record("0.1.2");
    assert!(a.may_try("0.1.2"));
    a.record("0.1.2");
    assert!(!a.may_try("0.1.2"), "두 번 시도하면 멈춘다");
    assert!(a.may_try("0.1.3"), "다른 버전은 새로 시도한다");
    let back = Attempts::parse(&a.to_text());
    assert_eq!(back, a, "다시 시작 뒤에도 기록이 남는다");
    assert_eq!(Attempts::parse("not json"), Attempts::default());
}

#[test]
fn team_id_is_read_from_codesign_output() {
    let signed = "Executable=/x/Airis\nTeamIdentifier=ABCDE12345\nAuthority=Developer ID";
    assert_eq!(team_id(signed).as_deref(), Some("ABCDE12345"));
    assert_eq!(team_id("TeamIdentifier=not set"), Some("not set".into()));
    assert_eq!(team_id("no such line"), None);
    assert!(same_team(Some("A"), Some("A")));
    assert!(!same_team(Some("A"), Some("B")));
    assert!(!same_team(None, Some("A")), "모르면 같다고 하지 않는다");
}

#[test]
fn swap_replaces_the_target() {
    let dir = scratch("swap-ok");
    let (target, staged, backup) = (dir.join("Airis.exe"), dir.join("Airis.new.exe"), dir.join("Airis.old.exe"));
    fs::write(&target, b"old").unwrap();
    fs::write(&staged, b"new").unwrap();
    swap(&target, &staged, &backup).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert_eq!(fs::read(&backup).unwrap(), b"old");
    assert!(!staged.exists());
}

#[test]
fn swap_rolls_back_when_the_new_file_is_missing() {
    let dir = scratch("swap-rollback");
    let (target, staged, backup) = (dir.join("Airis.exe"), dir.join("Airis.new.exe"), dir.join("Airis.old.exe"));
    fs::write(&target, b"old").unwrap();
    assert!(swap(&target, &staged, &backup).is_err(), "새 파일이 없으면 실패");
    assert_eq!(fs::read(&target).unwrap(), b"old", "실패하면 옛 파일을 제자리에 되돌린다");
    assert!(!backup.exists());
}

#[test]
fn reverse_restores_the_old_file_after_a_failed_launch() {
    let dir = scratch("reverse");
    let (target, staged, backup) = (dir.join("Airis.exe"), dir.join("Airis.new.exe"), dir.join("Airis.old.exe"));
    fs::write(&target, b"old").unwrap();
    fs::write(&staged, b"new").unwrap();
    swap(&target, &staged, &backup).unwrap();
    reverse(&target, &staged, &backup).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"old");
    assert_eq!(fs::read(&staged).unwrap(), b"new", "새 파일은 다음 시도를 위해 남긴다");
    assert!(!backup.exists());
}

#[test]
fn swap_works_for_directories_too() {
    let dir = scratch("swap-dir");
    let (app, staged, backup) = (dir.join("Airis.app"), dir.join(".new.app"), dir.join(".old.app"));
    fs::create_dir_all(app.join("Contents")).unwrap();
    fs::write(app.join("Contents/v"), b"1").unwrap();
    fs::create_dir_all(staged.join("Contents")).unwrap();
    fs::write(staged.join("Contents/v"), b"2").unwrap();
    swap(&app, &staged, &backup).unwrap();
    assert_eq!(fs::read(app.join("Contents/v")).unwrap(), b"2");
    assert_eq!(fs::read(backup.join("Contents/v")).unwrap(), b"1");
}
