//! What the agent did during one reply (commands, file edits, reads, sub-agents, tool calls).
//!
//! The adapters build a [`WorkUpdate`] from the CLI stream. Everything stored is redacted here:
//! titles, commands, output, diffs, and reports all pass through [`redact`] before they leave this module.
//! Files that look like secrets are marked hidden and keep only their title.
use serde::{Deserialize, Serialize};

/// Limits on the stored detail, in bytes.
pub const COMMAND_BYTES: usize = 8 * 1024;
pub const OUTPUT_HEAD: usize = 16 * 1024;
pub const OUTPUT_TAIL: usize = 16 * 1024;
pub const DIFF_BYTES: usize = 64 * 1024;
pub const REPORT_BYTES: usize = 32 * 1024;
/// The longest title, in characters.
pub const TITLE_CHARS: usize = 120;
/// The largest LCS table (old lines × new lines) worked out line by line. Bigger edits are shown as a full replacement.
const LCS_CELLS: usize = 4_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkKind {
    Command,
    Read,
    Edit,
    Agent,
    Mcp,
    Web,
    Other,
}

/// One unit of work as the adapter reports it. `index` is the item's position within the reply, counted from 0.
/// The same index is sent again when its result arrives (with `ok` and the output filled in).
#[derive(Debug, Clone, PartialEq)]
pub struct WorkUpdate {
    pub index: u64,
    pub kind: WorkKind,
    /// One short line, redacted.
    pub title: String,
    /// The CLI's one-line description of the call, if it gave one.
    pub description: Option<String>,
    /// `None` while it is running or when the CLI does not say.
    pub ok: Option<bool>,
    pub path: Option<String>,
    pub added: Option<u64>,
    pub removed: Option<u64>,
    pub hidden: bool,
    pub detail: Detail,
}

/// The large parts, kept for on-demand reading.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Detail {
    pub command: Option<Clip>,
    pub output: Option<Clip>,
    pub diff: Option<Diff>,
    pub report: Option<Clip>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Diff {
    pub lines: Vec<DiffLine>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiffLine {
    /// `+` added, `-` removed, or a space for context.
    pub op: char,
    /// Line number in the old file (removed and context lines).
    pub old: Option<u64>,
    /// Line number in the new file (added and context lines).
    pub new: Option<u64>,
    pub text: String,
}

impl WorkUpdate {
    pub fn new(index: u64, kind: WorkKind, title: &str) -> Self {
        WorkUpdate {
            index,
            kind,
            title: line(title),
            description: None,
            ok: None,
            path: None,
            added: None,
            removed: None,
            hidden: false,
            detail: Detail::default(),
        }
    }

    /// Sets the path. A path that looks like a secret file hides the detail, and the counts too.
    pub fn at_path(mut self, path: &str) -> Self {
        self.hidden |= hidden_path(path);
        self.path = Some(line(path));
        self
    }

    /// Hidden items keep only the title and the result.
    pub fn settle(mut self) -> Self {
        if self.hidden {
            self.detail = Detail::default();
            self.added = None;
            self.removed = None;
        }
        self
    }
}

/// Makes a title: one line, redacted, at most `TITLE_CHARS` characters.
pub fn line(text: &str) -> String {
    let joined = redact(text).split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= TITLE_CHARS {
        return joined;
    }
    let head: String = joined.chars().take(TITLE_CHARS - 3).collect();
    format!("{head}...")
}

/// A shell wrapper such as `/bin/bash -lc '...'` is shown as the command it runs.
pub fn unwrap_shell(command: &str) -> String {
    const WRAPPERS: [&str; 5] = ["/bin/bash -lc ", "/bin/bash -c ", "/bin/zsh -lc ", "bash -lc ", "sh -c "];
    for wrapper in WRAPPERS {
        if let Some(rest) = command.strip_prefix(wrapper) {
            let quoted = rest.len() >= 2
                && (rest.starts_with('\'') || rest.starts_with('"'))
                && rest.ends_with(rest.chars().next().unwrap_or(' '));
            return if quoted { rest[1..rest.len() - 1].to_string() } else { rest.to_string() };
        }
    }
    command.to_string()
}

/// A command that names a secret file (for example `cat .env`) is hidden.
pub fn hidden_command(command: &str) -> bool {
    command
        .split(|c: char| c.is_whitespace() || "'\"`;&|()<>=".contains(c))
        .any(|token| (token.contains('.') || token.contains('/')) && hidden_path(token))
}

/// Files whose contents are never stored: environment files, keys, account and host lists, and the Airis config folder.
pub fn hidden_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    let base = lower.rsplit('/').next().unwrap_or("");
    base == ".env"
        || base.starts_with(".env.")
        || base.ends_with(".pem")
        || base.ends_with(".key")
        || base.starts_with("id_rsa")
        || base.starts_with("id_ed25519")
        || base == ".netrc"
        || base == "auth.json"
        || base.starts_with("credentials")
        || base.starts_with(".credentials")
        || base == ".claude.json"
        || base == "account.json"
        || base == "host.json"
        || base == "hosts.json"
        || base.starts_with("id_ecdsa")
        || [".p8", ".p12", ".pfx", ".pass", ".keystore", ".jks"].iter().any(|end| base.ends_with(end))
        || path.starts_with("/etc/airis")
}

