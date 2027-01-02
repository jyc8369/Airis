import Foundation
import Observation

/// Doubles up to five minutes; a network change or returning to the app dials at once anyway.
public func nextBackoff(_ seconds: Double) -> Double { min(seconds * 2, 300) }

public enum LinkState: Equatable, Sendable {
    case notConfigured, idle, connecting, online, offline, authFailed
}

/// Result of the API contract check. Until a check passes, nothing is read from the server.
public enum ApiStatus: Equatable, Sendable {
    case unchecked, ok, blocked(ApiMismatch)
}

/// The single owner of server state.
@MainActor @Observable
public final class RelaySession {
    public private(set) var conversations: [Conversation] = []
    public private(set) var listLoaded = false
    public private(set) var chat: ChatState?
    public private(set) var link = LinkState.notConfigured
    /// The server's API contract version against this app's. A mismatch blocks every request.
    public private(set) var apiStatus = ApiStatus.unchecked
    public private(set) var models: ModelCatalog = [:]
    /// A message to show once.
    public var notice: String?
    /// State of the subscription usage screen.
    public private(set) var usage = UsageState.loading
    /// Usage line on the conversation screen. nil means it has not been read yet.
    public private(set) var bars: [UsageBar]?

    public var anyRunning: Bool { conversations.contains { $0.state.isActive } }

    /// The mismatch to show, or nil when the server speaks this app's API contract.
    public var apiMismatch: ApiMismatch? {
        if case .blocked(let mismatch) = apiStatus { return mismatch }
        return nil
    }

    private var blocked: Bool { apiMismatch != nil }

    @ObservationIgnored public var onTurnFinished: (Conversation, Done?) -> Void = { _, _ in }
    /// Called after the list changes, with the conversations that are working.
    @ObservationIgnored public var onActiveChanged: (Set<Int>) -> Void = { _ in }

    @ObservationIgnored private var client: RelayAPI?
    @ObservationIgnored private var stream: Task<Void, Never>?
    @ObservationIgnored private var wanted = false
    @ObservationIgnored private var listEvents: [ServerEvent]?
    /// Bumped by `configure`; answers for an older server are dropped.
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var listTicket = 0
    @ObservationIgnored private var chatTicket = 0
    @ObservationIgnored private let retryBase: Double
    @ObservationIgnored private let now: () -> Int64
    @ObservationIgnored private let ping = 60

