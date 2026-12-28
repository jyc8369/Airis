import AirisCore
import SwiftUI
import UIKit

struct MarkdownView: View {
    let source: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(parseMarkdown(source).enumerated()), id: \.offset) { _, block in
                view(block)
            }
        }
        .font(.callout)
        .foregroundStyle(Style.primary)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private func view(_ block: Block) -> some View {
        switch block {
        case .paragraph(let text):
            Text(inline(text)).lineSpacing(4).textSelection(.enabled)
        case .heading(let level, let text):
            Text(inline(text))
                .font(level == 1 ? .title2.weight(.semibold) : level == 2 ? .title3.weight(.semibold) : .headline)
                .padding(.top, 4)
                .accessibilityAddTraits(.isHeader)
        case .item(let marker, let depth, let text):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(marker).foregroundStyle(Style.secondary).monospacedDigit()
                Text(inline(text)).lineSpacing(4).textSelection(.enabled)
            }
            .padding(.leading, CGFloat(depth) * 18)
        case .quote(let text):
            Text(inline(text))
                .foregroundStyle(Style.secondary)
                .textSelection(.enabled)
                .padding(.leading, 12)
                .overlay(alignment: .leading) { Rectangle().fill(Style.separator).frame(width: 3) }
        case .code(let language, let code):
            CodeBlock(language: language, code: code)
        case .table(let header, let rows):
            TableBlock(rows: [header] + rows)
        case .rule:
            Hairline().padding(.vertical, 4)
        }
    }
}

private func inline(_ text: String) -> AttributedString {
    var out = AttributedString()
    for span in parseInline(text) {
        var piece = AttributedString(span.text)
        var intent = InlinePresentationIntent()
        if span.bold { intent.insert(.stronglyEmphasized) }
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
    @State private var copied = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(language.isEmpty ? "코드" : language).fontDesign(.monospaced)
                Spacer()
                Button {
                    UIPasteboard.general.string = code
                    copied = true
                    Task {
                        try? await Task.sleep(for: .seconds(1.5))
                        copied = false
                    }
                } label: {
                    Label(copied ? "복사됨" : "복사", systemImage: copied ? "checkmark" : "doc.on.doc")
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
                Text(code)
                    .font(.system(.footnote, design: .monospaced))
                    .lineSpacing(3)
                    .textSelection(.enabled)
                    .padding(12)
            }
        }
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

private struct TableBlock: View {
    let rows: [[String]]

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            Grid(alignment: .leading, horizontalSpacing: 0, verticalSpacing: 0) {
                ForEach(rows.indices, id: \.self) { r in
                    if r > 0 { Hairline().gridCellUnsizedAxes(.horizontal) }
                    GridRow {
                        ForEach(rows[r].indices, id: \.self) { c in
                            Cell(text: rows[r][c], header: r == 0)
                        }
                    }
                }
            }
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(Style.separator, lineWidth: 0.5))
            .padding(0.5)
        }
    }

    /// Short cells keep their own width; long ones wrap. A wide table scrolls sideways.
    private struct Cell: View {
        let text: String
        let header: Bool

        var body: some View {
            Text(inline(text))
                .font(header ? .footnote.weight(.semibold) : .footnote)
                .foregroundStyle(header ? Style.secondary : Style.primary)
                .fixedSize(horizontal: text.count <= 28, vertical: true)
                .frame(maxWidth: 240, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
        }
    }
}
