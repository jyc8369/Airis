import AirisCore
import SwiftUI

struct ChatView: View {
    let id: Int

    @Environment(AppModel.self) private var model
    @State private var switching = false

    var body: some View {
        let session = model.session
        let chat = session.chat?.id == id ? session.chat : nil
        let engine = chat?.info?.engine

        VStack(spacing: 0) {
            TitleBar(title: chat?.info?.displayTitle ?? "대화", subtitle: session.link.message,
                     onBack: { model.path = [] }) {
                if let engine {
                    Button {
                        // The keyboard must not stay up over the sheet.
                        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
                        session.loadModels()
                        switching = true
                    } label: {
                        HStack(spacing: 7) {
                            EngineDot(engine: engine)
                            Text(engine.label).font(.system(.footnote, design: .rounded).weight(.semibold))
                            Image(systemName: "chevron.up.chevron.down").font(.system(size: 9))
                        }
                        .padding(.horizontal, 12)
                        .frame(height: 32)
                        .overlay(Capsule().stroke(Style.separator, lineWidth: 1))
                    }
                    .accessibilityLabel("엔진 바꾸기")
                    .accessibilityIdentifier("switch-engine")
                }
            }
            if let chat {
                Transcript(chat: chat)
                Composer(chat: chat)
            } else {
                Spacer()
            }
        }
        .foregroundStyle(Style.primary)
        .background(Style.background.ignoresSafeArea())
        .sheet(isPresented: $switching) {
            if let info = chat?.info {
                EngineSheet(title: "엔진 바꾸기", confirm: "바꾸기", engine: info.engine,
                            model: info.model, effort: info.effort) { engine, chosen, effort in
                    session.switchEngine(id, engine: engine, model: chosen, effort: effort)
                }
            }
        }
    }
}

private struct Transcript: View {
    let chat: ChatState

    /// Stays true until the user scrolls away; new content then no longer moves the view.
    @State private var follow = true
    @State private var userScrolling = false
    /// How many of the newest entries are on screen.
    @State private var shown = 80

    private struct Extent: Equatable {
        var content: CGFloat
        var container: CGFloat
        var distance: CGFloat
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                // Not lazy on purpose: estimated row heights made following the bottom loop forever.
                // The number of rows is bounded instead.
                VStack(alignment: .leading, spacing: 16) {
                    if chat.entries.count > shown {
                        Button("이전 메시지 더 보기") { shown += 80 }
                            .font(.footnote)
                            .foregroundStyle(Style.secondary)
                            .frame(maxWidth: .infinity)
                    }
                    ForEach(chat.entries.suffix(shown)) { EntryView(entry: $0) }
                    if !chat.statuses.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(Array(chat.statuses.enumerated()), id: \.offset) { StatusChip(text: $0.element) }
                        }
                    }
                    if !chat.partial.isEmpty {
                        MarkdownView(source: chat.partial).accessibilityIdentifier("partial")
                    }
                    if chat.running { Working(since: chat.runningSince, engine: chat.info?.engine ?? .claude) }
                    Color.clear.frame(height: 1).id("bottom")
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 14)
            }
            .defaultScrollAnchor(.bottom, for: .initialOffset)
            .scrollDismissesKeyboard(.interactively)
            .onScrollPhaseChange { _, phase in
                userScrolling = phase == .tracking || phase == .interacting || phase == .decelerating
            }
            .onScrollGeometryChange(for: Extent.self) { g in
                Extent(content: g.contentSize.height, container: g.containerSize.height,
                       distance: g.contentSize.height - g.visibleRect.maxY)
            } action: { old, new in
                if userScrolling {
                    follow = new.distance < 40
                } else if follow && (old.content != new.content || old.container != new.container) {
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }
            // Sending a message goes to the newest row again.
            .onChange(of: chat.entries.last { $0.role == .user }?.seq) {
                follow = true
                proxy.scrollTo("bottom", anchor: .bottom)
            }
            .overlay(alignment: .bottomTrailing) {
                if !follow {
                    Button {
                        follow = true
                        withAnimation { proxy.scrollTo("bottom", anchor: .bottom) }
                    } label: {
                        Image(systemName: "arrow.down")
                            .font(.system(size: 15, weight: .bold))
                            .frame(width: 36, height: 36)
                            .background(Color(white: 0.16), in: Circle())
                    }
                    .accessibilityLabel("맨 아래로")
                    .padding(12)
                }
            }
            .overlay {
                if !chat.loaded && chat.entries.isEmpty { ProgressView() }
            }
        }
    }
}

private struct EntryView: View {
    let entry: Entry

    var body: some View {
        if entry.role == .user {
            Text(entry.text)
                .font(.callout)
                .textSelection(.enabled)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .background(Style.bubble, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .accessibilityIdentifier("user-message")
                .padding(.leading, 40)
                .frame(maxWidth: .infinity, alignment: .trailing)
        } else {
            VStack(alignment: .leading, spacing: 8) {
                if !entry.text.isEmpty { MarkdownView(source: entry.text) }
                if let error = entry.error {
                    StatusChip(text: error, color: Style.error)
                } else if entry.stopped {
                    StatusChip(text: "멈췄습니다.")
                } else if !entry.ok {
                    StatusChip(text: "실패했습니다.", color: Style.error)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

private struct StatusChip: View {
    let text: String
    var color = Style.secondary

    var body: some View {
        HStack(spacing: 8) {
            Circle().fill(color).frame(width: 5, height: 5)
            Text(text).font(.footnote).foregroundStyle(color)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}

private struct Working: View {
    let since: Int64?
    let engine: Engine

    var body: some View {
        TimelineView(.periodic(from: .now, by: 1)) { context in
            let now = Int64(context.date.timeIntervalSince1970 * 1000)
            HStack(spacing: 6) {
                EngineDot(engine: engine)
                Text("작업 중 · \(max((now - (since ?? now)) / 1000, 0))초").monospacedDigit()
            }
            .font(.caption)
            .foregroundStyle(Style.secondary)
        }
    }
}
