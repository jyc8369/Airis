//! Pure logic for docs (a read-only view of the vault): path rules, storage, sync plan, folders, frontmatter, body chunks, graph.
//! Does not rely on the network or the screen. The contract is the "Documents" section of Relay/API.md.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::md;

pub const GRAPH_FILE: &str = "airis-graph.json";
pub const GRAPH_GRAY: &str = "#8E8E93";
pub const DEFAULT_NODE_SIZE: u32 = 15;
pub const ROOT_NOTE: &str = "Airis";
const DOC_EXTENSIONS: [&str; 6] = ["md", "png", "jpg", "jpeg", "gif", "webp"];
const RING: f64 = 95.0;
/// Wikilink targets are stored by putting this prefix in front of the link address.
pub const WIKI_PREFIX: &str = "wiki:";

/// One item in the server list. `files` and the saved-copy list have the same shape.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Entry {
    pub path: String,
    pub hash: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub modified: i64,
}

/// Reply of `GET /v1/docs`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Manifest {
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub files: Vec<Entry>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

// ---- Paths ----

/// Whether this is a relative path allowed in the list. Same rule as the server; used to filter the received list.
pub fn is_safe(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains(['\\', '\0', ':']) {
        return false;
    }
    if path == GRAPH_FILE {
        return true;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.starts_with('.')) {
        return false;
    }
    let name = parts[parts.len() - 1];
    match name.rfind('.') {
        Some(dot) if dot > 0 => DOC_EXTENSIONS.contains(&name[dot + 1..].to_ascii_lowercase().as_str()),
        _ => false,
    }
}

pub fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Name without the extension. `folder/note.md` -> `note`.
pub fn stem(path: &str) -> &str {
    let n = name(path);
    match n.rfind('.') {
        Some(dot) if dot > 0 => &n[..dot],
        _ => n,
    }
}

pub fn folders(path: &str) -> Vec<&str> {
    let parts: Vec<&str> = path.split('/').collect();
    parts[..parts.len().saturating_sub(1)].to_vec()
}

pub fn is_note(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(".md")
}

pub fn is_image(path: &str) -> bool {
    !is_note(path) && path != GRAPH_FILE && is_safe(path)
}

/// Content-Type that matches the image kind.
pub fn mime_of(path: &str) -> &'static str {
    match name(path).rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    }
}

// ---- Storage ----

/// Saved-copy list. Kept as `.manifest.json` in the same folder as the files (it starts with a dot so it cannot collide with vault paths).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub synced_at: i64,
    pub revision: String,
    pub files: Vec<Entry>,
}

const STATE_NAME: &str = ".manifest.json";
const STAGING: &str = ".staging";

