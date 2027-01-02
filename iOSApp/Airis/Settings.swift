import AirisCore
import Foundation
import Security
import WidgetKit

@MainActor
final class Settings {
    private let key = "server-address"
    private let shared = UserDefaults(suiteName: "group.jyc8369.airis")
    #if DEBUG
    /// Used by UI tests; kept in memory only, and dropped as soon as settings are saved or removed.
    private var injected: String? = ProcessInfo.processInfo.environment["AIRIS_TEST_SERVER"]
    #endif

    init() {
        shareAddress(UserDefaults.standard.string(forKey: key))
        // Builds before 1.1 kept a token in the Keychain. It is no longer used, so remove it.
        SecItemDelete([kSecClass as String: kSecClassGenericPassword,
                       kSecAttrService as String: "jyc8369.airis.app",
                       kSecAttrAccount as String: "relay-token"] as CFDictionary)
    }

    var address: String {
        #if DEBUG
        if let injected { return injected }
        #endif
        return UserDefaults.standard.string(forKey: key) ?? ""
    }

    /// Nil until the address passes the policy.
    func config() -> ServerConfig? {
        guard case .success(let url) = ServerAddress.parse(address) else { return nil }
        return ServerConfig(baseURL: url)
    }

    func save(address: String) {
        #if DEBUG
        injected = nil
        #endif
        UserDefaults.standard.set(address, forKey: key)
        shareAddress(address)
    }

    private func shareAddress(_ address: String?) {
        guard shared?.string(forKey: key) != address else { return }
        shared?.removeObject(forKey: "widget-usage")
        shared?.set(address, forKey: key)
        WidgetCenter.shared.reloadAllTimelines()
    }

    func clear() {
        #if DEBUG
        injected = nil
        #endif
        UserDefaults.standard.removeObject(forKey: key)
        shareAddress(nil)
    }
}
