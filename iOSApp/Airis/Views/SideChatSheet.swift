import AirisCore
import SwiftUI

/// Side questions about one conversation, in tabs. They do not change the conversation and are not saved.
struct SideChatSheet: View {
    let id: Int

    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var question = ""

    var body: some View {
        let chats = model.sideChats[id] ?? SideChats()
        VStack(spacing: 0) {
            TitleBar(title: "Side chat") {
                Button("Done") { dismiss() }
                    .font(.body.weight(.semibold))
                    .frame(height: 44)
                    .accessibilityIdentifier("side-done")
            }
            tabStrip(chats)
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    if let tab = chats.active {
                        ForEach(tab.turns) { turn in
                            TurnView(turn: turn)
                        }
                    } else {
                        Text("Ask a side question below. It does not change the conversation.")
                            .font(.footnote)
                            .foregroundStyle(Style.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 20)
                .padding(.vertical, 16)
            }
            inputBar
        }
        .foregroundStyle(Style.primary)
        .background(Style.background.ignoresSafeArea())
        .presentationDragIndicator(.visible)
    }

    private func tabStrip(_ chats: SideChats) -> some View {
        ScrollView(.horizontal) {
            HStack(spacing: 8) {
                ForEach(chats.tabs) { tab in
                    let on = tab.id == chats.activeID
                    HStack(spacing: 6) {
                        Button(tab.title) { model.sideChats[id, default: SideChats()].select(tab.id) }
                            .lineLimit(1)
                        Button {
                            model.sideChats[id, default: SideChats()].close(tab.id)
                        } label: {
                            Image(systemName: "xmark").font(.system(size: 10, weight: .semibold))
                        }
                        .accessibilityLabel("Close side chat")
                    }
                    .font(.footnote.weight(on ? .semibold : .regular))
                    .padding(.horizontal, 12)
                    .frame(height: 32)
                    .background(on ? Color.white.opacity(0.18) : Color.white.opacity(0.06), in: Capsule())
                }
                Button {
                    model.sideChats[id, default: SideChats()].newTab()
                } label: {
                    Label("New side chat", systemImage: "plus")
                        .labelStyle(.iconOnly)
                        .frame(width: 32, height: 32)
                        .background(Color.white.opacity(0.06), in: Circle())
                }
                .accessibilityIdentifier("side-new")
            }
            .padding(.horizontal, 20)
        }
        .scrollIndicators(.hidden)
        .padding(.vertical, 10)
    }

    private var inputBar: some View {
        let text = question.trimmingCharacters(in: .whitespacesAndNewlines)
        return HStack(spacing: 8) {
            TextField("Ask a side question", text: $question, axis: .vertical)
                .lineLimit(1...4)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .background(Style.surface, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                .accessibilityIdentifier("side-input")
            Button {
                question = ""
                model.runSide(id, question: text)
            } label: {
                Image(systemName: "arrow.up")
                    .font(.system(size: 16, weight: .bold))
                    .foregroundStyle(.black)
                    .frame(width: 36, height: 36)
                    .background(Style.primary.opacity(text.isEmpty ? 0.3 : 1), in: Circle())
            }
            .disabled(text.isEmpty)
            .accessibilityLabel("Ask")
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 8)
    }

    /// One question and its answer, the answer as Markdown. Waiting, failure and the answer are shown in turn.
    private struct TurnView: View {
        let turn: SideTurn

        var body: some View {
            VStack(alignment: .leading, spacing: 10) {
                Text(turn.question)
                    .font(.callout)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .background(Style.bubble, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .frame(maxWidth: .infinity, alignment: .trailing)
                if turn.pending {
                    Text("Waiting for an answer…").font(.footnote).foregroundStyle(Style.secondary)
                } else if let error = turn.error {
                    Text(error).font(.footnote).foregroundStyle(Style.error)
                } else if let answer = turn.answer {
                    MarkdownView(source: answer)
                }
            }
        }
    }
}
