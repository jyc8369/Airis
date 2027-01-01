import Foundation

/// Strips the frontmatter and reads only \`key: value\` lines.
public struct DocFrontmatter: Equatable, Sendable {
    public var fields: [String: String]
    public var body: String

    public static func split(_ source: String) -> DocFrontmatter {
        let lines = source.components(separatedBy: "\n")
        guard lines.first?.trimmingCharacters(in: .whitespaces) == "---" else {
            return DocFrontmatter(fields: [:], body: source)
        }
        guard let end = lines.dropFirst().firstIndex(where: { $0.trimmingCharacters(in: .whitespaces) == "---" }) else {
            return DocFrontmatter(fields: [:], body: source)
        }
        var fields: [String: String] = [:]
        for line in lines[1..<end] {
            guard let colon = line.firstIndex(of: ":") else { continue }
            let key = line[..<colon].trimmingCharacters(in: .whitespaces)
            var value = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
            if value.count >= 2, let f = value.first, f == value.last, f == "\"" || f == "'" {
                value = String(value.dropFirst().dropLast())
            }
            if !key.isEmpty { fields[key] = value }
        }
        return DocFrontmatter(fields: fields, body: lines[(end + 1)...].joined(separator: "\n"))
    }
}

/// Note size: frontmatter node_size (1–100; 15 if missing or invalid).
public func nodeSize(fromFields fields: [String: String]) -> Int {
    guard let raw = fields["node_size"], let n = Int(raw.trimmingCharacters(in: .whitespaces)) else { return 15 }
    return min(max(n, 1), 100)
}

/// Extracts the note name from [[target]], [[target|label]], or [[target#heading]].
public func wikiTargetName(_ inner: String) -> String {
    var target = inner
    if let bar = target.firstIndex(of: "|") { target = String(target[..<bar]) }
    if let hash = target.firstIndex(of: "#") { target = String(target[..<hash]) }
    target = target.trimmingCharacters(in: .whitespaces)
    if let slash = target.lastIndex(of: "/") { target = String(target[target.index(after: slash)...]) }
    if target.hasSuffix(".md") { target = String(target.dropLast(3)) }
    return target
}

private let wikiRegex = try! NSRegularExpression(pattern: #"(!?)\[\[([^\[\]\n]+)\]\]"#)

/// Converts [[wikilinks]] in the body to plain links \`[label](airis-wiki:target)\`. Image embeds (![[..]]) are left as they are.
func rewriteWikiLinks(_ text: String) -> String {
    let ns = text as NSString
    var out = ""
    var last = 0
    for m in wikiRegex.matches(in: text, range: NSRange(location: 0, length: ns.length)) {
        out += ns.substring(with: NSRange(location: last, length: m.range.location - last))
        let bang = ns.substring(with: m.range(at: 1))
        let inner = ns.substring(with: m.range(at: 2))
        if bang == "!" {
            out += ns.substring(with: m.range)
        } else {
            let label: String
            if let bar = inner.firstIndex(of: "|") {
                label = String(inner[inner.index(after: bar)...])
            } else {
                label = wikiTargetName(inner)
            }
            let target = wikiTargetName(inner)
            let encoded = target.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? target
            out += "[\(label.replacingOccurrences(of: "]", with: ""))](airis-wiki:\(encoded))"
        }
        last = m.range.location + m.range.length
    }
    out += ns.substring(from: last)
    return out
}

/// One image embed line: ![[name|width]].
public struct DocImageRef: Equatable, Sendable {
    public var name: String
    public var width: Int?
}

func parseImageEmbed(_ line: String) -> DocImageRef? {
    let t = line.trimmingCharacters(in: .whitespaces)
    guard t.hasPrefix("![["), t.hasSuffix("]]") else { return nil }
    let inner = String(t.dropFirst(3).dropLast(2))
    var name = inner
    var width: Int?
    if let bar = inner.firstIndex(of: "|") {
        name = String(inner[..<bar])
        width = Int(inner[inner.index(after: bar)...].trimmingCharacters(in: .whitespaces))
    }
    name = name.trimmingCharacters(in: .whitespaces)
    return name.isEmpty ? nil : DocImageRef(name: name, width: width)
}

/// Blocks shown by the docs screen. Checkbox items use ☐/☑ as their marker.
public enum DocBlock: Equatable, Sendable {
    case heading(level: Int, text: String)
    case paragraph(String)
    case code(language: String, code: String)
    case item(marker: String, depth: Int, text: String)
    case quote(String)
    case table(header: [String], rows: [[String]])
    case rule
    case image(DocImageRef)
}

