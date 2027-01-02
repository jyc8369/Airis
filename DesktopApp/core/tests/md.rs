use airis_core::md::{Node, parse};

fn json(s: &str) -> String {
    serde_json::to_string(&parse(s)).unwrap()
}

#[test]
fn code_blocks_and_tables() {
    let out = json("```rust\nlet a = \"<b>\";\n```\n\n| 가 | 나 |\n|:--|--:|\n| 1 | **2** |\n");
    assert!(
        out.contains(r#"{"t":"pre","a":"rust","c":["let a = \"<b>\";\n"]}"#),
        "{out}"
    );
    assert!(
        out.contains(r#"{"t":"th","c":["가"]},{"t":"th","a":"right","c":["나"]}"#),
        "{out}"
    );
    assert!(
        out.contains(r#"{"t":"td","a":"right","c":[{"t":"strong","c":["2"]}]}"#),
        "{out}"
    );
}

#[test]
fn raw_html_stays_text_and_bad_links_are_dropped() {
    let nodes = parse(
        "<img src=x onerror=alert(1)>\n\n[x](javascript:alert(1)) ![y](file:///etc/passwd) <script>z</script>",
    );
    fn walk(nodes: &[Node], tags: &mut Vec<String>) {
        for n in nodes {
            if let Node::El { t, c, .. } = n {
                tags.push(t.to_string());
                walk(c, tags);
            }
        }
    }
    let mut tags = Vec::new();
    walk(&nodes, &mut tags);
    assert!(tags.iter().all(|t| t == "p"), "{tags:?}");
    let out = serde_json::to_string(&nodes).unwrap();
    assert!(out.contains("<img src=x onerror=alert(1)>"));
    assert!(!out.contains("javascript:") && !out.contains("/etc/passwd"));
}

#[test]
fn web_links_survive() {
    assert!(json("[a](https://example.com)").contains(r#""a":"https://example.com""#));
}

#[test]
fn deep_nesting_does_not_overflow() {
    let out = json(&format!("{}x", "> ".repeat(100_000)));
    assert!(out.contains('x'));
}

#[test]
fn cjk_emphasis_next_to_punctuation_and_particles() {
    for (source, tag, inner, tail) in [
        ("**고쳤습니다.**라고", "strong", "고쳤습니다.", "라고"),
        ("**\"인용\"**는", "strong", "\"인용\"", "는"),
        ("**값(3)**을", "strong", "값(3)", "을"),
        ("__값__을", "strong", "값", "을"),
        ("*값(3)*을", "em", "값(3)", "을"),
        ("~~값(3)~~을", "del", "값(3)", "을"),
        ("**値。**です", "strong", "値。", "です"),
        ("**字。**𠀀", "strong", "字。", "𠀀"),
    ] {
        let expected = serde_json::json!([{"t":"p","c":[{"t":tag,"c":[inner]},tail]}]);
        assert_eq!(serde_json::to_value(parse(source)).unwrap(), expected, "{source}");
        assert_eq!(
            serde_json::to_value(airis_core::md::parse_docs(source)).unwrap(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn cjk_emphasis_preserves_other_markdown() {
    let source = "English **value(3)**suffix; foo__bar__baz";
    assert_eq!(
        json(source),
        format!(
            r#"[{{"t":"p","c":[{}]}}]"#,
            serde_json::to_string(source).unwrap()
        )
    );
    let source = r"`**값(3)**을` [**값(3)**을](https://example.com/값__을) \**값(3)\**을";
    let result = serde_json::to_value(parse(source)).unwrap();
    assert_eq!(
        result,
        serde_json::json!([{"t":"p","c":[
            {"t":"code","c":["**값(3)**을"]}," ",
            {"t":"a","a":"https://example.com/값__을","c":["**값(3)**을"]},
            " **값(3)**을"
        ]}])
    );
    assert_eq!(
        json("    **값(3)**을\n"),
        r#"[{"t":"pre","c":["**값(3)**을\n"]}]"#
    );
}
