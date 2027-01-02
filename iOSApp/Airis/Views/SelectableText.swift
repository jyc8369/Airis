import SwiftUI
import UIKit
import AirisCore

extension EnvironmentValues {
    /// Adds a selected passage to the next message of the open conversation. Nil where there is none.
    @Entry var addQuote: ((String) -> Void)? = nil
}

/// Text whose selection menu offers "Add to chat". SwiftUI's Text cannot add to that menu, so this is a UITextView.
struct SelectableText: UIViewRepresentable {
    let text: NSAttributedString

    @Environment(\.addQuote) private var addQuote
    @Environment(\.openURL) private var openURL

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.delegate = context.coordinator
        view.isEditable = false
        view.isScrollEnabled = false
        view.adjustsFontForContentSizeCategory = true
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.linkTextAttributes = [.foregroundColor: UIColor(Style.link),
                                   .underlineStyle: NSUnderlineStyle.single.rawValue]
        view.tintColor = UIColor(Style.link)
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.addQuote = addQuote
        context.coordinator.openURL = openURL
        // Writing the same text again would drop the selection.
        if context.coordinator.shown != text {
            context.coordinator.shown = text
            view.attributedText = text
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextView, context: Context) -> CGSize? {
        let limit = proposal.width.map { max($0, 1) } ?? .greatestFiniteMagnitude
        let fit = uiView.sizeThatFits(CGSize(width: limit, height: .greatestFiniteMagnitude))
        return CGSize(width: min(ceil(fit.width), limit), height: ceil(fit.height))
    }

    final class Coordinator: NSObject, UITextViewDelegate {
        var shown: NSAttributedString?
        var addQuote: ((String) -> Void)?
        var openURL: OpenURLAction?

        func textView(_ textView: UITextView, editMenuForTextIn range: NSRange,
                      suggestedActions: [UIMenuElement]) -> UIMenu? {
            guard let addQuote, range.length > 0 else { return nil }
            let add = UIAction(title: "Add to chat") { [weak textView] _ in
                guard let textView else { return }
                let picked = (textView.text as NSString).substring(with: range)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                textView.selectedTextRange = nil
                if !picked.isEmpty { addQuote(picked) }
            }
            return UIMenu(children: [add] + suggestedActions)
        }

        func textView(_ textView: UITextView, primaryActionFor textItem: UITextItem,
                      defaultAction: UIAction) -> UIAction? {
            guard case .link(let url) = textItem.content, let openURL else { return defaultAction }
            return UIAction { _ in openURL(url) }
        }
    }
}

/// The same inline Markdown as `inline(_:)`, as UIKit text.
func richText(_ source: String, style: UIFont.TextStyle = .callout, weight: UIFont.Weight = .regular,
              color: Color = Style.bodyText, lineSpacing: CGFloat = 4) -> NSAttributedString {
    let out = NSMutableAttributedString()
    let size = defaultPointSize(style)
    let paragraph = NSMutableParagraphStyle()
    paragraph.lineSpacing = lineSpacing
    for span in parseInline(source) {
        var font = span.code ? UIFont.monospacedSystemFont(ofSize: size, weight: span.bold ? .bold : weight)
            : UIFont.systemFont(ofSize: size, weight: span.bold ? .semibold : weight)
        if span.italic, let italic = font.fontDescriptor.withSymbolicTraits(
            font.fontDescriptor.symbolicTraits.union(.traitItalic)) {
            font = UIFont(descriptor: italic, size: size)
        }
        font = UIFontMetrics(forTextStyle: style).scaledFont(for: font)
        var attributes: [NSAttributedString.Key: Any] = [
            .font: font, .paragraphStyle: paragraph,
            .foregroundColor: UIColor(span.bold ? Style.emphasis : color),
        ]
        if span.code { attributes[.backgroundColor] = UIColor.white.withAlphaComponent(0.12) }
        if span.strike { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
        if let link = span.link, let url = URL(string: link) { attributes[.link] = url }
        out.append(NSAttributedString(string: span.text, attributes: attributes))
    }
    return out
}

/// Code as it is written, never wrapped by the caller's horizontal scroll.
func codeText(_ code: String) -> NSAttributedString {
    let paragraph = NSMutableParagraphStyle()
    paragraph.lineSpacing = 3
    return NSAttributedString(string: code, attributes: [
        .font: UIFontMetrics(forTextStyle: .footnote)
            .scaledFont(for: .monospacedSystemFont(ofSize: defaultPointSize(.footnote), weight: .regular)),
        .foregroundColor: UIColor(Style.bodyText), .paragraphStyle: paragraph,
    ])
}

/// The size of a text style before the user's text size setting scales it.
private func defaultPointSize(_ style: UIFont.TextStyle) -> CGFloat {
    UIFont.preferredFont(forTextStyle: style,
                         compatibleWith: UITraitCollection(preferredContentSizeCategory: .large)).pointSize
}
