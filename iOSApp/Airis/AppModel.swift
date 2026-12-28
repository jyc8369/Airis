import AirisCore
import Network
import Observation
import UIKit

@MainActor @Observable
final class AppModel {
    let session = RelaySession()
    let settings = Settings()

    /// Unsent text per conversation.
    var drafts: [Int: String] = [:]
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
        // Tailscale or Wi-Fi coming back: do not sit out a long backoff.
        monitor.pathUpdateHandler = { [weak self] path in
            guard path.status == .satisfied else { return }
            Task { @MainActor in
                if self?.session.link == .offline { self?.session.reconnect() }
            }
        }
        monitor.start(queue: .global(qos: .utility))
    }

    /// (Re)applies the stored server and token.
    func connect() {
        path = []
        drafts = [:]
        session.configure(settings.config().map(RelayClient.init))
        session.setWanted(!inBackground)
    }

    func send(_ id: Int) {
        let text = (drafts[id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return }
        Notifications.ask()
        drafts[id] = ""
        session.send(id, text) { [weak self] accepted in
            guard let self, !accepted, (drafts[id] ?? "").isEmpty else { return }
            drafts[id] = text
        }
    }

    func enteredForeground() {
        inBackground = false
        endBackgroundTask()
        BackgroundRefresh.cancel()
        session.setWanted(true)
        // The socket rarely survives suspension, so dial again and reload.
        session.reconnect()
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
        if UIApplication.shared.applicationState != .active {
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