/// Words that mark the value after them as secret.
const SENSITIVE: [&str; 11] = [
    "password", "passwd", "token", "secret", "apikey", "api_key", "api-key", "access_key", "private_key", "credential", "authorization",
];

fn sensitive(key: &str) -> bool {
    let key = key.trim_matches(|c: char| c == '-' || c == '"' || c == '\'' || c == '`').to_lowercase();
    SENSITIVE.iter().any(|word| key.contains(word))
}

/// Recognizable token shapes (GitHub, GitLab, Slack, AWS, Google, OpenAI-style, JWT).
fn known_secret(word: &str) -> bool {
    let t = word.trim_end_matches(['\'', '"', '`', ';', ',', ')']);
    let len = t.len();
    (t.starts_with("sk-") && len >= 20)
        || ["ghp_", "gho_", "ghu_", "ghs_", "github_pat_", "glpat-"].iter().any(|p| t.starts_with(p) && len >= 20)
        || (t.starts_with("xox") && len >= 15)
        || (t.starts_with("AKIA") && len == 20)
        || (t.starts_with("AIza") && len >= 35)
        || (t.starts_with("eyJ") && len >= 30 && t.matches('.').count() == 2)
}

fn redact_line(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    // The next word is the secret value (after `Authorization:` or `--password`).
    let mut mask = false;
    for word in text.split(' ') {
        let core = word.trim_start_matches(['\'', '"', '`', '(']);
        let lead = &word[..word.len() - core.len()];
        let lower = core.trim_end_matches(['\'', '"', '`', ';', ',', ')']).to_lowercase();
        if mask {
            // The auth scheme (`Bearer`, `Basic`) is also hidden, and the value after it stays hidden.
            let scheme = matches!(lower.as_str(), "bearer" | "basic" | "token");
            out.push(format!("{lead}***"));
            mask = scheme;
            continue;
        }
        if let Some((key, _)) = core.split_once('=')
            && !key.is_empty()
            && sensitive(key)
        {
            out.push(format!("{lead}{key}=***"));
        } else if core.ends_with(':') && sensitive(core.trim_end_matches(':')) {
            out.push(word.to_string());
            mask = true;
        } else if core.starts_with('-') && !core.contains('=') && sensitive(core) {
            out.push(word.to_string());
            mask = true;
        } else if let Some((key, _)) = core.split_once('=').filter(|(_, v)| known_secret(v)) {
            out.push(format!("{lead}{key}=***"));
        } else if known_secret(core) {
            out.push(format!("{lead}***"));
        } else {
            out.push(word.to_string());
        }
    }
    out.join(" ")
}

/// Hides secret values in any text: `key=value`, `--password value`, `Authorization: Bearer ...`, known token shapes,
/// and private key blocks. Line breaks are kept.
pub fn redact(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut in_key = false;
    for raw in text.split('\n') {
        if in_key {
            if raw.contains("-----END") {
                in_key = false;
            }
            continue;
        }
        if raw.contains("-----BEGIN") && raw.contains("PRIVATE KEY-----") {
            out.push("[private key removed]".into());
            in_key = !raw.contains("-----END");
            continue;
        }
        out.push(redact_line(raw));
    }
    out.join("\n")
}