/// App-only storage. Files are written under a temporary name and then renamed. Only paths that pass `is_safe` are accepted.
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Store { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn resolve(&self, rel: &str) -> io::Result<PathBuf> {
        if !is_safe(rel) {
            return Err(io::Error::new(ErrorKind::InvalidInput, "The doc path is not valid."));
        }
        Ok(rel.split('/').fold(self.root.clone(), |p, part| p.join(part)))
    }

    pub fn read(&self, rel: &str) -> io::Result<Vec<u8>> {
        fs::read(self.resolve(rel)?)
    }

    pub fn has(&self, rel: &str) -> bool {
        self.resolve(rel).map(|p| p.is_file()).unwrap_or(false)
    }

    /// Puts received content in a temporary place. After everything is received, it is moved over with `commit`.
    pub fn stage(&self, index: usize, bytes: &[u8]) -> io::Result<PathBuf> {
        let dir = self.root.join(STAGING);
        fs::create_dir_all(&dir)?;
        let path = dir.join(index.to_string());
        fs::write(&path, bytes)?;
        Ok(path)
    }

    /// Moves the temporary file to `rel`. Since this is a rename, a reader sees either the old content or the new content.
    pub fn commit(&self, staged: &Path, rel: &str) -> io::Result<()> {
        let target = self.resolve(rel)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(staged, target)
    }

    /// Deletes a file. Folders left empty are deleted up to the storage root.
    pub fn delete(&self, rel: &str) -> io::Result<()> {
        let target = self.resolve(rel)?;
        match fs::remove_file(&target) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let mut dir = target.parent().map(Path::to_path_buf);
        while let Some(d) = dir {
            if d == self.root || !d.starts_with(&self.root) {
                break;
            }
            if fs::read_dir(&d).map(|mut it| it.next().is_some()).unwrap_or(true) {
                break;
            }
            let _ = fs::remove_dir(&d);
            dir = d.parent().map(Path::to_path_buf);
        }
        Ok(())
    }

    pub fn remove_staging(&self) {
        let _ = fs::remove_dir_all(self.root.join(STAGING));
    }

    pub fn load_state(&self) -> Option<State> {
        let text = fs::read_to_string(self.root.join(STATE_NAME)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save_state(&self, state: &State) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let temp = self.root.join(format!("{STATE_NAME}.part"));
        let text = serde_json::to_string(state).map_err(|e| io::Error::new(ErrorKind::Other, e))?;
        fs::write(&temp, text)?;
        fs::rename(temp, self.root.join(STATE_NAME))
    }
}

// ---- Sync plan ----

/// What to do, decided from the list difference: paths to download, the number to keep as they are, and paths to delete.
#[derive(Debug, Default, PartialEq)]
pub struct SyncPlan {
    /// Only safe paths, in path order, without duplicates.
    pub safe: Vec<Entry>,
    pub fetch: Vec<Entry>,
    pub unchanged: usize,
    pub remove: Vec<String>,
    pub skipped: usize,
}

impl SyncPlan {
    /// Whether the saved copy changes: a file is downloaded or deleted. Files that are kept as they are do not count.
    pub fn changed(&self) -> bool {
        !self.fetch.is_empty() || !self.remove.is_empty()
    }
}

/// Matches the old saved copy with the server list. If the hash is the same and the file exists, it is not downloaded.
pub fn plan_sync(previous: &[Entry], remote: &[Entry], present: impl Fn(&str) -> bool) -> SyncPlan {
    let mut seen = HashSet::new();
    let mut safe: Vec<Entry> = remote
        .iter()
        .filter(|e| is_safe(&e.path) && seen.insert(e.path.clone()))
        .cloned()
        .collect();
    safe.sort_by(|a, b| a.path.cmp(&b.path));
    let skipped = remote.len() - safe.len();
    let known: HashMap<&str, &str> = previous.iter().map(|e| (e.path.as_str(), e.hash.as_str())).collect();
    let mut fetch = Vec::new();
    let mut unchanged = 0;
    for e in &safe {
        if known.get(e.path.as_str()) == Some(&e.hash.as_str()) && present(&e.path) {
            unchanged += 1;
        } else {
            fetch.push(e.clone());
        }
    }
    let keep: HashSet<&str> = safe.iter().map(|e| e.path.as_str()).collect();
    let mut remove: Vec<String> = previous
        .iter()
        .map(|e| e.path.clone())
        .filter(|p| !keep.contains(p.as_str()))
        .collect();
    remove.sort();
    remove.dedup();
    SyncPlan { safe, fetch, unchanged, remove, skipped }
}

// ---- Folders and home screen ----

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FolderItem {
    pub path: String,
    pub name: String,
    /// Number of notes in the whole subtree.
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Listing {
    pub path: String,
    pub folders: Vec<FolderItem>,
    pub notes: Vec<Entry>,
}

/// Direct subfolders and direct notes of one folder. If `folder` is an empty string, it is the vault root.
pub fn list_folder(entries: &[Entry], folder: &str) -> Listing {
    let prefix = if folder.is_empty() { String::new() } else { format!("{folder}/") };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut notes = Vec::new();
    for e in entries {
        if !is_note(&e.path) || !e.path.starts_with(&prefix) {
            continue;
        }
        let rest = &e.path[prefix.len()..];
        match rest.find('/') {
            None => notes.push(e.clone()),
            Some(slash) => {
                *counts.entry(format!("{prefix}{}", &rest[..slash])).or_insert(0) += 1;
            }
        }
    }
    let mut folders: Vec<FolderItem> = counts
        .into_iter()
        .map(|(path, count)| FolderItem { name: name(&path).to_string(), path, count })
        .collect();
    folders.sort_by(|a, b| a.name.cmp(&b.name));
    notes.sort_by(|a, b| a.path.cmp(&b.path));
    Listing { path: folder.to_string(), folders, notes }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Shortcuts {
    pub in_progress: Vec<Entry>,
    pub plans: Vec<Entry>,
    pub hold: Option<Entry>,
}

/// Home screen shortcuts: notes in the "진행 중" (in progress) folder, notes in the "계획" (plan) or "40 Roadmap" folder, and `00 Home/보류.md` (on hold).
pub fn shortcuts(entries: &[Entry]) -> Shortcuts {
    let mut notes: Vec<Entry> = entries.iter().filter(|e| is_note(&e.path)).cloned().collect();
    notes.sort_by(|a, b| a.path.cmp(&b.path));
    Shortcuts {
        in_progress: notes.iter().filter(|e| folders(&e.path).contains(&"진행 중")).cloned().collect(),
        plans: notes
            .iter()
            .filter(|e| folders(&e.path).iter().any(|f| *f == "계획" || *f == "40 Roadmap"))
            .cloned()
            .collect(),
        hold: entries.iter().find(|e| e.path == "00 Home/보류.md").cloned(),
    }
}

/// Finds a note by wikilink target name. If several have the same name, the one earlier in path order wins; if none match exactly, case is ignored.
pub fn find_note<'a>(target: &str, entries: &'a [Entry]) -> Option<&'a Entry> {
    let base = note_base(target);
    let mut notes: Vec<&Entry> = entries.iter().filter(|e| is_note(&e.path)).collect();
    notes.sort_by(|a, b| a.path.cmp(&b.path));
    notes
        .iter()
        .find(|e| stem(&e.path) == base)
        .or_else(|| notes.iter().find(|e| stem(&e.path).eq_ignore_ascii_case(&base)))
        .copied()
}

/// Finds an image file by its name (paths may be mixed).
pub fn find_image<'a>(name_or_path: &str, entries: &'a [Entry]) -> Option<&'a Entry> {
    let base = name_or_path.trim().rsplit('/').next().unwrap_or("").trim();
    let mut images: Vec<&Entry> = entries.iter().filter(|e| is_image(&e.path)).collect();
    images.sort_by(|a, b| a.path.cmp(&b.path));
    images
        .iter()
        .find(|e| name(&e.path) == base)
        .or_else(|| images.iter().find(|e| name(&e.path).eq_ignore_ascii_case(base)))
        .copied()
}

