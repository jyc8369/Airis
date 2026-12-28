import Foundation

/// The subset of Markdown that assistant answers commonly use.
public enum Block: Equatable, Sendable {
    case paragraph(String)
    case heading(level: Int, text: String)
    case code(language: String, code: String)
    case item(marker: String, depth: Int, text: String)
    case quote(String)
    case table(header: [String], rows: [[String]])
    case rule
}

private func regex(_ pattern: String) -> NSRegularExpression {
    // The patterns are constants covered by tests.
    try! NSRegularExpression(pattern: pattern)
}

private let headingPattern = regex(#"^ {0,3}(#{1,6})\s+(.*)$"#)
private let itemPattern = regex(#"^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$"#)
private let fencePattern = regex(#"^ {0,3}(`{3,}|~{3,})\s*([^`]*)$"#)
private let rulePattern = regex(#"^ {0,3}([-*_])(\s*\1){2,}\s*$"#)
private let separatorCell = regex(#"^:?-+:?$"#)

private func match(_ pattern: NSRegularExpression, _ text: String) -> [String]? {
    let ns = text as NSString
    guard let m = pattern.firstMatch(in: text, range: NSRange(location: 0, length: ns.length)) else { return nil }
    return (0..<m.numberOfRanges).map { m.range(at: $0).location == NSNotFound ? "" : ns.substring(with: m.range(at: $0)) }
}

public func parseMarkdown(_ source: String) -> [Block] {
    let lines = source.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
    var out: [Block] = []
    var paragraph: [String] = []
    func flush() {
        if !paragraph.isEmpty { out.append(.paragraph(paragraph.joined(separator: "\n"))) }
        paragraph.removeAll()
    }
    func trimmed(_ s: String) -> String { s.trimmingCharacters(in: .whitespaces) }
    var i = 0
    while i < lines.count {
        let line = lines[i]
        if let open = match(fencePattern, line) {
            flush()
            let mark = open[1]
            let indent = line.prefix { $0 == " " }.count
            var code: [String] = []
            i += 1
            // An unclosed fence is normal while the answer is still streaming.
            while i < lines.count {
                let t = trimmed(lines[i])
                if t.hasPrefix(mark) && t.allSatisfy({ $0 == mark.first }) { break }
                code.append(String(lines[i].dropFirst(min(indent, lines[i].prefix { $0 == " " }.count))))
                i += 1
            }
            out.append(.code(language: trimmed(open[2]), code: code.joined(separator: "\n")))
            i += 1
            continue
        }
        if line.contains("|") && i + 1 < lines.count && isSeparator(lines[i + 1]) {
            flush()
            let header = cells(line)
            var rows: [[String]] = []
            i += 2
            while i < lines.count && lines[i].contains("|") && !trimmed(lines[i]).isEmpty {
                let row = cells(lines[i])
                rows.append(header.indices.map { $0 < row.count ? row[$0] : "" })
                i += 1
            }
            out.append(.table(header: header, rows: rows))
            continue
        }
        if trimmed(line).isEmpty {
            flush()
        } else if let h = match(headingPattern, line) {
            flush()
            var text = h[2]
            while let last = text.last, last == "#" || last == " " { text.removeLast() }
            out.append(.heading(level: h[1].count, text: text))
        } else if match(rulePattern, line) != nil {
            flush()
            out.append(.rule)
        } else if let li = match(itemPattern, line) {
            flush()
            let marker = ["-", "*", "+"].contains(li[2]) ? "•" : li[2]
            out.append(.item(marker: marker, depth: min(li[1].count / 2, 4), text: li[3]))
        } else if trimmed(line).hasPrefix(">") {
            flush()
            var text = String(line.drop { $0 == " " || $0 == "\t" }.dropFirst())
            if text.hasPrefix(" ") { text.removeFirst() }
            if case .quote(let last) = out.last, i > 0, trimmed(lines[i - 1]).hasPrefix(">") {
                out[out.count - 1] = .quote(last + "\n" + text)
            } else {
                out.append(.quote(text))
            }
        } else {
            paragraph.append(line)
        }
        i += 1
    }
    flush()
    return out
}

private func cells(_ line: String) -> [String] {
    var t = line.trimmingCharacters(in: .whitespaces)
    if t.hasPrefix("|") { t.removeFirst() }
    if t.hasSuffix("|") && !t.hasSuffix("\\|") { t.removeLast() }
    return t.replacingOccurrences(of: "\\|", with: "\u{0}")
        .components(separatedBy: "|")
        .map { $0.trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "\u{0}", with: "|") }
}

private func isSeparator(_ line: String) -> Bool {
    line.contains("-") && line.contains("|") && cells(line).allSatisfy { match(separatorCell, $0) != nil }
}

public struct Span: Equatable, Sendable {
    public var text: String
    public var bold = false
    public var italic = false
    public var code = false
    public var strike = false
    public var link: String?

    public init(text: String, bold: Bool = false, italic: Bool = false, code: Bool = false,
                strike: Bool = false, link: String? = nil) {
        self.text = text
        self.bold = bold
        self.italic = italic
        self.code = code
        self.strike = strike
        self.link = link
    }
}

private let inlinePattern = regex(
    #"`([^`\n]+)`"#
        + #"|\*\*(\S(?:.*?\S)??)\*\*"#
        + #"|~~(\S(?:.*?\S)??)~~"#
        + #"|\[([^\]\n]+)\]\(([^)\s]+)\)"#
        + #"|(?<![*\w])\*([^*\s](?:[^*\n]*[^*\s])?)\*(?![*\w])"#
        + #"|(https?://[^\s<>()\[\]`*]+[^\s<>()\[\]`*.,;:!?'"])"#
)

/// Underscore emphasis is left alone on purpose: it mangles identifiers like `a_b_c`.
public func parseInline(_ text: String, base: Span = Span(text: "")) -> [Span] {
    var out: [Span] = []
    let ns = text as NSString
    var at = 0
    func with(_ change: (inout Span) -> Void) -> Span {
        var s = base
        change(&s)
        return s
    }
    for m in inlinePattern.matches(in: text, range: NSRange(location: 0, length: ns.length)) {
        if m.range.location > at {
            out.append(with { $0.text = ns.substring(with: NSRange(location: at, length: m.range.location - at)) })
        }
        func group(_ i: Int) -> String? {
            m.range(at: i).location == NSNotFound ? nil : ns.substring(with: m.range(at: i))
        }
        if let code = group(1) {
            out.append(with { $0.text = code; $0.code = true })
        } else if let bold = group(2) {
            out += parseInline(bold, base: with { $0.bold = true })
        } else if let strike = group(3) {
            out += parseInline(strike, base: with { $0.strike = true })
        } else if let label = group(4), let url = group(5) {
            // Only web links can be opened; other schemes show as plain text.
            let web = url.hasPrefix("https://") || url.hasPrefix("http://")
            out += parseInline(label, base: with { $0.link = web ? url : nil })
        } else if let italic = group(6) {
            out += parseInline(italic, base: with { $0.italic = true })
        } else if let bare = group(7) {
            out.append(with { $0.text = bare; $0.link = bare })
        }
        at = m.range.location + m.range.length
    }
    if at < ns.length { out.append(with { $0.text = ns.substring(from: at) }) }
    return out
}