fn prefix(text: &str, bytes: usize) -> &str {
    let mut end = bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn suffix(text: &str, bytes: usize) -> &str {
    let mut start = text.len().saturating_sub(bytes);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Redacts, then keeps the first `head` and the last `tail` bytes (with `...` between them when both are kept).
pub fn clip(text: &str, head: usize, tail: usize) -> Clip {
    let text = redact(text);
    if text.len() <= head + tail {
        return Clip { text, truncated: false };
    }
    let kept = if tail == 0 {
        prefix(&text, head).to_string()
    } else {
        format!("{}\n...\n{}", prefix(&text, head), suffix(&text, tail))
    };
    Clip { text: kept, truncated: true }
}

/// The text of a tool result: a string, or the text blocks in a list.
pub fn result_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// Cleans a sub-agent's final report: removes the CLI's hand-back frame and the trailing resume and usage lines,
/// and undoes the two-space indent.
pub fn report(raw: &str) -> Clip {
    const MARK: &str = "The report follows:";
    let mut text = raw;
    if let Some(at) = text.find(MARK) {
        text = &text[at + MARK.len()..];
    }
    if let Some(at) = text.find("\nagentId:") {
        text = &text[..at];
    }
    let body: Vec<&str> = text
        .lines()
        .filter(|l| !l.contains("<tools-used-before-summary>") && !l.starts_with("[Subagent hand-back]"))
        .map(|l| l.strip_prefix("  ").unwrap_or(l))
        .collect();
    clip(body.join("\n").trim(), REPORT_BYTES, 0)
}

/// Lines of the old and new texts, with line numbers and the diff of the two.
/// Returns the diff, and the number of lines added and removed.
pub fn diff_texts(old: &str, new: &str) -> (Diff, u64, u64) {
    let a: Vec<&str> = if old.is_empty() { Vec::new() } else { old.lines().collect() };
    let b: Vec<&str> = if new.is_empty() { Vec::new() } else { new.lines().collect() };
    let (n, m) = (a.len(), b.len());
    let mut ops: Vec<(char, Option<u64>, Option<u64>, &str)> = Vec::new();
    if n * m > LCS_CELLS {
        ops.extend(a.iter().enumerate().map(|(i, t)| ('-', Some(i as u64 + 1), None, *t)));
        ops.extend(b.iter().enumerate().map(|(j, t)| ('+', None, Some(j as u64 + 1), *t)));
    } else {
        // lcs[i][j] is the longest common run of a[i..] and b[j..].
        let w = m + 1;
        let mut lcs = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i * w + j] = if a[i] == b[j] {
                    lcs[(i + 1) * w + j + 1] + 1
                } else {
                    lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if a[i] == b[j] {
                ops.push((' ', Some(i as u64 + 1), Some(j as u64 + 1), a[i]));
                i += 1;
                j += 1;
            } else if lcs[(i + 1) * w + j] >= lcs[i * w + j + 1] {
                ops.push(('-', Some(i as u64 + 1), None, a[i]));
                i += 1;
            } else {
                ops.push(('+', None, Some(j as u64 + 1), b[j]));
                j += 1;
            }
        }
        ops.extend((i..n).map(|i| ('-', Some(i as u64 + 1), None, a[i])));
        ops.extend((j..m).map(|j| ('+', None, Some(j as u64 + 1), b[j])));
    }
    finish_diff(ops)
}

/// Parses a unified diff (hunks with `@@` headers), such as the one Codex reports for a file change.
pub fn unified_diff(text: &str) -> (Diff, u64, u64) {
    let mut ops: Vec<(char, Option<u64>, Option<u64>, &str)> = Vec::new();
    let (mut old, mut new) = (0u64, 0u64);
    let mut in_hunk = false;
    for raw in text.lines() {
        if raw.starts_with("@@") {
            let numbers: Vec<u64> = raw
                .split_whitespace()
                .skip(1)
                .take(2)
                .filter_map(|t| t[1..].split(',').next()?.parse().ok())
                .collect();
            if let [o, n] = numbers[..] {
                (old, new, in_hunk) = (o, n, true);
            }
            continue;
        }
        if !in_hunk {
            continue;
        }
        let body = raw.get(1..).unwrap_or("");
        match raw.chars().next() {
            Some('+') => {
                ops.push(('+', None, Some(new), body));
                new += 1;
            }
            Some('-') => {
                ops.push(('-', Some(old), None, body));
                old += 1;
            }
            Some(' ') => {
                ops.push((' ', Some(old), Some(new), body));
                old += 1;
                new += 1;
            }
            _ => {}
        }
    }
    finish_diff(ops)
}

fn finish_diff(ops: Vec<(char, Option<u64>, Option<u64>, &str)>) -> (Diff, u64, u64) {
    let added = ops.iter().filter(|o| o.0 == '+').count() as u64;
    let removed = ops.iter().filter(|o| o.0 == '-').count() as u64;
    let mut lines = Vec::new();
    let mut bytes = 0usize;
    let mut truncated = false;
    for (op, old, new, text) in ops {
        let text = redact_line(text);
        bytes += text.len() + 16;
        if bytes > DIFF_BYTES {
            truncated = true;
            break;
        }
        lines.push(DiffLine { op, old, new, text });
    }
    (Diff { lines, truncated }, added, removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_are_one_short_redacted_line() {
        assert_eq!(line("git   status\n  now"), "git status now");
        let long = line(&"a".repeat(300));
        assert_eq!(long.chars().count(), TITLE_CHARS);
        assert!(long.ends_with("..."));
        assert!(!line("x\u{2028}y\nz").contains('\n'));
    }

    #[test]
    fn secrets_are_masked() {
        assert_eq!(redact_line("curl -H 'Authorization: Bearer abc123' x"), "curl -H 'Authorization: *** *** x");
        assert_eq!(redact_line("mysql --password hunter2 db"), "mysql --password *** db");
        assert_eq!(redact_line("API_TOKEN=xyz run"), "API_TOKEN=*** run");
        assert_eq!(redact_line("export GH=ghp_abcdefghijklmnopqrstu"), "export GH=***");
        assert_eq!(redact_line("password: hunter2"), "password: ***");
        assert_eq!(redact_line("ls -la /tmp"), "ls -la /tmp");
    }

    #[test]
    fn private_key_blocks_are_removed() {
        let text = "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIB\nAAA\n-----END RSA PRIVATE KEY-----\nb";
        assert_eq!(redact(text), "a\n[private key removed]\nb");
    }

    #[test]
    fn clip_keeps_head_and_tail() {
        let text: String = (0..100).map(|i| format!("{i:02}\n")).collect();
        let clipped = clip(&text, 10, 10);
        assert!(clipped.truncated);
        assert!(clipped.text.starts_with("00\n01") && clipped.text.ends_with("98\n99\n"));
        assert!(clipped.text.contains("\n...\n"));
        let short = clip("hi", 10, 10);
        assert!(!short.truncated && short.text == "hi");
        // Cut on a character boundary.
        assert_eq!(clip("가나다", 4, 0).text, "가");
    }

    #[test]
    fn hidden_files_and_commands() {
        for path in ["/x/.env", "/x/.env.local", "a/key.pem", "/root/auth.json", "/etc/airis-relay/x", "credentials.json", "hosts.json"] {
            assert!(hidden_path(path), "{path}");
        }
        assert!(!hidden_path("/x/main.rs") && !hidden_path("/x/environment.md"));
        assert!(hidden_command("cat .env") && hidden_command("head -n 3 /etc/airis/x"));
        assert!(!hidden_command("cargo test"));
    }

    #[test]
    fn shell_wrapper_is_removed() {
        assert_eq!(unwrap_shell("/bin/bash -lc 'echo hi'"), "echo hi");
        assert_eq!(unwrap_shell("ls"), "ls");
    }

    #[test]
    fn line_diff_has_numbers_and_counts() {
        let (diff, added, removed) = diff_texts("a\nb\nc", "a\nB\nc\nd");
        assert_eq!((added, removed), (2, 1));
        assert_eq!(diff.lines[0], DiffLine { op: ' ', old: Some(1), new: Some(1), text: "a".into() });
        assert_eq!(diff.lines[1].op, '-');
        assert_eq!(diff.lines.last().unwrap(), &DiffLine { op: '+', old: None, new: Some(4), text: "d".into() });
        // A new file is all added.
        let (_, added, removed) = diff_texts("", "x\ny");
        assert_eq!((added, removed), (2, 0));
    }

    #[test]
    fn unified_diff_is_parsed() {
        let (diff, added, removed) = unified_diff("@@ -1 +1 @@\n-alpha\n+beta\n");
        assert_eq!((added, removed), (1, 1));
        assert_eq!(diff.lines[0].op, '-');
        assert_eq!(diff.lines[1], DiffLine { op: '+', old: None, new: Some(1), text: "beta".into() });
    }

    #[test]
    fn report_frame_is_removed() {
        let raw = "  <tools-used-before-summary>Read</tools-used-before-summary>\n  \n[Subagent hand-back] frame\n  The report follows:\n  Line one\n  Line two\nagentId: abc\n<usage>x</usage>";
        assert_eq!(report(raw).text, "Line one\nLine two");
    }

    #[test]
    fn output_and_command_are_capped_at_their_limits() {
        let output = clip(&"o".repeat(100_000), OUTPUT_HEAD, OUTPUT_TAIL);
        assert!(output.truncated && output.text.len() <= OUTPUT_HEAD + OUTPUT_TAIL + 5);
        let command = clip(&"c".repeat(20_000), COMMAND_BYTES, 0);
        assert!(command.truncated && command.text.len() == COMMAND_BYTES);
        let report = report(&"r".repeat(100_000));
        assert!(report.truncated && report.text.len() == REPORT_BYTES);
    }

    #[test]
    fn diff_is_capped() {
        let big: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        let (diff, added, _) = diff_texts("", &big);
        assert!(diff.truncated);
        assert_eq!(added, 20_000);
        assert!(diff.lines.len() < 20_000);
    }
}

#[cfg(test)]
mod secret_file_tests {
    use super::{hidden_command, hidden_path};

    #[test]
    fn login_server_list_and_signing_files_are_hidden() {
        for path in [
            "/root/.claude/.credentials.json", "/root/.claude.json", "/root/MCP/ssh/host.json", "push/apns.p8",
            "AndroidApp/local/release.pass", "AndroidApp/local/release.keystore", "/root/.ssh/id_ecdsa",
        ] {
            assert!(hidden_path(path), "{path}");
        }
        assert!(hidden_command("cat ~/.claude/.credentials.json"));
        assert!(!hidden_path("src/host.rs"));
    }
}