fn note_base(target: &str) -> String {
    let t = target.trim().rsplit('/').next().unwrap_or("").trim();
    if t.to_ascii_lowercase().ends_with(".md") {
        t[..t.len() - 3].to_string()
    } else {
        t.to_string()
    }
}

// ---- Frontmatter and body ----

/// Strips the `---` frontmatter at the top. Only `key: value` lines are read. If there is no frontmatter or it is not closed, the body stays as it is.
pub fn split_frontmatter(text: &str) -> (BTreeMap<String, String>, String) {
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.first() != Some(&"---") {
        return (BTreeMap::new(), text);
    }
    let Some(end) = (1..lines.len()).find(|&i| lines[i] == "---") else {
        return (BTreeMap::new(), text);
    };
    let mut meta = BTreeMap::new();
    for line in &lines[1..end] {
        if let Some(colon) = line.find(':').filter(|&c| c > 0) {
            let key = line[..colon].trim().to_string();
            let value = line[colon + 1..].trim().trim_matches('"').trim_matches('\'').to_string();
            meta.insert(key, value);
        }
    }
    (meta, lines[end + 1..].join("\n"))
}

/// Frontmatter node_size. None if missing or not a number; if a number, it is limited to 1~100.
pub fn node_size_of(meta: &BTreeMap<String, String>) -> Option<u32> {
    meta.get("node_size").and_then(|v| v.parse::<i64>().ok()).map(|n| n.clamp(1, 100) as u32)
}

/// Dot radius = 3 + size * 0.09.
pub fn node_radius(size: u32) -> f64 {
    3.0 + size.clamp(1, 100) as f64 * 0.09
}

/// Returns only the lines outside code blocks (code is ignored when counting wikilinks and image syntax).
fn prose_lines(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for line in body.replace("\r\n", "\n").split('\n') {
        if is_fence(line) {
            in_fence = !in_fence;
        } else if !in_fence {
            out.push(line.to_string());
        }
    }
    out
}

fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// Finds a `[[...]]` chunk. Returns (start, end just after it, inner text). `![[` is handled separately.
fn bracket_spans(line: &str, bang: bool) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = line[from..].find("[[") {
        let start = from + rel;
        let is_embed = start > 0 && line.as_bytes()[start - 1] == b'!';
        let after = start + 2;
        if let Some(close_rel) = line[after..].find("]]") {
            let inner = &line[after..after + close_rel];
            let ok = !inner.is_empty() && !inner.contains(['[', ']']);
            if ok && is_embed == bang {
                let begin = if bang { start - 1 } else { start };
                out.push((begin, after + close_rel + 2, inner.to_string()));
                from = after + close_rel + 2;
                continue;
            }
        }
        from = after;
    }
    out
}

