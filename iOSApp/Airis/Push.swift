import AirisCore
import Foundation
import Observation
import UIKit
import UserNotifications

/// Remote push (APNs). The server sends a "turn finished" alert, so it arrives when the app is closed.
/// The device token is registered with the server it came from; a change of server or token moves it.
@MainActor @Observable
final class Push {
    static let shared = Push()

    /// Development builds use the APNs sandbox. TestFlight and App Store builds do not.
    /// Matches `APS_ENVIRONMENT` in Config/Airis.xcconfig.
    static let sandbox: Bool = {
        #if DEBUG
        return true
        #else
        return false
        #endif
    }()

    private(set) var state: PushState = .noServer
    @ObservationIgnored private let storeKey = "push-registration"
    @ObservationIgnored private var server: ServerConfig?
    @ObservationIgnored private var token: String?
    @ObservationIgnored private var registered: PushRegistration?
    @ObservationIgnored private var permission: PushPermission = .notAsked
    @ObservationIgnored private var serverApns: Bool?
    @ObservationIgnored private var error: String?
    @ObservationIgnored private var work: Task<Void, Never>?

    private init() {
        if let data = UserDefaults.standard.data(forKey: storeKey) {
            registered = try? JSONDecoder().decode(PushRegistration.self, from: data)
        }
    }

    /// True while the server holds this device's token, so iOS delivers the push and the local notice is not needed.
    var isRegistered: Bool {
        if case .registered = state { return true }
        return false
    }

    /// Reads the permission and asks iOS for a token when it is allowed. Called at launch, on foreground, and after the prompt.
    func refresh() {
        UNUserNotificationCenter.current().getNotificationSettings { settings in
            let status = settings.authorizationStatus
            Task { @MainActor in
                switch status {
                case .authorized, .provisional, .ephemeral:
                    self.permission = .allowed
                    UIApplication.shared.registerForRemoteNotifications()
                case .denied:
                    self.permission = .denied
                default:
                    self.permission = .notAsked
                }
                self.publish()
            }
        }
    }

    func serverChanged(_ config: ServerConfig?) {
        server = config
        sync()
    }

    func received(token data: Data) {
        token = pushTokenHex(data)
        error = nil
        sync()
    }

    func failed(_ failure: Error) {
        error = failure.localizedDescription
        publish()
    }

    /// Runs the syncs one after another, so a later server or token never races an earlier registration.
    private func sync() {
        let previous = work
        let server = server
        let token = token
        work = Task {
            await previous?.value
            await self.run(server: server, token: token)
        }
    }

    private func run(server: ServerConfig?, token: String?) async {
        var wanted: PushRegistration?
        if let server {
            serverApns = (try? await RelayClient(server).pushStatus())?.apns
            // Without a token there is nothing to register. Keep what is stored; do not unregister it.
            guard let token else {
                publish()
                return
            }
            if serverApns != false {
                wanted = PushRegistration(server: server.baseURL.absoluteString, token: token, sandbox: Self.sandbox)
            }
        } else {
            serverApns = nil
        }
        let api: (String) -> PushAPI? = { text in
            guard let url = URL(string: text) else { return nil }
            return RelayClient(ServerConfig(baseURL: url))
        }
        let kept = await syncPush(wanted: wanted, stored: registered, api: api)
        if kept != registered {
            registered = kept
            if let kept, let data = try? JSONEncoder().encode(kept) {
                UserDefaults.standard.set(data, forKey: storeKey)
            } else {
                UserDefaults.standard.removeObject(forKey: storeKey)
            }
        }
        error = wanted != nil && kept != wanted ? "Could not register with the server" : nil
        publish()
    }

    private func publish() {
        state = pushState(hasServer: server != nil, permission: permission, serverApns: serverApns,
                          hasToken: token != nil, registered: registered != nil, sandbox: Self.sandbox,
                          error: error)
    }
}

/// Receives the APNs token callbacks, which only an application delegate gets.
@MainActor
final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken deviceToken: Data) {
        Push.shared.received(token: deviceToken)
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: Error) {
        Push.shared.failed(error)
    }
}
