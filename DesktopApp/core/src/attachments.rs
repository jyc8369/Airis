//! 첨부 파일 규칙: 개수와 크기 한도, 파일 이름 다듬기, 저장과 열기 판단.
//! 파일 내용은 실행하지 않는다. 열기는 아래의 안전한 확장자만 운영체제에 맡긴다.
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// 한 메시지에 붙일 수 있는 파일 수.
pub const MAX_COUNT: usize = 10;
/// 파일 하나의 최대 크기(20MB).
pub const MAX_BYTES: u64 = 20 * 1024 * 1024;

/// 개수가 넘으면 사람에게 보일 말.
pub fn count_problem(count: usize) -> Option<String> {
    (count > MAX_COUNT).then(|| format!("파일은 한 번에 {MAX_COUNT}개까지 붙일 수 있습니다."))
}

/// 크기가 넘으면 사람에게 보일 말.
pub fn size_problem(bytes: u64) -> Option<String> {
    (bytes > MAX_BYTES).then(|| "파일 하나는 20MB까지만 보낼 수 있습니다.".to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Pdf,
    Other,
}

pub fn kind(name: &str) -> Kind {
    match extension(name).as_deref() {
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "heif") => Kind::Image,
        Some("pdf") => Kind::Pdf,
        _ => Kind::Other,
    }
}

/// 소문자 확장자. 없으면 None.
pub fn extension(name: &str) -> Option<String> {
    let base = basename(name);
    let (stem, ext) = base.rsplit_once('.')?;
    if stem.is_empty() || ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

/// 이 확장자의 파일만 운영체제 기본 앱으로 연다. 실행 파일, 스크립트, 웹 문서는 여기에 없다.
pub fn is_openable(name: &str) -> bool {
    matches!(
        extension(name).as_deref(),
        Some("pdf" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "txt" | "md" | "csv" | "json" | "log")
    )
}

/// 경로 구분자 뒤의 이름만 남긴다.
fn basename(name: &str) -> &str {
    name.rsplit(['/', '\\']).next().unwrap_or("")
}

const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1",
    "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// 저장할 때 쓰는 이름. 경로를 떼고, 제어 문자와 Windows에서 막힌 글자를 지우고,
/// 예약 이름과 끝의 점·공백을 고치고, 길이를 줄인다. 아무것도 남지 않으면 "파일".
pub fn sanitize_name(name: &str) -> String {
    let cleaned: String = basename(name)
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\'))
        .collect();
    let mut text = cleaned.trim().trim_start_matches('.').trim_end_matches(['.', ' ']).to_string();
    // 확장자를 남기고 줄인다. 확장자는 최대 16글자.
    let (stem, ext) = match text.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() && e.chars().count() <= 16 => (s.to_string(), Some(e.to_string())),
        _ => (text.clone(), None),
    };
    let mut stem: String = stem.chars().take(100).collect();
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem.split('.').next().unwrap_or(""))) {
        stem.insert(0, '_');
    }
    text = match ext {
        Some(e) => format!("{stem}.{e}"),
        None => stem,
    };
    if text.trim().is_empty() { "파일".to_string() } else { text }
}

/// 서버의 `name` 질의값용 퍼센트 인코딩. 영숫자와 `-._~`만 그대로 둔다.
pub fn query_name(name: &str) -> String {
    let mut out = String::new();
    for byte in name.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(*byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 헤더로 받은 퍼센트 인코딩 이름을 되돌린다. 잘못된 인코딩이면 None.
pub fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `dir` 안에 같은 이름이 없는 경로를 고른다. `보고서.pdf`가 있으면 `보고서 (2).pdf`.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..10_000)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// 새 파일로만 쓴다. 이미 있으면 실패한다(덮어쓰지 않는다).
pub fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file: File = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits() {
        assert!(count_problem(10).is_none());
        assert!(count_problem(11).is_some());
        assert!(size_problem(MAX_BYTES).is_none());
        assert!(size_problem(MAX_BYTES + 1).is_some());
    }

    #[test]
    fn kinds_and_openable() {
        assert_eq!(kind("a.PNG"), Kind::Image);
        assert_eq!(kind("회의록.pdf"), Kind::Pdf);
        assert_eq!(kind("run.sh"), Kind::Other);
        assert!(is_openable("a.pdf"));
        for bad in ["a.exe", "a.html", "a.svg", "a.sh", "a.app", "a.js", "a", ".pdf"] {
            assert!(!is_openable(bad), "{bad}");
        }
    }

    #[test]
    fn names_are_sanitised() {
        assert_eq!(sanitize_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_name("C:\\Users\\a\\메모.txt"), "메모.txt");
        assert_eq!(sanitize_name("a<b>:c|d?.pdf"), "abcd.pdf");
        assert_eq!(sanitize_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_name("trail. "), "trail");
        assert_eq!(sanitize_name(".."), "파일");
        assert_eq!(sanitize_name("\u{0007}\u{0000}"), "파일");
        let long = format!("{}.pdf", "가".repeat(300));
        assert_eq!(sanitize_name(&long).chars().count(), 104);
    }

    #[test]
    fn query_is_encoded() {
        assert_eq!(query_name("a b.txt"), "a%20b.txt");
        assert_eq!(query_name("회.pdf"), "%ED%9A%8C.pdf");
    }

    #[test]
    fn decodes_header_names() {
        assert_eq!(percent_decode("a%20b.txt").as_deref(), Some("a b.txt"));
        assert_eq!(percent_decode("%ED%9A%8C.pdf").as_deref(), Some("회.pdf"));
        assert_eq!(percent_decode("%G1"), None);
        assert_eq!(percent_decode("%"), None);
    }

    #[test]
    fn unique_and_no_overwrite() {
        let dir = std::env::temp_dir().join(format!("airis-att-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = unique_path(&dir, "a.txt");
        write_new(&first, b"1").unwrap();
        assert!(write_new(&first, b"2").is_err());
        let second = unique_path(&dir, "a.txt");
        assert_eq!(second.file_name().unwrap(), "a (2).txt");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
