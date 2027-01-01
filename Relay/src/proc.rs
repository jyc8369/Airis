//! The environment and cleanup of CLI processes. A CLI runs commands in new process groups, so it checks the group, the parent relationship,
//! and the markers planted in the environment.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::process::Command;

pub const MARKER_VAR: &str = "AIRIS_RUN_ID";
const KILL_GRACE: Duration = Duration::from_secs(3);

/// `$HOME`. `/root` if it is not set.
pub fn home() -> PathBuf {
    std::env::var_os("HOME").filter(|v| !v.is_empty()).map_or_else(|| "/root".into(), PathBuf::from)
}

/// A marker that differs for each adapter.
pub fn new_marker() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{nanos}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// Clears the parent environment, passes only what is needed, and runs in a new process group.
pub fn prepare(cmd: &mut Command, marker: &str) {
    let mut path = std::env::var("PATH")
        .unwrap_or_else(|_| "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin".into());
    let home = home();
    let local = home.join(".local/bin").to_string_lossy().into_owned();
    if !path.split(':').any(|p| p == local) {
        path = format!("{local}:{path}");
    }
    cmd.env_clear()
        .env("HOME", home)
        .env("PATH", path)
        .env("LANG", std::env::var("LANG").unwrap_or_else(|_| "C.UTF-8".into()))
        .env(MARKER_VAR, marker)
        .process_group(0)
        .kill_on_drop(true);
}

/// The (parent, group) of a live process.
fn processes() -> HashMap<i32, (i32, i32)> {
    let mut found = HashMap::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        let Some((_, rest)) = stat.rsplit_once(')') else {
            continue;
        };
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if fields.len() < 3 || fields[0] == "Z" || fields[0] == "X" {
            continue;
        }
        if let (Ok(parent), Ok(group)) = (fields[1].parse(), fields[2].parse()) {
            found.insert(pid, (parent, group));
        }
    }
    found
}

/// The live processes that belong to this adapter.
pub fn members(group: i32, marker: &str) -> Vec<i32> {
    let all = processes();
    let tag = format!("{MARKER_VAR}={marker}").into_bytes();
    let mut found: HashSet<i32> = all
        .iter()
        .filter(|(pid, (_, g))| {
            *g == group
                || std::fs::read(format!("/proc/{pid}/environ"))
                    .is_ok_and(|env| env.split(|b| *b == 0).any(|v| v == tag))
        })
        .map(|(pid, _)| *pid)
        .collect();
    loop {
        let more: Vec<i32> = all
            .iter()
            .filter(|(pid, (parent, _))| found.contains(parent) && !found.contains(pid))
            .map(|(pid, _)| *pid)
            .collect();
        if more.is_empty() {
            break;
        }
        found.extend(more);
    }
    found.remove(&(std::process::id() as i32));
    found.into_iter().collect()
}

/// Stops `group` (the CLI's pid) and its children with TERM, and with KILL if any remain.
/// Remembers the ones seen once, so that processes whose parent died first and lost the relationship are not missed.
pub async fn kill_all(group: i32, marker: &str) {
    let mut seen: HashSet<i32> = HashSet::new();
    for (signal, wait) in [(libc::SIGTERM, KILL_GRACE), (libc::SIGKILL, Duration::from_secs(2))] {
        let deadline = tokio::time::Instant::now() + wait;
        let mut sent = HashSet::new();
        loop {
            let alive = processes();
            seen.extend(members(group, marker));
            let targets: Vec<i32> = seen.iter().copied().filter(|p| alive.contains_key(p)).collect();
            if targets.is_empty() {
                return;
            }
            for pid in targets {
                if sent.insert(pid) {
                    // SAFETY: only sends a signal, and the pid was just checked in /proc.
                    unsafe { libc::kill(pid, signal) };
                }
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// When dropped, immediately KILLs the process and its children. So nothing is left behind even if the starting future is cancelled or the runtime shuts down.
/// Must be dropped before `Child`; after `kill_all` has finished, calls `disarm`.
pub struct Reaper {
    pub group: i32,
    pub marker: String,
    armed: bool,
}

impl Reaper {
    pub fn new(group: i32, marker: &str) -> Self {
        Reaper { group, marker: marker.to_string(), armed: true }
    }

    /// A pid can be reused, so it is turned off once cleanup is done.
    pub fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut seen = HashSet::new();
        // Also catches anything that appeared while killing.
        for _ in 0..3 {
            let found: Vec<i32> =
                members(self.group, &self.marker).into_iter().filter(|p| seen.insert(*p)).collect();
            if found.is_empty() {
                break;
            }
            for pid in found {
                // SAFETY: only sends a signal, and the pid was just checked in /proc.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}
