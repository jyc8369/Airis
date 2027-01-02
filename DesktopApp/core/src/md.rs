//! Turns markdown into a tree that the screen draws. Does not build HTML strings.
//! The screen draws this tree only with createElement and textContent. HTML in the source is shown as plain text.
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag};
use serde::Serialize;

/// Nesting deeper than this is flattened (serialization and dropping are recursive).
const MAX_DEPTH: usize = 24;

#[derive(Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Node {
    Text(String),
    El {
        t: &'static str,
        /// One of: href, code language, list start number, alignment.
        #[serde(skip_serializing_if = "Option::is_none")]
        a: Option<String>,
        c: Vec<Node>,
    },
}

struct Frame {
    t: Option<&'static str>,
    a: Option<String>,
    c: Vec<Node>,
}

fn safe_link(url: &str, wiki: bool) -> bool {
    let lower = url.to_ascii_lowercase();
    ["http://", "https://", "mailto:"].iter().any(|p| lower.starts_with(p))
        || (wiki && lower.starts_with(crate::docs::WIKI_PREFIX))
}

fn push_text(out: &mut Vec<Node>, text: &str) {
    match out.last_mut() {
        Some(Node::Text(last)) => last.push_str(text),
        _ => out.push(Node::Text(text.to_string())),
    }
}

pub fn parse(source: &str) -> Vec<Node> {
    parse_with(source, false)
}

/// For documents: wikilink addresses (`wiki:`) are kept as links too. The screen turns that address into document navigation.
pub fn parse_docs(source: &str) -> Vec<Node> {
    parse_with(source, true)
}

fn is_cjk(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3040}'..='\u{30ff}' |
        '\u{3100}'..='\u{312f}' | '\u{3130}'..='\u{318f}' |
        '\u{3400}'..='\u{9fff}' | '\u{ac00}'..='\u{d7ff}' |
        '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{323af}')
}

/// Let unmatched emphasis delimiters treat adjacent CJK letters as punctuation.
/// Use equal-width punctuation so parser offsets still address the original text.
fn cjk_emphasis(source: &str, options: Options) -> Option<String> {
    if !source.chars().any(is_cjk) {
        return None;
    }
    let mut plain = vec![false; source.len()];
    let mut protected = 0usize;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. }) => protected += 1,
            Event::End(
                pulldown_cmark::TagEnd::CodeBlock
                | pulldown_cmark::TagEnd::Link
                | pulldown_cmark::TagEnd::Image,
            ) => protected -= 1,
            Event::Text(_) if protected == 0 => plain[range].fill(true),
            _ => {}
        }
    }
    let mut adjusted = None;
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let marker = bytes[i];
        if !matches!(marker, b'*' | b'_' | b'~') {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i] == marker {
            i += 1;
        }
        let escapes = bytes[..start].iter().rev().take_while(|&&b| b == b'\\').count();
        if escapes % 2 != 0 || !plain[start..i].iter().all(|&p| p) || (marker == b'~' && i - start != 2) {
            continue;
        }
        for (offset, c) in source[..start]
            .char_indices()
            .next_back()
            .into_iter()
            .chain(source[i..].chars().next().map(|c| (i, c)))
        {
            if is_cjk(c) && plain[offset..offset + c.len_utf8()].iter().all(|&p| p) {
                let punctuation = if c.len_utf8() == 3 { "、" } else { "𐄀" };
                adjusted
                    .get_or_insert_with(|| source.to_string())
                    .replace_range(offset..offset + c.len_utf8(), punctuation);
            }
        }
    }
    adjusted
}