/// Markdown parsing for documents. Inline formatting is left to \`parseInline\`.
public func parseDocMarkdown(_ source: String) -> [DocBlock] {
    let lines = source.components(separatedBy: "\n")
    var blocks: [DocBlock] = []
    var paragraph: [String] = []
    var quote: [String] = []

    func flushParagraph() {
        if !paragraph.isEmpty { blocks.append(.paragraph(rewriteWikiLinks(paragraph.joined(separator: " ")))); paragraph = [] }
    }
    func flushQuote() {
        if !quote.isEmpty { blocks.append(.quote(rewriteWikiLinks(quote.joined(separator: "\n")))); quote = [] }
    }
    func cells(_ line: String) -> [String] {
        var t = line.trimmingCharacters(in: .whitespaces)
        if t.hasPrefix("|") { t.removeFirst() }
        if t.hasSuffix("|") { t.removeLast() }
        return t.components(separatedBy: "|").map { rewriteWikiLinks($0.trimmingCharacters(in: .whitespaces)) }
    }

    var i = 0
    while i < lines.count {
        let line = lines[i]
        let t = line.trimmingCharacters(in: .whitespaces)

        if let fence = ["```", "~~~"].first(where: { t.hasPrefix($0) }) {
            flushParagraph(); flushQuote()
            let language = String(t.dropFirst(3)).trimmingCharacters(in: .whitespaces)
            var code: [String] = []
            i += 1
            while i < lines.count, !lines[i].trimmingCharacters(in: .whitespaces).hasPrefix(fence) {
                code.append(lines[i]); i += 1
            }
            blocks.append(.code(language: language, code: code.joined(separator: "\n")))
            i += 1
            continue
        }
        if t.isEmpty { flushParagraph(); flushQuote(); i += 1; continue }
        if t.hasPrefix(">") {
            flushParagraph()
            var content = String(t.dropFirst())
            if content.hasPrefix(" ") { content.removeFirst() }
            quote.append(content)
            i += 1; continue
        }
        flushQuote()
        if let image = parseImageEmbed(t) {
            flushParagraph(); blocks.append(.image(image)); i += 1; continue
        }
        if let level = headingLevel(t) {
            flushParagraph()
            blocks.append(.heading(level: level, text: rewriteWikiLinks(String(t.dropFirst(level)).trimmingCharacters(in: .whitespaces))))
            i += 1; continue
        }
        if isRule(t) { flushParagraph(); blocks.append(.rule); i += 1; continue }
        if t.hasPrefix("|"), i + 1 < lines.count, isTableSeparator(lines[i + 1]) {
            flushParagraph()
            let header = cells(t)
            var rows: [[String]] = []
            i += 2
            while i < lines.count, lines[i].trimmingCharacters(in: .whitespaces).hasPrefix("|") {
                rows.append(cells(lines[i])); i += 1
            }
            blocks.append(.table(header: header, rows: rows))
            continue
        }
        if let item = parseItem(line) {
            flushParagraph()
            blocks.append(.item(marker: item.marker, depth: item.depth, text: rewriteWikiLinks(item.text)))
            i += 1; continue
        }
        paragraph.append(t)
        i += 1
    }
    flushParagraph(); flushQuote()
    return blocks
}

private func headingLevel(_ t: String) -> Int? {
    let hashes = t.prefix(while: { $0 == "#" }).count
    guard (1...6).contains(hashes) else { return nil }
    let rest = t.dropFirst(hashes)
    return rest.first == " " ? hashes : nil
}

private func isRule(_ t: String) -> Bool {
    guard let c = t.first, c == "-" || c == "*" || c == "_" else { return false }
    let chars = t.filter { !$0.isWhitespace }
    return chars.count >= 3 && chars.allSatisfy { $0 == c }
}

private func isTableSeparator(_ line: String) -> Bool {
    let t = line.trimmingCharacters(in: .whitespaces)
    guard t.hasPrefix("|"), t.contains("-") else { return false }
    return t.allSatisfy { "|-: ".contains($0) }
}

private func parseItem(_ line: String) -> (marker: String, depth: Int, text: String)? {
    let indent = line.prefix(while: { $0 == " " || $0 == "\t" })
    let width = indent.reduce(0) { $0 + ($1 == "\t" ? 4 : 1) }
    let rest = line.dropFirst(indent.count)
    var marker: String
    var text: Substring
    if let f = rest.first, f == "-" || f == "*" || f == "+", rest.dropFirst().first == " " {
        marker = "•"
        text = rest.dropFirst(2)
    } else {
        let digits = rest.prefix(while: { $0.isNumber })
        guard !digits.isEmpty, let after = rest.dropFirst(digits.count).first, after == "." || after == ")",
              rest.dropFirst(digits.count + 1).first == " " else { return nil }
        marker = "\(digits)."
        text = rest.dropFirst(digits.count + 2)
    }
    var body = String(text)
    if body.hasPrefix("[ ] ") { marker = "☐"; body = String(body.dropFirst(4)) }
    else if body.hasPrefix("[x] ") || body.hasPrefix("[X] ") { marker = "☑"; body = String(body.dropFirst(4)) }
    return (marker, width / 2, body)
}
