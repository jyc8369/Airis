//! Serves vault documents. The contract is in the "Documents" section of `API.md`.
//!
//! The vault is read-only. The list and contents are read from disk on every request (no cache). Each segment of a path split by `/` is
//! checked. Empty segments, `.`, `..`, segments starting with `.`, and symbolic links are not accepted.

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use ring::digest::{Context, SHA256};
use serde::Serialize;

/// Extensions included in the list (compared in lowercase).
const EXTENSIONS: [&str; 6] = ["md", "png", "jpg", "jpeg", "gif", "webp"];
/// The graph config file at the vault root. Included only when it is in the root.
pub const GRAPH_FILE: &str = "airis-graph.json";

/// One file in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub path: String,
    pub hash: String,
    pub size: u64,
    pub modified: u64,
}

/// The whole list. `revision` is the sha256 hex of `files` joined as `path`, `\n`, `hash`, `\n`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Manifest {
    pub revision: String,
    pub files: Vec<Entry>,
}

/// Is this a relative path that may appear in the list? The segment checks are run after this.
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

/// The vault's list. An empty list if the folder does not exist.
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

/// Collects the files to include in the list, skipping symbolic links and hidden entries.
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
        // `DirEntry::file_type` does not follow links.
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

/// Reads a file's content and kind from the requested path. `None` for a path that cannot be accepted or a missing file.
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

/// Splits the requested path into segments. `None` if any segment cannot be accepted.
fn parts(raw: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = raw.split('/').collect();
    let ok = parts
        .iter()
        .all(|p| !p.is_empty() && *p != "." && *p != ".." && !p.starts_with('.') && !p.contains('\0'));
    ok.then_some(parts)
}

/// Opens without following links. If the last segment is a link, it becomes `ELOOP`.
fn open_nofollow(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

/// Is this an error that should be treated as missing (not found, a link, or not a folder)?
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
