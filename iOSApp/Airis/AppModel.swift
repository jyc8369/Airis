import AirisCore
import Network
import Observation
import UIKit

/// The top-level tabs. They keep their state while the other is shown.
enum AppTab: Hashable, CaseIterable {
    case chat, docs, agents, dashboard

    var title: String { rawValue.capitalized }

    var icon: String {
        switch self {
        case .chat: "bubble.left.and.bubble.right"
        case .docs: "doc.text"
        case .agents: "person.2"
        case .dashboard: "square.grid.2x2"
        }
    }
}

@MainActor @Observable
final class AppModel {
    let session = RelaySession()
    let settings = Settings()
    var tab = AppTab.chat
    /// Side chats per conversation (memory only), and whether the side chat sheet is open.
    var sideChats: [Int: SideChats] = [:]
    var sideOpen = false

    /// Unsent text per conversation.
    var drafts: [Int: String] = [:]
    /// Files picked for the next message, per conversation. Not sent yet.
    var attachments: [Int: [OutgoingFile]] = [:]
    /// Passages picked with "Add to chat", per conversation.
    var quotes: [Int: [ChatQuote]] = [:]
    /// The file QuickLook shows, when the user opens an attachment.
    var previewURL: URL?
    var settingsOpen = false
    /// The open conversation, driven by the navigation stack.
    var path: [Int] = [] {
        didSet {
            guard path != oldValue else { return }
            if let id = path.last {
                session.open(id)
                Notifications.cancel(id)
            } else {
                session.close()
            }
        }
    }

    @ObservationIgnored private var backgroundTask = UIBackgroundTaskIdentifier.invalid
    @ObservationIgnored private var inBackground = false
    @ObservationIgnored private let monitor = NWPathMonitor()

    init() {
        session.onTurnFinished = { [weak self] conversation, done in
            self?.turnFinished(conversation, done)
        }
        session.onActiveChanged = { [weak self] active in
            self?.activeChanged(active)
        }
        Notifications.shared.onOpen = { [weak self] id in
            self?.settingsOpen = false
            self?.path = [id]
        }
        Notifications.shared.install()
        connect()
        Push.shared.refresh()
        // Tailscale or Wi-Fi coming back: do not sit out a long backoff.
        monitor.pathUpdateHandler = { [weak self] path in
            guard path.status == .satisfied else { return }
            Task { @MainActor in
                if self?.session.link == .offline { self?.session.reconnect() }
            }
        }
        monitor.start(queue: .global(qos: .utility))
    }

    /// (Re)applies the stored server.
    func connect() {
        path = []
        drafts = [:]
        quotes = [:]
        session.configure(settings.config().map(RelayClient.init))
        Push.shared.serverChanged(settings.config())
        session.setWanted(!inBackground)
    }

    func addQuote(_ id: Int, _ quote: ChatQuote) {
        quotes[id, default: []].append(quote)
        tab = .chat
    }