    public init(retryBase: Double = 1, now: @escaping () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }) {
        self.retryBase = retryBase
        self.now = now
    }

    public func configure(_ api: RelayAPI?) {
        generation += 1
        stream?.cancel()
        stream = nil
        listEvents = nil
        client = api
        conversations = []
        listLoaded = false
        chat = nil
        models = [:]
        notice = nil
        apiStatus = .unchecked
        link = api == nil ? .notConfigured : .idle
        activeChanged()
        restart()
    }

    /// Whether the event stream should be up.
    public func setWanted(_ on: Bool) {
        if on == wanted { return }
        wanted = on
        stream?.cancel()
        stream = nil
        restart()
    }

    /// Drop the current connection and dial again at once.
    public func reconnect() {
        stream?.cancel()
        stream = nil
        restart()
    }

    private func restart() {
        guard let api = client else { return }
        if !wanted {
            if link != .authFailed { link = .idle }
            return
        }
        if stream != nil { return }
        link = .connecting
        let generation = generation
        stream = Task { [weak self, ping, retryBase] in
            var wait = retryBase
            while !Task.isCancelled {
                do {
                    // Read nothing from the server before its API contract is known to match.
                    let health = try await api.health()
                    guard let self, !Task.isCancelled, generation == self.generation else { return }
                    if let mismatch = judgeApi(health.api) {
                        self.apiStatus = .blocked(mismatch)
                        self.link = .idle
                        return
                    }
                    self.apiStatus = .ok
                    for try await item in api.events(ping: ping) {
                        guard !Task.isCancelled, generation == self.generation else { return }
                        switch item {
                        case .open:
                            wait = retryBase
                            self.link = .online
                            self.reload()
                        case .event(let event):
                            self.handle(event)
                        }
                    }
                } catch let e as APIError {
                    guard let self, !Task.isCancelled else { return }
                    if e.status == 401 {
                        self.link = .authFailed
                        self.notice = e.message
                        return
                    }
                    // Too many streams or failed logins: the server asks for a pause of up to a minute.
                    if e.status == 429 { wait = max(wait, 60) }
                } catch {}
                if Task.isCancelled { return }
                self?.link = .offline
                try? await Task.sleep(for: .seconds(wait))
                wait = nextBackoff(wait)
            }
        }
    }

    private func handle(_ e: ServerEvent) {
        if e.body == .reset {
            reload()
            return
        }
        listEvents?.append(e)
        conversations.apply(e)
        if chat?.id == e.id {
            if e.body == .deleted { chat = nil } else { chat?.apply(e, now: now()) }
        }
        if case .done(let done) = e.body, let c = conversations.first(where: { $0.id == e.id }) {
            onTurnFinished(c, done)
        }
        activeChanged()
    }

    private func activeChanged() {
        onActiveChanged(conversations.activeIDs)
    }

    public func reload() {
        loadModels()
        loadList()
        loadChat()
    }

    /// Quiet on failure: without the list the pickers simply offer the default.
    public func loadModels() {
        guard let api = client, !blocked else { return }
        let generation = generation
        Task {
            guard let fetched = try? await api.models(), generation == self.generation else { return }
            models = fetched
        }
    }

    /// Read when the usage screen opens, on refresh, and when the app comes back. Never polled.
    public func loadUsage(refresh: Bool) {
        guard let api = client else {
            usage = .failed("Set the server address first.")
            return
        }
        if blocked { return }
        let generation = generation
        usage = .loading
        Task {
            let next: UsageState
            do {
                next = .ready(usageCards(try await api.usage(refresh: refresh)))
            } catch is CancellationError {
                return
            } catch {
                next = usageFailure(error)
            }
            guard generation == self.generation else { return }
            usage = next
        }
    }

    /// Shown on the chat screen. Read when a chat opens, never polled. Failure shows "–" for each engine.
    public func loadBars() {
        guard let api = client, !blocked else { return }
        let generation = generation
        Task {
            let next: [UsageBar]
            do {
                next = usageBars(try await api.usage(refresh: false))
            } catch is CancellationError {
                return
            } catch {
                next = placeholderBars()
            }
            guard generation == self.generation else { return }
            bars = next
        }
    }

    private func loadList() {
        listTicket += 1
        let ticket = listTicket
        listEvents = []
        request { api, current in
            defer { if ticket == self.listTicket { self.listEvents = nil } }
            var list = try await api.list()
            guard current(), ticket == self.listTicket else { return }
            let active = self.conversations.activeIDs
            for event in self.listEvents ?? [] { list.apply(event) }
            self.conversations = list
            self.listLoaded = true
            // Ends that arrived as `done` events were reported already and are not in `active`.
            for c in finished(active, in: list) { self.onTurnFinished(c, nil) }
            self.activeChanged()
        }
    }

    private func loadChat(retries: Int = 3) {
        guard let id = chat?.id else { return }
        chatTicket += 1
        let ticket = chatTicket
        chat?.startLoading()
        // Without a snapshot the chat would only buffer events, so a failed fetch is tried again.
        request(onFailure: {
            if retries > 0 {
                Task {
                    try? await Task.sleep(for: .seconds(self.retryBase * 2))
                    if ticket == self.chatTicket { self.loadChat(retries: retries - 1) }
                }
            }
        }) { api, current in
            do {
                let snapshot = try await api.history(id)
                if current(), ticket == self.chatTicket { self.chat?.load(snapshot, now: self.now()) }
            } catch let e as APIError where e.status == 404 {
                if current(), ticket == self.chatTicket {
                    self.chat = nil
                    self.conversations.removeAll { $0.id == id }
                }
                throw e
            }
        }
    }

    public func open(_ id: Int) {
        if chat?.id != id {
            chat = ChatState(id: id, info: conversations.first { $0.id == id })
        }
        loadChat()
    }

    public func close() {
        chatTicket += 1
        chat = nil
    }

    public func create(engine: Engine, model: String?, effort: String?) {
        request { api, current in
            let c = try await api.create(engine: engine, model: model, effort: effort)
            guard current() else { return }
            self.conversations.upsert(c)
            self.open(c.id)
        }
    }

    /// `result` is told whether the server accepted the message, so the draft can be restored.
    /// Files are uploaded first; the message then names them.
    public func send(_ id: Int, _ text: String, files: [OutgoingFile] = [], result: @escaping (Bool) -> Void = { _ in }) {
        if client == nil || blocked { return result(false) }
        let previous = conversations.first { $0.id == id }?.state
        // While a turn runs, the message waits its turn in the server's queue.
        let queue = previous?.isActive == true
        // Marked before the request so that leaving the app right away still keeps watching.
        if let previous, !previous.isActive { setState(id, .queued) }
        request(onFailure: {
            if let previous, !previous.isActive { self.setState(id, previous) }
            result(false)
        }) { api, current in
            var ids: [String] = []
            for file in files {
                ids.append(try await api.upload(name: file.name, data: file.data).id)
            }
            try await api.send(id, text: text, attachments: ids, queue: queue)
            result(true)
            if current(), self.link != .online { self.reload() }
        }
    }

    /// Forks the conversation and opens the new one. `firstMessage`, when given, is sent to the fork.
    /// `result` is told whether the fork was made, so the caller can restore what the user typed.
    public func fork(_ id: Int, firstMessage: String?, result: @escaping (Bool) -> Void = { _ in }) {
        request(onFailure: { result(false) }) { api, current in
            let c = try await api.fork(id, title: nil)
            guard current() else { return }
            self.conversations.upsert(c)
            self.open(c.id)
            result(true)
            if let firstMessage, !firstMessage.isEmpty {
                self.send(c.id, firstMessage)
            }
        }
    }

    /// Answers one side question. Throws so the side chat can show the error on its own turn.
    public func sideAnswer(_ id: Int, text: String, history: [SideExchange]) async throws -> String {
        guard let api = client else { throw APIError(status: 0, message: "Set the server address first.") }
        if blocked { throw APIError(status: 0, message: "The server and API version do not match, so it cannot be used.") }
        return try await api.btw(id, text: text, history: history)
    }

    /// Changes the title. Blank titles are not sent.
    public func rename(_ id: Int, to title: String) {
        let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return }
        request { api, current in
            let c = try await api.update(id, title: trimmed, archived: nil)
            guard current() else { return }
            self.applyChanged(c)
        }
    }

    public func setArchived(_ id: Int, _ archived: Bool) {
        request { api, current in
            let c = try await api.update(id, title: nil, archived: archived)
            guard current() else { return }
            self.applyChanged(c)
        }
    }

    /// Asks the server to compact. The server answers 409 while the conversation is working.
    public func compact(_ id: Int) {
        request { api, current in
            try await api.compact(id)
            if current(), self.link != .online { self.reload() }
        }
    }

    public func delegateJobs() async throws -> [DelegateJob] {
        guard !blocked, let client else { return [] }
        return try await client.delegateJobs()
    }

    /// Sends a held message now, or removes it.
    public func queueAction(_ id: Int, message: String, send: Bool) {
        request { api, current in
            try await api.queueAction(id, message: message, send: send)
            if current() { self.reload() }
        }
    }

    public func workDetail(_ id: Int, item: String) async throws -> WorkDetail {
        guard !blocked, let client else { throw APIError(status: 0, message: "The server is unavailable.") }
        return try await client.workDetail(id, item: item)
    }

    /// Every dashboard. One whose revision did not change is taken from `previous` instead of being read again.
    public func dashboards(previous: [Dashboard]) async throws -> [Dashboard] {
        guard !blocked, let client else { throw APIError(status: 0, message: "The server is unavailable.") }
        var out: [Dashboard] = []
        for summary in try await client.dashboards() {
            if let same = previous.first(where: { $0.id == summary.id && $0.rev == summary.rev }) {
                out.append(same)
            } else {
                out.append(try await client.dashboard(summary.id))
            }
        }
        return out
    }

    /// Bytes of a file in a message. Throws instead of showing a notice: the caller shows a plain card.
    public func attachmentData(_ id: String) async throws -> Data {
        guard let api = client else { throw APIError(status: 0, message: "Set the server address first.") }
        if blocked { throw APIError(status: 0, message: "The server and API version do not match, so it cannot be used.") }
        return try await api.attachment(id)
    }

    private func applyChanged(_ c: Conversation) {
        conversations.upsert(c)
        if var open = chat, open.id == c.id {
            open.info = c
            chat = open
        }
    }

    private func setState(_ id: Int, _ state: RunState) {
        conversations.setState(id, state)
        if var open = chat, open.id == id {
            // Edited as a copy: reading `chat` while writing into it is an exclusivity crash.
            open.info?.state = state
            open.runningSince = state.isActive ? open.runningSince ?? now() : nil
            chat = open
        }
        activeChanged()
    }

    public func interrupt(_ id: Int) {
        request { api, current in
            try await api.interrupt(id)
            if current(), self.link != .online { self.reload() }
        }
    }

    public func switchEngine(_ id: Int, engine: Engine, model: String?, effort: String?) {
        request { api, current in
            _ = try await api.switchEngine(id, engine: engine, model: model, effort: effort)
            if current() { self.reload() }
        }
    }

    public func delete(_ id: Int) {
        request { api, current in
            try await api.delete(id)
            guard current() else { return }
            self.conversations.removeAll { $0.id == id }
            if self.chat?.id == id { self.chat = nil }
            self.activeChanged()
        }
    }

    /// `block` gets a check that tells it whether the server is still the same one.
    private func request(onFailure: @escaping () -> Void = {},
                         _ block: @escaping @MainActor (RelayAPI, () -> Bool) async throws -> Void) {
        guard let api = client, !blocked else { return }
        let generation = generation
        Task {
            do {
                try await block(api) { generation == self.generation }
            } catch {
                guard generation == self.generation, !(error is CancellationError) else { return }
                notice = describe(error)
                if (error as? APIError)?.status == 401 { link = .authFailed }
                onFailure()
            }
        }
    }
}
