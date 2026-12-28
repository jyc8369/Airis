import AirisCore
import Foundation
import Security

/// The token lives only in the Keychain. This device only, and readable after the first unlock so
/// that a background refresh on a locked phone can use it.
enum TokenStore {
    private static var query: [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: "jyc8369.airis.app",
         kSecAttrAccount as String: "relay-token"]
    }

    static func read() -> String? {
        var q = query
        q[kSecReturnData as String] = true
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let data = out as? Data else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func write(_ token: String) -> Bool {
        delete()
        var q = query
        q[kSecValueData as String] = Data(token.utf8)
        q[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        return SecItemAdd(q as CFDictionary, nil) == errSecSuccess
    }

    static func delete() {
        SecItemDelete(query as CFDictionary)
    }
}

@MainActor
final class Settings {
    private let key = "server-address"
    #if DEBUG
    /// Used by UI tests; kept in memory only, and dropped as soon as settings are saved or removed.
    private var injected: (address: String, token: String)? = {
        let env = ProcessInfo.processInfo.environment
        guard let server = env["AIRIS_TEST_SERVER"], let token = env["AIRIS_TEST_TOKEN"] else { return nil }
        return (server, token)
    }()
    #endif

    var address: String {
        #if DEBUG
        if let injected { return injected.address }
        #endif
        return UserDefaults.standard.string(forKey: key) ?? ""
    }

    var token: String? {
        #if DEBUG
        if let injected { return injected.token }
        #endif
        return TokenStore.read()
    }

    /// Nil until both are there and the address passes the policy.
    func config() -> ServerConfig? {
        guard let token, ServerConfig.isValidToken(token),
              case .success(let url) = ServerAddress.parse(address) else { return nil }
        return ServerConfig(baseURL: url, token: token)
    }

    func save(_ config: (address: String, token: String)) -> Bool {
        #if DEBUG
        injected = nil
        #endif
        guard TokenStore.write(config.token) else { return false }
        UserDefaults.standard.set(config.address, forKey: key)
        return true
    }

    func clear() {
        #if DEBUG
        injected = nil
        #endif
        TokenStore.delete()
        UserDefaults.standard.removeObject(forKey: key)
    }
}