    func send(_ id: Int) {
        let text = (drafts[id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let files = attachments[id] ?? []
        let picked = quotes[id] ?? []
        if text.isEmpty && files.isEmpty && picked.isEmpty { return }
        // "/btw" and "/fork" are commands, not messages. Like the desktop, they are not sent when files are attached.
        if files.isEmpty, picked.isEmpty, let command = parseSlash(text) {
            drafts[id] = ""
            switch command {
            case .btw(let question):
                runSide(id, question: question)
            case .fork(let first):
                session.fork(id, firstMessage: first) { [weak self] made in
                    guard let self, !made else { return }
                    // Like the desktop: the typed text comes back when the fork fails.
                    if (drafts[id] ?? "").isEmpty { drafts[id] = text }
                }
            }
            return
        }
        // The command is not a message: it asks the server to compact. Only Claude can compact.
        if text == "/compact" && files.isEmpty && picked.isEmpty, let c = session.conversations.first(where: { $0.id == id }),
           canCompact(c.engine, running: c.state.isActive) {
            drafts[id] = ""
            session.compact(id)
            return
        }
        Notifications.ask()
        drafts[id] = ""
        attachments[id] = []
        quotes[id] = []
        session.send(id, composeMessage(picked, text), files: files) { [weak self] accepted in
            guard let self, !accepted else { return }
            if (quotes[id] ?? []).isEmpty { quotes[id] = picked }
            if (drafts[id] ?? "").isEmpty { drafts[id] = text }
            if (attachments[id] ?? []).isEmpty { attachments[id] = files }
        }
    }

    /// Opens the side chat sheet. With a question, it is asked on the active side chat (or a new one).
    /// Without one, a new empty side chat is opened.
    func runSide(_ id: Int, question: String?) {
        var chats = sideChats[id] ?? SideChats()
        sideOpen = true
        guard let question, !question.isEmpty else {
            chats.newTab()
            sideChats[id] = chats
            return
        }
        let (tab, turn) = chats.ask(question)
        let history = chats.history(tab: tab)
        sideChats[id] = chats
        Task {
            var answer: String?
            var failure: String?
            do {
                answer = try await session.sideAnswer(id, text: question, history: history)
            } catch {
                failure = describe(error)
            }
            sideChats[id]?.settle(tab: tab, turn: turn, answer: answer, error: failure)
        }
    }

    /// Adds files to the next message. Over the limits, nothing is added and the user is told why.
    func addAttachments(_ id: Int, _ new: [OutgoingFile]) {
        let all = (attachments[id] ?? []) + new
        if let problem = attachmentProblem(count: all.count, bytes: all.map { $0.data.count }) {
            session.notice = problem
            return
        }
        for file in new { try? AttachmentFiles.storePicked(file) }
        attachments[id] = all
    }

    /// The local copy of a received file, downloaded once and kept. Nil when it cannot be had
    /// (no id from an older server, or the download failed); the caller then shows a plain card.
    func localFile(_ file: Attachment) async -> URL? {
        guard let id = file.id, !id.isEmpty else { return nil }
        let url = AttachmentFiles.receivedPath(id: id, name: file.name)
        if FileManager.default.fileExists(atPath: url.path) { return url }
        guard let data = try? await session.attachmentData(id) else { return nil }
        do {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try data.write(to: url, options: .atomic)
            return url
        } catch {
            return nil
        }
    }

    func removeAttachment(_ id: Int, at index: Int) {
        guard var files = attachments[id], files.indices.contains(index) else { return }
        files.remove(at: index)
        attachments[id] = files
    }

    func enteredForeground() {
        inBackground = false
        endBackgroundTask()
        BackgroundRefresh.cancel()
        session.setWanted(true)
        // The socket rarely survives suspension, so dial again and reload.
        session.reconnect()
        Push.shared.refresh()
        if let id = path.last { Notifications.cancel(id) }
    }

    /// iOS allows only a short while here. Keep listening while something is working, then give up.
    func enteredBackground() {
        inBackground = true
        guard session.anyRunning else {
            session.setWanted(false)
            return
        }
        BackgroundRefresh.watched = session.conversations.activeIDs
        BackgroundRefresh.schedule()
        endBackgroundTask()
        backgroundTask = UIApplication.shared.beginBackgroundTask(withName: "airis.turn") { [weak self] in
            MainActor.assumeIsolated {
                self?.session.setWanted(false)
                self?.endBackgroundTask()
            }
        }
    }

    private func turnFinished(_ conversation: Conversation, _ done: Done?) {
        // With messages still held to run, the work is not over yet.
        if done != nil && !conversation.queued.isEmpty && !conversation.queuePaused { return }
        // A registered push already says this, so the local notice would show twice.
        if UIApplication.shared.applicationState != .active && !Push.shared.isRegistered {
            Notifications.finished(conversation, done)
        }
    }

    private func activeChanged(_ active: Set<Int>) {
        // An empty list before the first load says nothing.
        guard session.listLoaded || !active.isEmpty else { return }
        BackgroundRefresh.watched = active
        if inBackground && active.isEmpty && backgroundTask != .invalid {
            // A message added to a running turn can start a follow-up a few seconds after `done`.
            Task {
                try? await Task.sleep(for: .seconds(8))
                if inBackground && !session.anyRunning {
                    BackgroundRefresh.cancel()
                    session.setWanted(false)
                    endBackgroundTask()
                }
            }
        }
    }

    private func endBackgroundTask() {
        if backgroundTask == .invalid { return }
        UIApplication.shared.endBackgroundTask(backgroundTask)
        backgroundTask = .invalid
    }
}
