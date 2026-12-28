import AirisCore
import SwiftUI
import UIKit

struct Composer: View {
    let chat: ChatState

    @Environment(AppModel.self) private var model
    @State private var height: CGFloat = 38
    @State private var choosing = false

    var body: some View {
        let draft = model.drafts[chat.id] ?? ""
        let blank = draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        // Running with nothing typed: the button stops. Typing turns it back into send.
        let stop = chat.running && blank

        VStack(alignment: .leading, spacing: 6) {
            VStack(alignment: .leading, spacing: 4) {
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
                HStack(spacing: 8) {
                    modelPill
                    Spacer(minLength: 8)
                    sendButton(stop: stop, blank: blank)
                }
            }
            .padding(.leading, 14)
            .padding(.trailing, 8)
            .padding(.vertical, 8)
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).stroke(Style.separator, lineWidth: 0.5))
            if let context = contextText {
                Text(context)
                    .font(.system(.caption2, design: .monospaced))
                    .foregroundStyle(Style.muted)
                    .padding(.leading, 14)
                    .lineLimit(1)
                    .accessibilityIdentifier("footer")
            }
        }
        .padding(.horizontal, 14)
        .padding(.top, 6)
        .padding(.bottom, 8)
        .background(Style.background)
        .sheet(isPresented: $choosing) {
            if let info = chat.info {
                EngineSheet(title: "엔진 바꾸기", confirm: "바꾸기", engine: info.engine,
                            model: info.model, effort: info.effort) { engine, chosen, effort in
                    model.session.switchEngine(chat.id, engine: engine, model: chosen, effort: effort)
                }
            }
        }
    }

    /// Engine dot, model label (bright) and effort label (dimmed). The engine name stands in for the model when it is the default.
    @ViewBuilder private var modelPill: some View {
        if let info = chat.info {
            let options = model.session.models[info.engine] ?? []
            let name = info.model.map { id in options.first { $0.id == id }?.label ?? id } ?? info.engine.label
            let effort = info.effort.map(Composer.capitalized)
            Button {
                // The keyboard must not stay up over the sheet.
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
                model.session.loadModels()
                choosing = true
            } label: {
                HStack(spacing: 6) {
                    EngineDot(engine: info.engine)
                    Text(name)
                        .font(.system(.footnote, design: Style.titleDesign(name)).weight(.semibold))
                    if let effort {
                        Text(effort)
                            .font(.footnote)
                            .foregroundStyle(Style.secondary)
                    }
                }
                .lineLimit(1)
                .padding(.horizontal, 12)
                .frame(height: 32)
                .background(Color.white.opacity(0.12), in: Capsule())
            }
            .accessibilityLabel("모델과 추론 강도 바꾸기")
            .accessibilityValue([name, effort].compactMap { $0 }.joined(separator: " "))
            .accessibilityIdentifier("model-pill")
        }
    }

    private func sendButton(stop: Bool, blank: Bool) -> some View {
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

    private var contextText: String? {
        guard let context = chat.context else { return nil }
        return context < 1000 ? "컨텍스트 \(context)" : "컨텍스트 " + String(format: "%.1fk", Double(context) / 1000)
    }

    private static func capitalized(_ word: String) -> String {
        word.prefix(1).uppercased() + word.dropFirst()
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
