import AirisCore
import PhotosUI
import SwiftUI
import UIKit
import UniformTypeIdentifiers

struct Composer: View {
    let chat: ChatState
    /// Opens the context details (from the meter under the composer).
    let openContext: () -> Void

    @Environment(AppModel.self) private var model
    @State private var height: CGFloat = 38
    @State private var choosing = false
    @State private var photosOpen = false
    @State private var filesOpen = false
    @State private var photoItems: [PhotosPickerItem] = []
    @State private var agentsOpen = false

    var body: some View {
        let draft = model.drafts[chat.id] ?? ""
        let files = model.attachments[chat.id] ?? []
        let quotes = model.quotes[chat.id] ?? []
        let blank = draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && files.isEmpty && quotes.isEmpty
        let suggestions = files.isEmpty && quotes.isEmpty
            ? slashSuggestions(draft, engine: chat.info?.engine, running: chat.running) : []
        // Running with nothing typed: the button stops. Typing turns it back into send.
        let stop = chat.running && blank

        VStack(alignment: .leading, spacing: 6) {
            // Kept after the turn ends too, until the next turn starts.
            if let info = chat.info, !info.agents.isEmpty {
                AgentsLine(running: info.runningAgents, total: info.agents.count) { agentsOpen = true }
                    .padding(.horizontal, 4)
            }
            VStack(alignment: .leading, spacing: 4) {
                ForEach(quotes) { QuoteChip(conversation: chat.id, quote: $0) }
                if !suggestions.isEmpty {
                    HStack(spacing: 8) {
                        ForEach(suggestions, id: \.self) { name in
                            Button("/\(name)") { model.drafts[chat.id] = "/\(name) " }
                                .font(.footnote.monospaced())
                                .padding(.horizontal, 12)
                                .frame(minHeight: 32)
                                .background(Color.white.opacity(0.12), in: Capsule())
                                .accessibilityIdentifier("slash-\(name)")
                        }
                    }
                    .padding(.top, 4)
                }
                if !files.isEmpty {
                    ScrollView(.horizontal) {
                        HStack(alignment: .top, spacing: 10) {
                            ForEach(Array(files.enumerated()), id: \.element.key) { index, file in
                                let url = AttachmentFiles.pickedPath(key: file.key, name: file.name)
                                AttachmentTile(name: file.name, size: Int64(file.data.count), fileURL: url,
                                               onRemove: { model.removeAttachment(chat.id, at: index) },
                                               onOpen: { model.previewURL = url })
                            }
                        }
                        .padding(.top, 8)
                        .padding(.trailing, 8)
                    }
                    .scrollIndicators(.hidden)
                }
                ZStack(alignment: .topLeading) {
                    if draft.isEmpty {
                        Text(chat.running ? "Queue a message" : "Message Airis")
                            .foregroundStyle(Style.muted)
                            .padding(.top, 8)
                            .allowsHitTesting(false)
                    }
                    MessageInput(text: Binding(
                        get: { model.drafts[chat.id] ?? "" },
                        set: { model.drafts[chat.id] = $0 }
                    ), height: $height, onPasteFiles: { model.addAttachments(chat.id, $0) })
                    .frame(height: height)
                }
                HStack(spacing: 8) {
                    attachButton
                    Spacer(minLength: 8)
                    sendButton(stop: stop, blank: blank)
                }
            }
            .padding(.leading, 14)
            .padding(.trailing, 8)
            .padding(.vertical, 8)
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).stroke(Style.separator, lineWidth: 0.5))

            // The row under the composer: model and effort, then the context meter.
            HStack(spacing: 10) {
                modelPill
                ContextMeter(usage: chat.info?.context, onTap: openContext)
                Spacer(minLength: 0)
            }
            .padding(.leading, 4)
        }
        .padding(.horizontal, 14)
        .padding(.top, 6)
        .padding(.bottom, 8)
        .background(Style.background)
        .sheet(isPresented: $agentsOpen) { AgentsSheet() }
        .photosPicker(isPresented: $photosOpen, selection: $photoItems, maxSelectionCount: maxAttachments, matching: .images)
        .fileImporter(isPresented: $filesOpen, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            guard case .success(let urls) = result else { return }
            model.addAttachments(chat.id, urls.compactMap(Composer.readFile))
        }
        .onChange(of: photoItems) { _, items in
            guard !items.isEmpty else { return }
            Task {
                var picked: [OutgoingFile] = []
                for (index, item) in items.enumerated() {
                    guard let data = try? await item.loadTransferable(type: Data.self) else { continue }
                    let ext = item.supportedContentTypes.first?.preferredFilenameExtension ?? "jpg"
                    picked.append(OutgoingFile(name: "Photo \(index + 1).\(ext)", data: data))
                }
                photoItems = []
                model.addAttachments(chat.id, picked)
            }
        }
        .onAppear {
            #if DEBUG
            // Screenshot hook for the UI tests: two files already picked.
            if ProcessInfo.processInfo.environment["AIRIS_TEST_ATTACH"] != nil, (model.attachments[chat.id] ?? []).isEmpty {
                model.addAttachments(chat.id, [
                    OutgoingFile(name: "캡처 2026-12-27.png", data: DebugFixtures.png),
                    OutgoingFile(name: "회의록.pdf", data: DebugFixtures.pdf),
                ])
            }
            #endif
        }
        .sheet(isPresented: $choosing) {
            if let info = chat.info {
                EngineSheet(title: "Change engine", confirm: "Change", engine: info.engine,
                            model: info.model, effort: info.effort) { engine, chosen, effort in
                    model.session.switchEngine(chat.id, engine: engine, model: chosen, effort: effort)
                }
            }
        }
    }

    /// The "+" menu: photo library or files.
    private var attachButton: some View {
        Menu {
            Button("Photo library", systemImage: "photo.on.rectangle") { photosOpen = true }
            Button("Choose file", systemImage: "folder") { filesOpen = true }
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 15, weight: .semibold))
                .frame(width: 32, height: 32)
                .background(Color.white.opacity(0.12), in: Circle())
        }
        .accessibilityLabel("Attach")
        .accessibilityIdentifier("attach")
    }

    /// Reads a picked file while its security scope is open. Nil if it cannot be read.
    private static func readFile(_ url: URL) -> OutgoingFile? {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard let data = try? Data(contentsOf: url) else { return nil }
        return OutgoingFile(name: url.lastPathComponent, data: data)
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
            .accessibilityLabel("Change model and effort")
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
        .accessibilityLabel(stop ? "Stop" : "Send")
        .accessibilityIdentifier(stop ? "stop" : "send")
    }

    private static func capitalized(_ word: String) -> String {
        word.prefix(1).uppercased() + word.dropFirst()
    }
}

