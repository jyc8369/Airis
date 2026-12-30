import AirisCore
@preconcurrency import UserNotifications

@MainActor
final class Notifications: NSObject, UNUserNotificationCenterDelegate {
    static let shared = Notifications()

    var onOpen: ((Int) -> Void)? {
        didSet {
            if let id = pending, let onOpen {
                pending = nil
                onOpen(id)
            }
        }
    }
    private var pending: Int?

    func install() {
        UNUserNotificationCenter.current().delegate = self
    }

    /// Asks once; iOS remembers the answer.
    static func ask() {
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in
            Task { @MainActor in Push.shared.refresh() }
        }
    }

    static func finished(_ conversation: Conversation, _ done: Done?) {
        let notice = finishedNotice(conversation, done)
        let content = UNMutableNotificationContent()
        content.title = notice.title
        content.body = notice.body
        content.sound = .default
        content.userInfo = ["conversation": conversation.id]
        let request = UNNotificationRequest(identifier: "conversation-\(conversation.id)", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request)
    }

    /// Removes the local notice and any pushed alert for the conversation.
    static func cancel(_ id: Int) {
        let center = UNUserNotificationCenter.current()
        center.removeDeliveredNotifications(withIdentifiers: ["conversation-\(id)"])
        // Looks the center up again inside the @Sendable closure instead of capturing it.
        center.getDeliveredNotifications { notes in
            let pushed = notes.filter { conversationID(in: $0.request.content.userInfo) == id }.map { $0.request.identifier }
            UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: pushed)
        }
    }

    // The completion-handler form on purpose: UIKit requires the handler on the main thread, which
    // the async form does not guarantee and crashes on.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter,
                                            didReceive response: UNNotificationResponse,
                                            withCompletionHandler completionHandler: @escaping () -> Void) {
        let id = conversationID(in: response.notification.request.content.userInfo)
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if let id {
                    if let onOpen = self.onOpen { onOpen(id) } else { self.pending = id }
                }
                completionHandler()
            }
        }
    }
}
