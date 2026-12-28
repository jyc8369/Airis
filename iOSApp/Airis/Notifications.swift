import AirisCore
import UserNotifications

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
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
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

    static func cancel(_ id: Int) {
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: ["conversation-\(id)"])
    }

    // The completion-handler form on purpose: UIKit requires the handler on the main thread, which
    // the async form does not guarantee and crashes on.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter,
                                            didReceive response: UNNotificationResponse,
                                            withCompletionHandler completionHandler: @escaping () -> Void) {
        let id = response.notification.request.content.userInfo["conversation"] as? Int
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
