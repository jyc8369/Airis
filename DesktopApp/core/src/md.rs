//! 마크다운을 화면에 그릴 나무로 바꾼다. HTML 문자열을 만들지 않는다.
//! 화면은 이 나무를 createElement와 textContent로만 그린다. 원문의 HTML은 글자 그대로 보인다.
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag};
use serde::Serialize;

/// 이보다 깊은 중첩은 펼친다 (직렬화와 해제가 재귀다).
const MAX_DEPTH: usize = 24;

#[derive(Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Node {
    Text(String),
    El {
        t: &'static str,
        /// href, 코드 언어, 목록 시작 번호, 정렬 중 하나.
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

/// 문서용: 위키링크 주소(`wiki:`)도 링크로 남긴다. 화면은 그 주소를 문서 이동으로 푼다.
pub fn parse_docs(source: &str) -> Vec<Node> {
    parse_with(source, true)
}

fn parse_with(source: &str, wiki: bool) -> Vec<Node> {
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut stack = vec![Frame {
        t: None,
        a: None,
        c: Vec::new(),
    }];
    // 깊이 제한을 넘겨 만들지 않은 태그 수.
    let mut skipped = 0usize;
    let mut aligns: Vec<Alignment> = Vec::new();
    let mut cell = 0usize;
    let mut in_head = false;
    for event in Parser::new_ext(source, options) {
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
