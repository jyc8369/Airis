//! 볼트 문서 제공. 약속은 `API.md`의 "문서" 절에 있다.
//!
//! 볼트는 읽기만 한다. 목록과 내용은 요청마다 디스크에서 읽는다(캐시 없음). 경로는 `/`로 나눈 조각마다
//! 검사한다. 빈 조각, `.`, `..`, `.`으로 시작하는 조각, 심볼릭 링크는 받지 않는다.

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use ring::digest::{Context, SHA256};
use serde::Serialize;

/// 목록에 들어가는 확장자(소문자로 비교한다).
const EXTENSIONS: [&str; 6] = ["md", "png", "jpg", "jpeg", "gif", "webp"];
/// 볼트 루트에 있는 그래프 설정 파일. 루트에 있을 때만 들어간다.
pub const GRAPH_FILE: &str = "airis-graph.json";

/// 목록의 파일 하나.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub path: String,
    pub hash: String,
    pub size: u64,
    pub modified: u64,
}

/// 목록 전체. `revision`은 `files`를 `path`, `\n`, `hash`, `\n` 순으로 이은 것의 sha256 hex다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Manifest {
    pub revision: String,
    pub files: Vec<Entry>,
}

/// 목록에 들어갈 수 있는 상대 경로인가. 조각 검사는 끝난 뒤에 부른다.
pub fn wanted(rel: &str) -> bool {
    if rel == GRAPH_FILE {
        return true;
    }
    match rel.rsplit_once('.') {
        Some((stem, ext)) => {
            !stem.is_empty() && EXTENSIONS.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed))
        }
        None => false,
    }
}

/// 볼트의 목록. 폴더가 없으면 빈 목록이다.
pub fn manifest(vault: &Path) -> io::Result<Manifest> {
    if !vault.metadata().is_ok_and(|m| m.is_dir()) {
        return Ok(Manifest { revision: digest_hex(&[]), files: Vec::new() });
    }
    let mut paths = Vec::new();
    walk(vault, "", &mut paths)?;
    paths.sort();
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        let file = open_nofollow(&vault.join(&path))?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            continue;
        }
        let hash = hash_file(file)?;
        let modified = u64::try_from(meta.mtime()).unwrap_or(0);
        files.push(Entry { path, hash, size: meta.len(), modified });
    }
    let mut context = Context::new(&SHA256);
    for entry in &files {
        context.update(entry.path.as_bytes());
        context.update(b"\n");
        context.update(entry.hash.as_bytes());
        context.update(b"\n");
    }
    let revision = hex(context.finish().as_ref());
    Ok(Manifest { revision, files })
}

/// 심볼릭 링크와 숨김 항목을 건너뛰며 목록에 들어갈 파일을 모은다.
fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        // `DirEntry::file_type`은 링크를 따라가지 않는다.
        let kind = entry.file_type()?;
        let child = if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") };
        if kind.is_dir() {
            walk(&entry.path(), &child, out)?;
        } else if kind.is_file() && wanted(&child) {
            out.push(child);
        }
    }
    Ok(())
}

/// 요청 경로로 파일 내용과 종류를 읽는다. 받을 수 없는 경로나 없는 파일은 `None`.
pub fn read(vault: &Path, raw: &str) -> io::Result<Option<(Vec<u8>, &'static str)>> {
    let Some(parts) = parts(raw) else {
        return Ok(None);
    };
    let rel = parts.join("/");
    if !wanted(&rel) {
        return Ok(None);
    }
    let mut path = vault.to_path_buf();
    let (last, folders) = parts.split_last().expect("조각은 하나 이상이다");
    for folder in folders {
        path.push(folder);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok(None),
            Err(e) if missing(&e) => return Ok(None),
            Err(e) => return Err(e),
        }
    }
    path.push(last);
    let file = match open_nofollow(&path) {
        Ok(file) => file,
        Err(e) if missing(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    if !file.metadata()?.is_file() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    let mut file = file;
    file.read_to_end(&mut bytes)?;
    Ok(Some((bytes, content_type(&rel))))
}

/// 요청 경로를 조각으로 나눈다. 받을 수 없는 조각이 하나라도 있으면 `None`.
fn parts(raw: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = raw.split('/').collect();
    let ok = parts
        .iter()
        .all(|p| !p.is_empty() && *p != "." && *p != ".." && !p.starts_with('.') && !p.contains('\0'));
    ok.then_some(parts)
}

/// 링크를 따라가지 않고 연다. 마지막 조각이 링크이면 `ELOOP`이 된다.
fn open_nofollow(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

/// 없는 것으로 볼 오류인가(없음, 링크, 폴더가 아님).
fn missing(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
}

fn content_type(rel: &str) -> &'static str {
    let ext = rel.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "md" => "text/markdown; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "json" => "application/json",
        _ => "application/octet-stream",
    }
}

fn hash_file(mut file: fs::File) -> io::Result<String> {
    let mut context = Context::new(&SHA256);
    let mut chunk = vec![0; 64 * 1024];
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        context.update(&chunk[..n]);
    }
    Ok(hex(context.finish().as_ref()))
}

fn digest_hex(bytes: &[u8]) -> String {
    let mut context = Context::new(&SHA256);
    context.update(bytes);
    hex(context.finish().as_ref())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wanted_takes_only_the_listed_kinds() {
        for ok in ["a.md", "00 Home/Airis.md", "x/y.PNG", "p.jpeg", "airis-graph.json"] {
            assert!(wanted(ok), "{ok}");
        }
        for bad in ["a.txt", "a.json", "sub/airis-graph.json.bak", ".md", "noext", "a.mp4"] {
            assert!(!wanted(bad), "{bad}");
        }
    }

    #[test]
    fn parts_reject_unsafe_components() {
        assert!(parts("00 Home/한글.md").is_some());
        for bad in ["", "/etc/passwd", "a//b.md", "a/", "../x.md", "a/../b.md", "./a.md", ".obsidian/x.json", "a/.b.md", "a\0b"] {
            assert!(parts(bad).is_none(), "{bad:?}");
        }
    }
}
