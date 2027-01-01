//! 자동 업데이트의 판단·검증·교체 순서 (명세: GET /v1/updates). 화면과 운영체제 호출은 src-tauri가 맡는다.
use std::cmp::Ordering;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::contract::compare;

/// 받을 수 있는 가장 큰 파일. 넘으면 받지 않는다.
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// 같은 버전을 이 횟수만큼 시도했으면 더 시도하지 않는다(다시 시작 후에도 도는 일을 막는다).
pub const MAX_TRIES: u32 = 2;

/// 서버가 알리는 플랫폼 하나의 항목.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Entry {
    pub version: String,
    /// 안드로이드 versionCode. 데스크톱에는 없다.
    #[serde(default)]
    pub code: Option<u64>,
    pub size: u64,
    pub sha256: String,
}

/// GET /v1/updates 의 답. 게시되지 않은 플랫폼은 키가 없다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Manifest {
    #[serde(default)]
    pub android: Option<Entry>,
    #[serde(default)]
    pub windows: Option<Entry>,
    #[serde(default)]
    pub macos: Option<Entry>,
}

impl Manifest {
    /// 서버 답(JSON 값)을 읽는다. 모양이 틀리면 None(업데이트 없음으로 본다).
    pub fn from_value(value: &serde_json::Value) -> Option<Manifest> {
        serde_json::from_value(value.clone()).ok()
    }

    pub fn entry(&self, key: &str) -> Option<&Entry> {
        match key {
            "android" => self.android.as_ref(),
            "windows" => self.windows.as_ref(),
            "macos" => self.macos.as_ref(),
            _ => None,
        }
    }
}

/// 데스크톱 판단: A.B.C 비교에서 서버 버전이 지금 버전보다 클 때만 새 버전이다. 낮추지 않는다.
pub fn newer_desktop(current: &str, offered: &str) -> bool {
    compare(offered, current) == Some(Ordering::Greater)
}

/// 안드로이드 판단: 서버 code 가 설치된 versionCode 보다 클 때만.
pub fn newer_code(installed: u64, offered: u64) -> bool {
    offered > installed
}

/// 서버가 낸 항목 가운데 지금 버전보다 새 것만 돌려준다.
pub fn offered<'a>(current: &str, entry: Option<&'a Entry>) -> Option<&'a Entry> {
    entry.filter(|e| newer_desktop(current, &e.version))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// 받은 내용이 항목의 크기와 sha256 과 같아야 쓴다.
pub fn check_bytes(bytes: &[u8], entry: &Entry) -> Result<(), String> {
    if bytes.len() as u64 != entry.size {
        return Err("받은 파일 크기가 서버 정보와 다릅니다.".into());
    }
    if sha256_hex(bytes) != entry.sha256.trim().to_ascii_lowercase() {
        return Err("받은 파일의 검증값이 맞지 않습니다.".into());
    }
    Ok(())
}

/// `codesign -dv --verbose=4` 출력(표준 오류)에서 TeamIdentifier 값을 찾는다.
pub fn team_id(codesign_output: &str) -> Option<String> {
    codesign_output
        .lines()
        .find_map(|line| line.trim().strip_prefix("TeamIdentifier="))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// 새 앱의 Team ID 가 지금 앱과 같을 때만 바꾼다. 둘 다 알 수 있어야 한다.
pub fn same_team(current: Option<&str>, new: Option<&str>) -> bool {
    matches!((current, new), (Some(a), Some(b)) if a == b)
}

/// 같은 버전을 몇 번 시도했는지. 파일로 남겨 다시 시작 뒤에도 이어 센다.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Attempts {
    pub version: String,
    pub tries: u32,
}

impl Attempts {
    pub fn may_try(&self, version: &str) -> bool {
        self.version != version || self.tries < MAX_TRIES
    }

    pub fn record(&mut self, version: &str) {
        if self.version == version {
            self.tries += 1;
        } else {
            self.version = version.to_string();
            self.tries = 1;
        }
    }

    /// 읽을 수 없으면 빈 기록으로 본다.
    pub fn parse(text: &str) -> Attempts {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// 교체: `target` 을 `backup` 으로 옮기고 `staged` 를 `target` 자리에 둔다.
/// 두 번째 단계가 실패하면 `target` 을 제자리로 되돌린다.
pub fn swap(target: &Path, staged: &Path, backup: &Path) -> io::Result<()> {
    std::fs::rename(target, backup)?;
    if let Err(e) = std::fs::rename(staged, target) {
        let _ = std::fs::rename(backup, target);
        return Err(e);
    }
    Ok(())
}

/// 교체 뒤 실행에 실패했을 때 되돌린다: 새 것은 `staged` 로, 옛 것은 `target` 으로.
pub fn reverse(target: &Path, staged: &Path, backup: &Path) -> io::Result<()> {
    std::fs::rename(target, staged)?;
    if let Err(e) = std::fs::rename(backup, target) {
        let _ = std::fs::rename(staged, target);
        return Err(e);
    }
    Ok(())
}
