//! Process-level checks for the host binary. These also make `cargo test` build the host binary,
//! which the server's end-to-end tests run as a child process.

use std::path::PathBuf;
use std::process::{Command, Stdio};

fn run_host(config: &PathBuf) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_airis-browser-host"))
        .env("AIRIS_BROWSER_HOST_CONFIG", config)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run host")
}

#[test]
fn exits_with_error_when_config_is_missing() {
    let config = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("no-such-host-config.json");
    let output = run_host(&config);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "stdout carries only protocol frames");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("cannot read"), "{stderr}");
}

#[test]
fn exits_cleanly_when_extension_closes_before_hello() {
    let config = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("host-cli-config.json");
    std::fs::write(&config, r#"{"server":"ws://127.0.0.1:1/host"}"#).expect("write config");
    // stdin is closed, so the extension "closed before hello" and the host exits without connecting.
    let output = run_host(&config);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
}

#[test]
fn old_config_with_extension_dir_still_starts() {
    let config = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("host-cli-old-config.json");
    std::fs::write(&config, r#"{"server":"ws://127.0.0.1:1/host","extension_dir":"C:\\old\\extension"}"#).expect("write config");
    let output = run_host(&config);
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stdout.is_empty());
}
