//! Attachment storage. Each upload is one folder at `<state folder>/attachments/<id>/`.
//!
//! - `<id>` is 32 hex characters (16 random bytes). Only this id goes into the path, so the name the user gave
//!   never becomes part of a path.
//! - The original name (UTF-8) goes in `name`, and the content goes in `data`. Only the short alphanumeric extension at the end of the name is kept, as `data.<extension>`.
//!   The CLI detects images and PDFs by extension, so only that is kept.
//! - Folder and file permissions are 0700 and 0600.

use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The number of files that can be attached to one message.
pub const MAX_FILES: usize = 10;
/// The maximum size of one file (20MB).
pub const MAX_BYTES: usize = 20 * 1024 * 1024;
/// The maximum number of characters in a name.
const MAX_NAME: usize = 200;
/// The maximum number of characters in an extension.
const MAX_EXT: usize = 8;

/// Attachment info carried in the conversation history and responses. Downloaded by `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Attached {
    pub id: String,
    pub name: String,
    pub size: u64,
}

/// One stored file and its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    pub file: Attached,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// Relative paths are converted to absolute paths, so the CLI gets the right file no matter which folder it reads from. The folder is created on first save.
    pub fn open(dir: PathBuf) -> io::Result<Store> {
        Ok(Store { dir: std::path::absolute(&dir)? })
    }

    /// Saves a new file. The caller does the size check.
    pub fn put(&self, name: &str, data: &[u8]) -> io::Result<Attached> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.dir)?;
        let id = random_id()?;
        let folder = self.dir.join(&id);
        fs::DirBuilder::new().mode(0o700).create(&folder)?;
        let name = clean_name(name);
        let result = write(&folder, &name, data);
        if result.is_err() {
            let _ = fs::remove_dir_all(&folder);
        }
        result?;
        Ok(Attached { id, name, size: data.len() as u64 })
    }

    /// Finds a file by id. `None` if the id is not in id form or does not exist.
    pub fn get(&self, id: &str) -> Option<Stored> {
        if !valid_id(id) {
            return None;
        }
        let folder = self.dir.join(id);
        let name = fs::read_to_string(folder.join("name")).ok()?;
        let path = fs::read_dir(&folder)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n == "data" || n.starts_with("data.")))?;
        let size = fs::metadata(&path).ok()?.len();
        Some(Stored { file: Attached { id: id.into(), name, size }, path })
    }

    /// Reads a file's content by id. `None` otherwise.
    pub fn read(&self, id: &str) -> io::Result<Option<(Attached, Vec<u8>)>> {
        let Some(stored) = self.get(id) else {
            return Ok(None);
        };
        let mut bytes = Vec::with_capacity(stored.file.size as usize);
        fs::File::open(&stored.path)?.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
        Ok(Some((stored.file, bytes)))
    }
}

fn write(folder: &Path, name: &str, data: &[u8]) -> io::Result<()> {
    let mut label = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(folder.join("name"))?;
    label.write_all(name.as_bytes())?;
    let file = match extension(name) {
        Some(ext) => format!("data.{ext}"),
        None => "data".into(),
    };
    let mut out = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(folder.join(file))?;
    out.write_all(data)?;
    out.sync_all()
}

/// Removes control characters and truncates to length. An empty name becomes `file`.
pub fn clean_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() { "file".into() } else { cleaned.into() }
}

/// Keeps only a short alphanumeric extension from the end of the name (lowercased).
fn extension(name: &str) -> Option<String> {
    let (stem, ext) = name.rsplit_once('.')?;
    let ext = ext.to_ascii_lowercase();
    let ok = !stem.is_empty() && !ext.is_empty() && ext.len() <= MAX_EXT && ext.bytes().all(|b| b.is_ascii_alphanumeric());
    ok.then_some(ext)
}

/// Is it in id form: 32 lowercase hex characters.
pub fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn random_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The attachment list passed to the CLI. Writes each file's path so the CLI's read tool can open it.
pub fn note(files: &[Stored]) -> String {
    let mut out = String::from("[첨부 파일] 아래 경로의 파일을 읽을 수 있습니다.");
    for file in files {
        out.push_str(&format!("\n- {} ({} bytes): {}", file.file.name, file.file.size, file.path.display()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("airis-att-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn names_and_extensions_never_become_paths() {
        assert_eq!(extension("../../etc/passwd"), None);
        assert_eq!(extension("a.PDF"), Some("pdf".into()));
        assert_eq!(extension("회의록.pdf"), Some("pdf".into()));
        assert_eq!(extension(".hidden"), None);
        assert_eq!(extension("x.tar/gz"), None);
        assert_eq!(extension("x.abcdefghijk"), None);
        assert_eq!(clean_name("  \u{7}../a\nb  "), "../ab");
        assert_eq!(clean_name("   "), "file");
        assert_eq!(clean_name(&"가".repeat(500)).chars().count(), MAX_NAME);
    }

    #[test]
    fn ids_are_checked_before_touching_disk() {
        assert!(valid_id(&"0".repeat(32)));
        assert!(!valid_id(&"0".repeat(31)));
        assert!(!valid_id(&"A".repeat(32)));
        assert!(!valid_id("../../../../etc/passwd/////////////"));
        assert!(!valid_id(&format!("{}/", "0".repeat(31))));
    }

    #[test]
    fn put_then_get_keeps_name_size_and_extension() {
        let store = Store::open(scratch("put")).unwrap();
        let saved = store.put("../../보고서.PDF", b"%PDF-1.4 test").unwrap();
        assert_eq!(saved.name, "../../보고서.PDF");
        assert_eq!(saved.size, 13);
        assert_eq!(saved.id.len(), 32);
        let stored = store.get(&saved.id).unwrap();
        assert_eq!(stored.file, saved);
        assert!(stored.path.starts_with(store.dir.join(&saved.id)));
        assert_eq!(stored.path.file_name().unwrap(), "data.pdf");
        let (file, bytes) = store.read(&saved.id).unwrap().unwrap();
        assert_eq!((file, bytes.as_slice()), (saved, &b"%PDF-1.4 test"[..]));
        assert!(store.get(&"f".repeat(32)).is_none());
        assert!(store.get("../x").is_none());
    }

    #[test]
    fn files_without_extension_are_plain_data() {
        let store = Store::open(scratch("plain")).unwrap();
        let saved = store.put("memo", b"x").unwrap();
        assert_eq!(store.get(&saved.id).unwrap().path.file_name().unwrap(), "data");
    }

    #[test]
    fn note_lists_paths_for_the_cli() {
        let stored = Stored {
            file: Attached { id: "a".repeat(32), name: "x.txt".into(), size: 3 },
            path: PathBuf::from("/s/attachments/a/data.txt"),
        };
        assert_eq!(
            note(&[stored]),
            "[첨부 파일] 아래 경로의 파일을 읽을 수 있습니다.\n- x.txt (3 bytes): /s/attachments/a/data.txt"
        );
    }
}