fn parse_with(source: &str, wiki: bool) -> Vec<Node> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut stack = vec![Frame {
        t: None,
        a: None,
        c: Vec::new(),
    }];
    // Number of tags not built because they went past the depth limit.
    let mut skipped = 0usize;
    let mut aligns: Vec<Alignment> = Vec::new();
    let mut cell = 0usize;
    let mut in_head = false;
    let adjusted = cjk_emphasis(source, options);
    let input = adjusted.as_deref().unwrap_or(source);
    for (event, range) in Parser::new_ext(input, options).into_offset_iter() {
        let top = stack.len() - 1;
        match event {
            Event::Start(tag) => {
                if stack.len() > MAX_DEPTH {
                    skipped += 1;
                    continue;
                }
                let (t, a) = match tag {
                    Tag::Paragraph => (Some("p"), None),
                    Tag::Heading { level, .. } => {
                        let t = ["h1", "h2", "h3", "h4", "h5", "h6"][level as usize - 1];
                        (Some(t), None)
                    }
                    Tag::BlockQuote(_) => (Some("blockquote"), None),
                    Tag::CodeBlock(kind) => {
                        let lang = match kind {
                            CodeBlockKind::Fenced(l) => l.split_whitespace().next().map(str::to_string),
                            CodeBlockKind::Indented => None,
                        };
                        (Some("pre"), lang)
                    }
                    Tag::List(Some(start)) => (Some("ol"), Some(start.to_string())),
                    Tag::List(None) => (Some("ul"), None),
                    Tag::Item => (Some("li"), None),
                    Tag::Emphasis => (Some("em"), None),
                    Tag::Strong => (Some("strong"), None),
                    Tag::Strikethrough => (Some("del"), None),
                    Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                        if safe_link(&dest_url, wiki) {
                            (Some("a"), Some(dest_url.to_string()))
                        } else {
                            (None, None)
                        }
                    }
                    Tag::Table(a) => {
                        aligns = a;
                        (Some("table"), None)
                    }
                    Tag::TableHead => {
                        (in_head, cell) = (true, 0);
                        (Some("tr"), None)
                    }
                    Tag::TableRow => {
                        cell = 0;
                        (Some("tr"), None)
                    }
                    Tag::TableCell => {
                        let align = match aligns.get(cell) {
                            Some(Alignment::Center) => Some("center".to_string()),
                            Some(Alignment::Right) => Some("right".to_string()),
                            _ => None,
                        };
                        cell += 1;
                        (Some(if in_head { "th" } else { "td" }), align)
                    }
                    _ => (None, None),
                };
                stack.push(Frame { t, a, c: Vec::new() });
            }
            Event::End(end) => {
                if skipped > 0 {
                    skipped -= 1;
                    continue;
                }
                if matches!(end, pulldown_cmark::TagEnd::TableHead) {
                    in_head = false;
                }
                let Some(frame) = stack.pop() else { break };
                let Some(parent) = stack.last_mut() else { break };
                match frame.t {
                    Some(t) => parent.c.push(Node::El {
                        t,
                        a: frame.a,
                        c: frame.c,
                    }),
                    None => {
                        for node in frame.c {
                            match node {
                                Node::Text(s) => push_text(&mut parent.c, &s),
                                other => parent.c.push(other),
                            }
                        }
                    }
                }
            }
            Event::Text(s) if adjusted.is_some() && s.as_ref() == &input[range.clone()] => {
                push_text(&mut stack[top].c, &source[range]);
            }
            Event::Text(s) | Event::Html(s) | Event::InlineHtml(s) => push_text(&mut stack[top].c, &s),
            Event::Code(s) => stack[top].c.push(Node::El {
                t: "code",
                a: None,
                c: vec![Node::Text(s.to_string())],
            }),
            Event::SoftBreak => push_text(&mut stack[top].c, "\n"),
            Event::HardBreak => stack[top].c.push(Node::El {
                t: "br",
                a: None,
                c: vec![],
            }),
            Event::Rule => stack[top].c.push(Node::El {
                t: "hr",
                a: None,
                c: vec![],
            }),
            Event::TaskListMarker(done) => push_text(&mut stack[top].c, if done { "☑ " } else { "☐ " }),
            _ => {}
        }
    }
    stack.swap_remove(0).c
}
