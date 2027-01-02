import AirisCore
import SwiftUI
import UIKit

struct MarkdownView: View {
    let source: String
    /// Set for a finished reply: its text can then be added to the chat as a quote.
    var quotable = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(parseMarkdown(source).enumerated()), id: \.offset) { _, block in
                view(block)
            }
        }
        .font(.callout)
        .foregroundStyle(Style.bodyText)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private func view(_ block: Block) -> some View {
        switch block {
        case .paragraph(let text):
            if quotable {
                SelectableText(text: richText(text))
            } else {
                Text(inline(text)).lineSpacing(4).textSelection(.enabled)
            }
        case .heading(let level, let text):
            Group {
                if quotable {
                    SelectableText(text: richText(text, style: level == 1 ? .title2 : level == 2 ? .title3 : .headline,
                                                  weight: .bold, color: Style.emphasis, lineSpacing: 0))
                } else {
                    Text(inline(text))
                        .font(level == 1 ? .title2.weight(.bold) : level == 2 ? .title3.weight(.bold) : .headline.weight(.bold))
                        .foregroundStyle(Style.emphasis)
                }
            }
            .padding(.top, 4)
            .accessibilityAddTraits(.isHeader)
        case .item(let marker, let depth, let text):
            HStack(alignment: quotable ? .top : .firstTextBaseline, spacing: 8) {
                Text(marker).foregroundStyle(Style.secondary).monospacedDigit()
                if quotable {
                    SelectableText(text: richText(text))
                } else {
                    Text(inline(text)).lineSpacing(4).textSelection(.enabled)
                }
            }
            .padding(.leading, CGFloat(depth) * 18)
        case .quote(let text):
            Group {
                if quotable {
                    SelectableText(text: richText(text, color: Style.secondary, lineSpacing: 0))
                } else {
                    Text(inline(text)).foregroundStyle(Style.secondary).textSelection(.enabled)
                }
            }
                .padding(.leading, 12)
                .overlay(alignment: .leading) { Rectangle().fill(Style.separator).frame(width: 3) }
        case .code(let language, let code):
            // A diagram waits until the reply is finished: half a source cannot be drawn.
            if quotable && language.lowercased() == "mermaid" {
                MermaidView(source: code)
            } else {
                CodeBlock(language: language, code: code, quotable: quotable)
            }
        case .table(let header, let rows):
            TableBlock(rows: [header] + rows)
        case .rule:
            Hairline().padding(.vertical, 4)
        }
    }
}

func inline(_ text: String) -> AttributedString {
    var out = AttributedString()
    for span in parseInline(text) {
        var piece = AttributedString(span.text)
        var intent = InlinePresentationIntent()
        if span.bold {
            intent.insert(.stronglyEmphasized)
            piece.foregroundColor = Style.emphasis
        }
        if span.italic { intent.insert(.emphasized) }
        if span.code { intent.insert(.code) }
        if span.strike { intent.insert(.strikethrough) }
        if !intent.isEmpty { piece.inlinePresentationIntent = intent }
        if span.code { piece.backgroundColor = Color.white.opacity(0.12) }
        if let link = span.link, let url = URL(string: link) {
            piece.link = url
            piece.foregroundColor = Style.link
            piece.underlineStyle = .single
        }
        out += piece
    }
    return out
}

private struct CodeBlock: View {
    let language: String
    let code: String
    let quotable: Bool
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(language.isEmpty ? "Code" : language).fontDesign(.monospaced)
                Spacer()
                Button {
                    UIPasteboard.general.string = code
                    copied = true
                    Task {
                        try? await Task.sleep(for: .seconds(1.5))
                        copied = false
                    }
                } label: {
                    Label(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc")
                        .padding(.vertical, 9)
                        .padding(.leading, 16)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("copy-code")
            }
            .font(.caption)
            .foregroundStyle(Style.secondary)
            .padding(.horizontal, 12)
            Hairline()
            ScrollView(.horizontal, showsIndicators: false) {
                Group {
                    if quotable {
                        SelectableText(text: codeText(code)).fixedSize()
                    } else {
                        Text(code)
                            .font(.system(.footnote, design: .monospaced))
                            .lineSpacing(3)
                            .textSelection(.enabled)
                    }
                }
                .padding(12)
            }
        }
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

/// Horizontal rules only: no outer border and no header fill.
/// Each cell is wrapped to its column width and takes the height of its wrapped text, and each row takes
/// the height of its tallest cell. The table is drawn at its natural width when it fits, and scrolls
/// sideways only when it does not.
private struct TableBlock: View {
    let rows: [[String]]

    var body: some View {
        let columns = rows.map(\.count).max() ?? 0
        ViewThatFits(in: .horizontal) {
            grid(columns: columns)
            ScrollView(.horizontal, showsIndicators: false) {
                grid(columns: columns)
            }
        }
    }

    private func grid(columns: Int) -> some View {
        Grid(alignment: .leading, horizontalSpacing: 0, verticalSpacing: 0) {
            ForEach(rows.indices, id: \.self) { r in
                if r > 0 {
                    GridRow {
                        Hairline().gridCellColumns(columns)
                    }
                }
                GridRow {
                    ForEach(rows[r].indices, id: \.self) { c in
                        Cell(text: rows[r][c], header: r == 0)
                    }
                }
            }
        }
    }

    /// Wraps at 240pt. `fixedSize(horizontal: false, vertical: true)` makes the text take the height
    /// of its wrapped lines at the width it is given, so a wrapped cell is never drawn over the next row.
    private struct Cell: View {
        let text: String
        let header: Bool

        var body: some View {
            Text(inline(text))
                .font(header ? .footnote.weight(.bold) : .footnote)
                .foregroundStyle(header ? Style.emphasis : Style.bodyText)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: 240, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
        }
    }
}
