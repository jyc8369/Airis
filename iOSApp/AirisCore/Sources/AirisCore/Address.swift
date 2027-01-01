import Foundation

/// Server address policy: cleartext http only inside Tailscale (100.64.0.0/10), https everywhere else.
/// Requests go to whatever passes here, so this is checked in code and not left to ATS alone.
public enum ServerAddress {
    public static let example = "http://100.64.0.1:8788"

    public struct Rejected: Error, Equatable {
        public let reason: String
    }

    public static func parse(_ input: String) -> Result<URL, Rejected> {
        var text = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return .failure(Rejected(reason: "Enter the server address.")) }
        if !text.contains("://") { text = "http://" + text }
        let malformed = Rejected(reason: "The address format is not valid.")
        // Backslashes and percent escapes are read differently by different parsers.
        guard !text.contains("\\"), !text.contains("%"), !text.contains(" "),
              let parts = URLComponents(string: text),
              let scheme = parts.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = parts.host?.lowercased(), !host.isEmpty
        else { return .failure(malformed) }
        if let port = parts.port, !(1...65535).contains(port) { return .failure(malformed) }
        if parts.user != nil || parts.password != nil || !(parts.path.isEmpty || parts.path == "/")
            || parts.query != nil || parts.fragment != nil {
            return .failure(Rejected(reason: "Enter only a host and port in the address."))
        }
        if scheme == "http" && !isTailscale(host) {
            return .failure(Rejected(reason: "Unencrypted http can be used only with a Tailscale address (100.64.0.0/10). Other addresses must use https."))
        }
        var clean = URLComponents()
        clean.scheme = scheme
        clean.host = host
        if parts.port != (scheme == "http" ? 80 : 443) { clean.port = parts.port }
        guard let url = clean.url, url.host()?.isEmpty == false else { return .failure(malformed) }
        return .success(url)
    }

    public static func isTailscale(_ host: String) -> Bool {
        let parts = host.split(separator: ".", omittingEmptySubsequences: false)
        if parts.count != 4 { return false }
        var numbers: [Int] = []
        for part in parts {
            // Only the canonical decimal form: "0144" or "0x64" would be read differently elsewhere.
            guard let n = Int(part), (0...255).contains(n), String(n) == part else { return false }
            numbers.append(n)
        }
        return numbers[0] == 100 && (64...127).contains(numbers[1])
    }
}
