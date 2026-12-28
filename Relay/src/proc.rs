//! CLI 프로세스의 환경과 정리. CLI는 명령을 새 프로세스 그룹에서 돌리므로 그룹, 부모 관계,
//! 환경에 심은 표시를 모두 본다.
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::process::Command;

pub const MARKER_VAR: &str = "AIRIS_RUN_ID";
const KILL_GRACE: Duration = Duration::from_secs(3);

/// `$HOME`. 없으면 `/root`.
pub fn home() -> PathBuf {
    std::env::var_os("HOME").filter(|v| !v.is_empty()).map_or_else(|| "/root".into(), PathBuf::from)
}

/// 어댑터마다 다른 표시.
pub fn new_marker() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{nanos}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))
}

/// 부모 환경을 지우고 필요한 것만 넘기며, 새 프로세스 그룹에서 돌게 한다.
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

/// 살아 있는 프로세스의 (부모, 그룹).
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

/// 이 어댑터에 속한 살아 있는 프로세스.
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

/// `group`(CLI의 pid)과 딸린 것을 TERM, 그래도 남으면 KILL로 끈다.
/// 부모가 먼저 죽어 관계가 끊긴 것을 놓치지 않게 한 번 본 것은 기억한다.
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
                    // SAFETY: 신호를 보낼 뿐이며 pid는 방금 /proc에서 확인한 것이다.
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

/// 버려질 때 프로세스와 딸린 것을 바로 KILL한다. 시작하던 future가 취소되거나 런타임이 꺼져도
/// 남지 않게 한다. `Child`보다 먼저 버려지게 두고, `kill_all`을 마쳤으면 `disarm`한다.
pub struct Reaper {
    pub group: i32,
    pub marker: String,
    armed: bool,
}

impl Reaper {
    pub fn new(group: i32, marker: &str) -> Self {
        Reaper { group, marker: marker.to_string(), armed: true }
    }

    /// pid가 다시 쓰일 수 있으므로 정리를 마치면 끈다.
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
        // 죽이는 사이에 새로 생긴 것까지 본다.
        for _ in 0..3 {
            let found: Vec<i32> =
                members(self.group, &self.marker).into_iter().filter(|p| seen.insert(*p)).collect();
            if found.is_empty() {
                break;
            }
            for pid in found {
                // SAFETY: 신호를 보낼 뿐이며 pid는 방금 /proc에서 확인한 것이다.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}