/// Wikilink targets in the body (image embeds and code blocks excluded).
pub fn wiki_targets(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in prose_lines(body) {
        for (_, _, inner) in bracket_spans(&line, false) {
            let target = inner.split('|').next().unwrap_or("").split('#').next().unwrap_or("").trim();
            if !target.is_empty() {
                out.push(target.to_string());
            }
        }
    }
    out
}

/// Body chunk: either a markdown tree or a single image.
#[derive(Debug, Serialize, PartialEq)]
#[serde(tag = "k", rename_all = "lowercase")]
pub enum Block {
    Md { n: Vec<md::Node> },
    Img {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        w: Option<u32>,
    },
}

/// Turns `[[target|label]]` into the markdown link `[label](wiki:target)`. The target is percent-encoded.
fn wiki_to_markdown(line: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (start, end, inner) in bracket_spans(line, false) {
        out.push_str(&line[at..start]);
        let mut parts = inner.splitn(2, '|');
        let target = parts.next().unwrap_or("").split('#').next().unwrap_or("").trim().to_string();
        let label = parts.next().map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&target).to_string();
        out.push_str(&format!("[{}]({}{})", label.replace(['[', ']'], ""), WIKI_PREFIX, encode_target(&target)));
        at = end;
    }
    out.push_str(&line[at..]);
    out
}

