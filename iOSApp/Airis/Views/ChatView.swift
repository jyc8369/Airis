import AirisCore
import QuickLook
import SwiftUI
import UIKit

struct ChatView: View {
    let id: Int

    @Environment(AppModel.self) private var model
    @State private var reportOpen = false
    @State private var usageOpen = false
    @State private var docsOpen = false
    @State private var renaming: Conversation?
    @State private var deleting: Conversation?

    var body: some View {
        @Bindable var model = model
        let session = model.session
        let chat = session.chat?.id == id ? session.chat : nil

        VStack(spacing: 0) {
            TitleBar(title: chat?.info?.displayTitle ?? "Conversation", subtitle: session.link.message,
                     onBack: { model.path = [] }) {
                Button {
                    docsOpen = true
                } label: {
                    Image(systemName: "doc.text").font(.system(size: 19)).frame(width: 44, height: 44)
                }
                .accessibilityLabel("Docs")
                .accessibilityIdentifier("docs")
                if let chat, let info = chat.info {
                    Menu {
                        Button("Rename", systemImage: "pencil") { renaming = info }
                        Button("Fork", systemImage: "arrow.triangle.branch") { session.fork(info.id, firstMessage: nil) }
                        if info.engine == .claude {
                            Button("Compact context", systemImage: "arrow.down.right.and.arrow.up.left") {
                                session.compact(info.id)
                            }
                            .disabled(info.state.isActive)
                        }
                        Button(info.archived ? "Unarchive" : "Archive", systemImage: "archivebox") {
                            session.setArchived(info.id, !info.archived)
                        }
                        Button("Delete", systemImage: "trash", role: .destructive) { deleting = info }
                    } label: {
                        Image(systemName: "ellipsis")
                            .font(.system(size: 19, weight: .medium))
                            .frame(width: 44, height: 44)
                    }
                    .accessibilityLabel("Conversation menu")
                    .accessibilityIdentifier("chat-menu")
                }
            }
            if let chat {
                UsageLine(bars: session.bars) { usageOpen = true }
                Transcript(chat: chat)
                DelegateJobsLine()
                if let info = chat.info, !info.queued.isEmpty { QueueList(conversation: info) }
                Composer(chat: chat, openContext: { reportOpen = true })
            } else {
                Spacer()
            }
        }
        .foregroundStyle(Style.primary)
        .background(Style.background.ignoresSafeArea())
        .onAppear { session.loadBars() }
        .fullScreenCover(isPresented: $usageOpen) {
            UsageView()
        }
        .sheet(isPresented: $reportOpen) {
            if let info = session.chat?.info {
                ContextReport(conversation: info, running: info.state.isActive) {
                    session.compact(info.id)
                    reportOpen = false
                }
            }
        }
        // The docs browser over the chat. Closing it returns to the same chat, which keeps its state.
        .sheet(isPresented: $docsOpen) {
            DocsScreen(config: model.settings.config(), onBack: { docsOpen = false })
        }
        .sheet(isPresented: $model.sideOpen) {
            SideChatSheet(id: id)
        }
        .modifier(ConversationDialogs(renaming: $renaming, deleting: $deleting))
        .fileViewer($model.previewURL)
        .environment(\.addQuote, { text in model.addQuote(id, ChatQuote(text: text)) })
        // "Add to chat" in the docs sheet brings the chat back.
        .onChange(of: model.quotes[id]?.count ?? 0) { old, new in
            if new > old { docsOpen = false }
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
                VStack(alignment: .leading, spacing: 24) {
                    if chat.entries.count > shown {
                        Button("Show earlier messages") { shown += 80 }
                            .font(.footnote)
                            .foregroundStyle(Style.secondary)
                            .frame(maxWidth: .infinity)
                    }
                    ForEach(chat.entries.suffix(shown)) { EntryView(conversation: chat.id, entry: $0) }
                    if !chat.statuses.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(Array(chat.statuses.enumerated()), id: \.offset) { StatusChip(text: $0.element) }
                        }
                    }
                    if !chat.partial.isEmpty {
                        MarkdownView(source: chat.partial).accessibilityIdentifier("partial")
                    }
                    if !chat.work.isEmpty {
                        WorkLogView(conversation: chat.id, items: chat.work.sorted { $0.key < $1.key }.map(\.value))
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
                    .accessibilityLabel("Scroll to bottom")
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
    let conversation: Int
    let entry: Entry

    var body: some View {
        if entry.role == .user {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(Array(entry.attachments.enumerated()), id: \.offset) { _, file in
                    SentAttachment(file: file)
                }
                if !entry.text.isEmpty {
                    Text(entry.text)
                        .font(.callout)
                        .textSelection(.enabled)
                        // On the text only: an identifier on the whole bubble would hide the attachments' own.
                        .accessibilityIdentifier("user-message")
                }
            }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .background(Style.bubble, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .padding(.leading, 40)
                .frame(maxWidth: .infinity, alignment: .trailing)
        } else {
            VStack(alignment: .leading, spacing: 8) {
                if !entry.work.isEmpty || entry.workDropped > 0 {
                    WorkLogView(conversation: conversation, items: entry.work, dropped: entry.workDropped)
                }
                if !entry.text.isEmpty { MarkdownView(source: entry.text, quotable: true) }
                ForEach(Array(entry.attachments.enumerated()), id: \.offset) { _, file in
                    SentAttachment(file: file)
                }
                if let error = entry.error {
                    StatusChip(text: error, color: Style.error)
                } else if entry.stopped {
                    StatusChip(text: "Stopped.")
                } else if !entry.ok {
                    StatusChip(text: "Failed.", color: Style.error)
                }
                if !entry.text.isEmpty { ReplyFooter(entry: entry) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// Under a finished reply: Copy (the raw Markdown) and the time the reply was made.
private struct ReplyFooter: View {
    let entry: Entry
    @State private var copied = false

    var body: some View {
        HStack(spacing: 12) {
            Button {
                UIPasteboard.general.string = entry.text
                copied = true
                Task {
                    try? await Task.sleep(for: .seconds(1.5))
                    copied = false
                }
            } label: {
                Label(copied ? "Copied" : "Copy", systemImage: copied ? "checkmark" : "doc.on.doc")
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("copy-reply")
            if entry.time > 0 {
                Text(Date(timeIntervalSince1970: Double(entry.time) / 1000)
                    .formatted(.dateTime.month(.abbreviated).day().hour().minute().locale(Locale(identifier: "en_US"))))
                    .monospacedDigit()
            }
        }
        .font(.caption)
        .foregroundStyle(Style.muted)
    }
}

/// A file of a sent message. Its local copy is fetched when the row appears; until then it is a card.
private struct SentAttachment: View {
    let file: Attachment

    @Environment(AppModel.self) private var model
    @State private var url: URL?

    var body: some View {
        AttachmentTile(name: file.name, size: file.size, fileURL: url, layout: .bubble, onOpen: {
            Task {
                let target: URL?
                if let url { target = url } else { target = await model.localFile(file) }
                url = target
                if let target { model.previewURL = target }
            }
        })
        .task(id: file.id) { url = await model.localFile(file) }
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
                Text("Running · \(max((now - (since ?? now)) / 1000, 0))s").monospacedDigit()
            }
            .font(.caption)
            .foregroundStyle(Style.secondary)
        }
    }
}

private struct DelegateJobsLine: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    @State private var jobs: [DelegateJob] = []
    @State private var now = Date()
    @State private var open = false

    var body: some View {
        VStack(spacing: 0) {
            if !jobs.isEmpty {
                Button(delegateSummary(jobs)) { open = true }
                    .font(.footnote)
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 6)
            }
        }
        .task(id: scenePhase) {
            guard scenePhase == .active else { return }
            while !Task.isCancelled {
                let loaded = (try? await model.session.delegateJobs()) ?? []
                guard !Task.isCancelled else { return }
                jobs = loaded
                now = Date()
                try? await Task.sleep(for: .seconds(3))
            }
        }
        .sheet(isPresented: $open) {
            NavigationStack {
                List {
                    if jobs.isEmpty { Text("No active jobs") }
                    ForEach(jobs) { job in
                        VStack(alignment: .leading) {
                            Text(job.task_id)
                            Text("\(job.agent) · \(job.state) · \(job.elapsed(now: now))")
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                .navigationTitle("Delegate agents")
                .toolbar { Button("Done") { open = false } }
            }
            .presentationDetents([.medium, .large])
        }
    }
}

/// Messages held until the running turn ends.
private struct QueueList: View {
    let conversation: Conversation
    @Environment(AppModel.self) private var model

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if conversation.queuePaused {
                Text("Queue paused").font(.caption).foregroundStyle(Style.secondary)
            }
            if conversation.queued.count > 3 {
                ScrollView { rows }.frame(height: 180)
            } else {
                rows
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 6)
    }

    private var rows: some View {
        VStack(spacing: 0) {
            ForEach(conversation.queued) { held in
                HStack(spacing: 12) {
                    Text(held.text.isEmpty ? held.attachments.map(\.name).joined(separator: ", ") : held.text)
                        .font(.footnote)
                        .lineLimit(2)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button("Send now") { model.session.queueAction(conversation.id, message: held.id, send: true) }
                    Button("Delete", role: .destructive) {
                        model.session.queueAction(conversation.id, message: held.id, send: false)
                    }
                }
                .font(.footnote.weight(.semibold))
                .buttonStyle(.borderless)
                .frame(minHeight: 44)
                .accessibilityIdentifier("queued-message")
                Hairline()
            }
        }
    }
}