/// A passage picked with "Add to chat", with room for a comment.
private struct QuoteChip: View {
    let conversation: Int
    let quote: ChatQuote
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .top) {
                Text(quote.source.isEmpty ? quote.text : "\(quote.text) — \(quote.source)")
                    .font(.footnote)
                    .foregroundStyle(Style.secondary)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button {
                    model.quotes[conversation]?.removeAll { $0.id == quote.id }
                } label: {
                    Image(systemName: "xmark").font(.system(size: 11, weight: .bold)).frame(width: 30, height: 30)
                }
                .accessibilityLabel("Remove quote")
            }
            TextField("Optional comment", text: Binding(
                get: { model.quotes[conversation]?.first { $0.id == quote.id }?.comment ?? "" },
                set: { value in
                    guard let i = model.quotes[conversation]?.firstIndex(where: { $0.id == quote.id }) else { return }
                    model.quotes[conversation]?[i].comment = value
                }
            ), axis: .vertical)
            .font(.footnote)
            .lineLimit(1...3)
        }
        .padding(8)
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .accessibilityIdentifier("quote-chip")
    }
}

/// A UITextView that is only written to when the text changes from outside. Rewriting it while the
/// Korean keyboard is composing a syllable would drop or double characters.
private struct MessageInput: UIViewRepresentable {
    @Binding var text: String
    @Binding var height: CGFloat
    /// Images or files on the clipboard that are pasted (text paste is not affected).
    var onPasteFiles: ([OutgoingFile]) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> UITextView {
        let view = PasteAwareTextView()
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
        view.accessibilityLabel = "Message input"
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.parent = self
        (view as? PasteAwareTextView)?.onPasteFiles = onPasteFiles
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

/// Paste: text goes to the normal paste. When the clipboard has no text but has images or files, they are
/// attached to the message instead (the same as the desktop app).
private final class PasteAwareTextView: UITextView {
    var onPasteFiles: (([OutgoingFile]) -> Void)?

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(UIResponderStandardEditActions.paste(_:)) {
            let board = UIPasteboard.general
            // Text is pasted as usual; other content is attached.
            if board.hasStrings { return super.canPerformAction(action, withSender: sender) }
            return board.hasImages || board.hasURLs || !board.itemProviders.isEmpty
        }
        return super.canPerformAction(action, withSender: sender)
    }

    override func paste(_ sender: Any?) {
        let board = UIPasteboard.general
        if board.hasStrings || (!board.hasImages && board.itemProviders.isEmpty) {
            super.paste(sender)
            return
        }
        if board.hasImages, let images = board.images {
            let files = images.enumerated().compactMap { index, image -> OutgoingFile? in
                guard let png = image.pngData() else { return nil }
                return OutgoingFile(name: "Pasted image \(index + 1).png", data: png)
            }
            onPasteFiles?(files)
            return
        }
        let providers = board.itemProviders
        Task { @MainActor in
            var files: [OutgoingFile] = []
            for provider in providers {
                if let file = await PasteAwareTextView.readFile(provider) { files.append(file) }
            }
            if !files.isEmpty { self.onPasteFiles?(files) }
        }
    }

    /// Copies the file of one clipboard item. The system deletes its temporary copy when the handler returns,
    /// so the data is read inside it.
    private static func readFile(_ provider: NSItemProvider) async -> OutgoingFile? {
        await withCheckedContinuation { continuation in
            _ = provider.loadFileRepresentation(forTypeIdentifier: UTType.item.identifier) { url, _ in
                guard let url, let data = try? Data(contentsOf: url) else {
                    continuation.resume(returning: nil)
                    return
                }
                continuation.resume(returning: OutgoingFile(name: provider.suggestedName ?? url.lastPathComponent, data: data))
            }
        }
    }
}