fn encode_target(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Splits the body into markdown chunks and image chunks. Markup inside code blocks is left as it is.
pub fn parse_body(body: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut segment = String::new();
    let mut in_fence = false;
    let flush = |segment: &mut String, out: &mut Vec<Block>| {
        if !segment.trim().is_empty() {
            out.push(Block::Md { n: md::parse_docs(segment) });
        }
        segment.clear();
    };
    for line in body.replace("\r\n", "\n").split('\n') {
        if is_fence(line) {
            in_fence = !in_fence;
            segment.push_str(line);
            segment.push('\n');
            continue;
        }
        if in_fence || !line.contains("![[") {
            segment.push_str(&wiki_to_markdown(line));
            segment.push('\n');
            continue;
        }
        // A line with an image: the text before and after the image becomes chunks, and the image is added separately.
        let mut at = 0;
        let mut text = String::new();
        for (start, end, inner) in bracket_spans(line, true) {
            text.push_str(&line[at..start]);
            at = end;
            let mut parts = inner.split('|');
            let name = parts.next().unwrap_or("").split('#').next().unwrap_or("").trim().to_string();
            let w = parts.next().and_then(|v| v.trim().parse::<i64>().ok()).map(|n| n.clamp(20, 2000) as u32);
            if !text.trim().is_empty() {
                segment.push_str(&wiki_to_markdown(&text));
                segment.push('\n');
            }
            text.clear();
            flush(&mut segment, &mut out);
            out.push(Block::Img { name, w });
        }
        text.push_str(&line[at..]);
        if !text.trim().is_empty() {
            segment.push_str(&wiki_to_markdown(&text));
            segment.push('\n');
        }
    }
    flush(&mut segment, &mut out);
    out
}

// ---- Graph settings and style ----

#[derive(Debug, Clone, Default, Deserialize)]
pub struct FolderColor {
    #[serde(rename = "match", default)]
    pub matcher: String,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct NoteStyle {
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub size: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct GraphConfig {
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub folders: Vec<FolderColor>,
    #[serde(default)]
    pub notes: BTreeMap<String, NoteStyle>,
}

/// If the settings are missing or broken, returns the defaults (all gray).
pub fn parse_graph_config(text: Option<&str>) -> GraphConfig {
    text.and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default()
}

fn valid_color(c: Option<&str>) -> Option<String> {
    let c = c?;
    let hex = c.strip_prefix('#')?;
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", hex.to_ascii_uppercase()))
}

/// Color: notes > folders (top to bottom, matched against the folder name in the path) > default > gray.
/// Size: notes.size > node_size > 15.
pub fn resolve_style(name: &str, path: &str, node_size: Option<u32>, cfg: &GraphConfig) -> (String, u32) {
    let note = cfg.notes.get(name);
    let dirs = folders(path);
    let color = valid_color(note.and_then(|n| n.color.as_deref()))
        .or_else(|| {
            cfg.folders
                .iter()
                .filter(|f| dirs.contains(&f.matcher.as_str()))
                .find_map(|f| valid_color(f.color.as_deref()))
        })
        .or_else(|| valid_color(cfg.default.as_deref()))
        .unwrap_or_else(|| GRAPH_GRAY.to_string());
    let size = note
        .and_then(|n| n.size)
        .map(|s| s.clamp(1, 100) as u32)
        .or(node_size)
        .unwrap_or(DEFAULT_NODE_SIZE);
    (color, size)
}

// ---- Graph ----

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GraphNode {
    pub name: String,
    pub path: String,
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub color: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct GraphEdge {
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DocGraph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
}

/// Builds the graph from notes. Dots are .md notes, lines are wikilinks (no duplicates or direction; self-links excluded).
/// Positions are deterministic: the 'Airis' note sits in the center with a BFS radial tree, and unlinked notes go on an outer ring.
pub fn build_graph(notes: &[(String, String)], cfg: &GraphConfig) -> DocGraph {
    let mut idx: Vec<usize> = (0..notes.len()).filter(|&i| is_note(&notes[i].0)).collect();
    idx.sort_by(|&a, &b| notes[a].0.cmp(&notes[b].0));
    let mut exact: HashMap<String, usize> = HashMap::new();
    let mut lower: HashMap<String, usize> = HashMap::new();
    for (i, &n) in idx.iter().enumerate() {
        let s = stem(&notes[n].0).to_string();
        exact.entry(s.clone()).or_insert(i);
        lower.entry(s.to_lowercase()).or_insert(i);
    }
    let splits: Vec<(BTreeMap<String, String>, String)> = idx.iter().map(|&n| split_frontmatter(&notes[n].1)).collect();
    let mut pairs: HashSet<(usize, usize)> = HashSet::new();
    for (i, (_, body)) in splits.iter().enumerate() {
        for target in wiki_targets(body) {
            let base = note_base(&target);
            let Some(&j) = exact.get(&base).or_else(|| lower.get(&base.to_lowercase())) else {
                continue;
            };
            if j != i {
                pairs.insert(if i < j { (i, j) } else { (j, i) });
            }
        }
    }
    let mut pair_list: Vec<(usize, usize)> = pairs.into_iter().collect();
    pair_list.sort();
    let edges: Vec<GraphEdge> = pair_list.iter().map(|&(from, to)| GraphEdge { from, to }).collect();
    let root = idx.iter().position(|&n| stem(&notes[n].0) == ROOT_NOTE);
    let pos = layout_radial(idx.len(), &edges, root);
    let nodes = idx
        .iter()
        .enumerate()
        .map(|(i, &n)| {
            let path = notes[n].0.clone();
            let s = stem(&path).to_string();
            let (color, size) = resolve_style(&s, &path, node_size_of(&splits[i].0), cfg);
            GraphNode { name: s, path, x: pos[i].0, y: pos[i].1, radius: node_radius(size), color }
        })
        .collect();
    DocGraph { nodes, edges }
}

/// Radial tree layout. Returns (x, y) in node-number order. If there is no root, all nodes are placed on the outer ring.
pub fn layout_radial(count: usize, edges: &[GraphEdge], root: Option<usize>) -> Vec<(f64, f64)> {
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); count];
    for e in edges {
        adj[e.from].push(e.to);
        adj[e.to].push(e.from);
    }
    for a in &mut adj {
        a.sort_unstable();
    }
    let mut depth = vec![-1i64; count];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut order: Vec<usize> = Vec::new();
    if let Some(r) = root {
        depth[r] = 0;
        order.push(r);
        let mut head = 0;
        while head < order.len() {
            let v = order[head];
            head += 1;
            for &w in &adj[v] {
                if depth[w] < 0 {
                    depth[w] = depth[v] + 1;
                    children[v].push(w);
                    order.push(w);
                }
            }
        }
    }
    let mut leaves = vec![1.0f64; count];
    for &v in order.iter().rev() {
        if !children[v].is_empty() {
            leaves[v] = children[v].iter().map(|&c| leaves[c]).sum();
        }
    }
    let mut start = vec![0.0f64; count];
    let mut span = vec![0.0f64; count];
    let mut pos = vec![(0.0f64, 0.0f64); count];
    if let Some(r) = root {
        span[r] = 2.0 * std::f64::consts::PI;
        for &v in &order {
            let total: f64 = children[v].iter().map(|&c| leaves[c]).sum();
            let mut a = start[v];
            for &c in &children[v] {
                let s = span[v] * leaves[c] / total;
                start[c] = a;
                span[c] = s;
                a += s;
            }
        }
        for &v in &order {
            let r = depth[v] as f64 * RING;
            let theta = start[v] + span[v] / 2.0 - std::f64::consts::FRAC_PI_2;
            pos[v] = (r * theta.cos(), r * theta.sin());
        }
    }
    let rest: Vec<usize> = (0..count).filter(|&v| depth[v] < 0).collect();
    if !rest.is_empty() {
        let max_depth = order.iter().map(|&v| depth[v]).max().unwrap_or(0) as f64;
        // So that dots do not overlap when there are many, the radius grows with the circumference (about 12 units per dot).
        let ring = ((max_depth + 1.0) * RING).max(rest.len() as f64 * 12.0 / (2.0 * std::f64::consts::PI));
        for (k, &v) in rest.iter().enumerate() {
            let theta = 2.0 * std::f64::consts::PI * k as f64 / rest.len() as f64 - std::f64::consts::FRAC_PI_2;
            pos[v] = (ring * theta.cos(), ring * theta.sin());
        }
    }
    pos
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(path: &str) -> Entry {
        Entry { path: path.into(), hash: format!("h-{path}"), size: 1, modified: 1 }
    }

    #[test]
    fn safe_paths_follow_the_server_rules() {
        for ok in ["00 Home/Airis.md", "a/b/c.PNG", "airis-graph.json", "x.webp"] {
            assert!(is_safe(ok), "{ok}");
        }
        for bad in [
            "", "/abs.md", "../up.md", "a/../b.md", "a//b.md", "./x.md", "a\\b.md", "C:x.md", ".hidden.md",
            "a/.b/x.md", "x.exe", "noext", "a/.md", "nul\0.md",
        ] {
            assert!(!is_safe(bad), "{bad:?}");
        }
    }

    #[test]
    fn store_writes_commits_and_prunes_folders() {
        let dir = std::env::temp_dir().join(format!("airis-docs-store-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let store = Store::new(&dir);
        let staged = store.stage(0, b"hello").unwrap();
        store.commit(&staged, "a/b/x.md").unwrap();
        assert_eq!(store.read("a/b/x.md").unwrap(), b"hello");
        assert!(store.read("../escape.md").is_err());
        store.delete("a/b/x.md").unwrap();
        assert!(!dir.join("a").exists(), "empty folders are removed up to the root");
        store.save_state(&State { synced_at: 5, revision: "r".into(), files: vec![e("x.md")] }).unwrap();
        assert_eq!(store.load_state().unwrap().synced_at, 5);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn plan_fetches_only_changed_and_removes_gone() {
        let previous = vec![e("a.md"), e("b.md"), e("gone.md")];
        let mut changed = e("b.md");
        changed.hash = "new".into();
        let remote = vec![e("a.md"), changed.clone(), e("new.md"), e("../bad.md")];
        let plan = plan_sync(&previous, &remote, |_| true);
        assert_eq!(plan.unchanged, 1);
        assert_eq!(plan.fetch, vec![changed, e("new.md")]);
        assert_eq!(plan.remove, vec!["gone.md".to_string()]);
        assert_eq!(plan.skipped, 1);
        assert!(plan.changed());
        // If the file is gone, download it even if the hash matches.
        let plan = plan_sync(&previous, &[e("a.md")], |p| p != "a.md");
        assert_eq!(plan.fetch, vec![e("a.md")]);
        assert!(plan.changed());
    }

    #[test]
    fn plan_with_the_same_list_is_not_a_change() {
        let previous = vec![e("a.md"), e("b.md")];
        let plan = plan_sync(&previous, &previous, |_| true);
        assert!(plan.fetch.is_empty() && plan.remove.is_empty());
        assert!(!plan.changed());
        // A file that is not in the list any more is a change, even if nothing is downloaded.
        assert!(plan_sync(&previous, &[e("a.md")], |_| true).changed());
    }

    #[test]
    fn listing_and_shortcuts() {
        let entries = vec![
            e("00 Home/Airis.md"),
            e("00 Home/보류.md"),
            e("10 System/진행 중/작업.md"),
            e("10 System/진행 중/deep/더.md"),
            e("40 Roadmap/계획.md"),
            e("그림.png"),
        ];
        let root = list_folder(&entries, "");
        assert_eq!(root.folders.iter().map(|f| (f.name.as_str(), f.count)).collect::<Vec<_>>(), [("00 Home", 2), ("10 System", 2), ("40 Roadmap", 1)]);
        assert!(root.notes.is_empty());
        let sys = list_folder(&entries, "10 System/진행 중");
        assert_eq!(sys.notes.len(), 1);
        assert_eq!(sys.folders.len(), 1);
        let s = shortcuts(&entries);
        assert_eq!(s.in_progress.len(), 2);
        assert_eq!(s.plans.len(), 1);
        assert_eq!(s.hold.unwrap().path, "00 Home/보류.md");
    }

    #[test]
    fn frontmatter_is_split_and_node_size_clamped() {
        let (meta, body) = split_frontmatter("---\nparent: \"x\"\nnode_size: 500\n---\n# 제목\n");
        assert_eq!(meta.get("parent").map(String::as_str), Some("x"));
        assert_eq!(node_size_of(&meta), Some(100));
        assert_eq!(body, "# 제목\n");
        let (meta, body) = split_frontmatter("---\nno close");
        assert!(meta.is_empty());
        assert_eq!(body, "---\nno close");
    }

    #[test]
    fn body_keeps_images_and_hides_code_embeds() {
        let blocks = parse_body("글 [[다른|표시]]\n![[그림.png|300]]\n```\n![[x.png]]\n```\n");
        assert!(matches!(&blocks[1], Block::Img { name, w: Some(300) } if name == "그림.png"));
        let json = serde_json::to_string(&blocks).unwrap();
        assert!(json.contains("wiki:%EB%8B%A4%EB%A5%B8"), "{json}");
        assert!(json.contains("x.png"), "code keeps the literal text");
    }

    #[test]
    fn wiki_targets_skip_images_and_code() {
        let t = wiki_targets("[[A|나]] [[B#절]] ![[img.png]]\n```\n[[C]]\n```");
        assert_eq!(t, vec!["A".to_string(), "B".to_string()]);
    }

    #[test]
    fn styles_follow_priority() {
        let cfg = parse_graph_config(Some(
            r##"{"default":"#111111","folders":[{"match":"MCP","color":"#222222"}],"notes":{"X":{"color":"#aaaaaa","size":50}}}"##,
        ));
        assert_eq!(resolve_style("X", "MCP/X.md", Some(10), &cfg), ("#AAAAAA".into(), 50));
        assert_eq!(resolve_style("Y", "MCP/Y.md", Some(10), &cfg), ("#222222".into(), 10));
        assert_eq!(resolve_style("Z", "Z.md", None, &cfg), ("#111111".into(), 15));
        let broken = parse_graph_config(Some("{not json"));
        assert_eq!(resolve_style("Z", "Z.md", None, &broken), (GRAPH_GRAY.into(), 15));
    }

    #[test]
    fn graph_links_are_undirected_and_layout_is_deterministic() {
        let notes = vec![
            ("00 Home/Airis.md".to_string(), "[[A]] [[B]]".to_string()),
            ("A.md".to_string(), "[[Airis]] [[airis]]".to_string()),
            ("B.md".to_string(), "[[Airis]] [[Nope]]".to_string()),
            ("C.md".to_string(), "alone".to_string()),
        ];
        let g1 = build_graph(&notes, &GraphConfig::default());
        let g2 = build_graph(&notes, &GraphConfig::default());
        assert_eq!(g1, g2);
        assert_eq!(g1.nodes.len(), 4);
        // Only Airis-A and Airis-B remain (duplicates such as A->Airis, and the missing note Nope, are not counted).
        assert_eq!(g1.edges.len(), 2);
        let root = g1.nodes.iter().find(|n| n.name == "Airis").unwrap();
        assert_eq!((root.x, root.y), (0.0, 0.0));
        let alone = g1.nodes.iter().find(|n| n.name == "C").unwrap();
        // The depth is limited to 1, so the outer ring's radius is (1 + 1) * 95 = 190.
        assert!((alone.x.hypot(alone.y) - 190.0).abs() < 1e-6);
    }
}
