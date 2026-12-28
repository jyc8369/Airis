import AirisCore
import SwiftUI
import UIKit

struct Composer: View {
    let chat: ChatState

    @Environment(AppModel.self) private var model
    @State private var height: CGFloat = 38

    var body: some View {
        let draft = model.drafts[chat.id] ?? ""
        let blank = draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        // Running with nothing typed: the button stops. Typing turns it back into send.
        let stop = chat.running && blank

        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .bottom, spacing: 8) {
                ZStack(alignment: .topLeading) {
                    if draft.isEmpty {
                        Text(chat.running ? "진행 중인 작업에 덧붙이기" : "메시지")
                            .foregroundStyle(Style.muted)
                            .padding(.top, 8)
                            .allowsHitTesting(false)
                    }
                    MessageInput(text: Binding(
                        get: { model.drafts[chat.id] ?? "" },
                        set: { model.drafts[chat.id] = $0 }
                    ), height: $height)
                    .frame(height: height)
                }
                Button {
                    if stop { model.session.interrupt(chat.id) } else { model.send(chat.id) }
                } label: {
                    Image(systemName: stop ? "stop.fill" : "arrow.up")
                        .font(.system(size: stop ? 14 : 16, weight: .bold))
                        .foregroundStyle(.black)
                        .frame(width: 36, height: 36)
                        .background(Style.primary.opacity(stop || !blank ? 1 : 0.3), in: Circle())
                }
                .disabled(!stop && blank)
                .accessibilityLabel(stop ? "멈춤" : "보내기")
                .accessibilityIdentifier(stop ? "stop" : "send")
            }
            .padding(.leading, 14)
            .padding(.trailing, 8)
            .padding(.vertical, 8)
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).stroke(Style.separator, lineWidth: 0.5))
            Text(footer)
                .font(.system(.caption2, design: .monospaced))
                .foregroundStyle(Style.muted)
                .padding(.leading, 14)
                .lineLimit(1)
                .accessibilityIdentifier("footer")
        }
        .padding(.horizontal, 14)
        .padding(.top, 6)
        .padding(.bottom, 8)
        .background(Style.background)
    }

    private var footer: String {
        var parts = [chat.model ?? "기본 모델"]
        if let effort = chat.effort { parts.append(effort) }
        if let context = chat.context {
            parts.append(context < 1000 ? "컨텍스트 \(context)" : "컨텍스트 " + String(format: "%.1fk", Double(context) / 1000))
        }
        return parts.joined(separator: " · ")
    }
}

/// A UITextView that is only written to when the text changes from outside. Rewriting it while the
/// Korean keyboard is composing a syllable would drop or double characters.
private struct MessageInput: UIViewRepresentable {
    @Binding var text: String
    @Binding var height: CGFloat

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.delegate = context.coordinator
        view.backgroundColor = .clear
        view.textColor = .white
        view.tintColor = .white
        view.font = .preferredFont(forTextStyle: .body)
        view.adjustsFontForContentSizeCategory = true
        view.textContainerInset = UIEdgeInsets(top: 8, left: 0, bottom: 8, right: 0)
        view.textContainer.lineFragmentPadding = 0
        view.keyboardAppearance = .dark
        view.accessibilityIdentifier = "message-input"
        view.accessibilityLabel = "메시지 입력"
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.parent = self
        if view.text != text && text != context.coordinator.typed {
            view.text = text
            context.coordinator.typed = text
        }
        context.coordinator.measure(view)
    }

    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: MessageInput
        /// The text the view and the binding last agreed on.
        var typed = ""

        init(_ parent: MessageInput) { self.parent = parent }

        func textViewDidChange(_ view: UITextView) {
            typed = view.text
            parent.text = view.text
            measure(view)
        }

        func measure(_ view: UITextView) {
            guard view.bounds.width > 0 else { return }
            let fit = view.sizeThatFits(CGSize(width: view.bounds.width, height: .greatestFiniteMagnitude)).height
            let height = min(max(fit, 38), 150)
            if abs(height - parent.height) > 0.5 {
                DispatchQueue.main.async { self.parent.height = height }
            }
        }
    }
}
