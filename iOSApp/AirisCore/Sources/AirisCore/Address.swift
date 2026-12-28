import Foundation

/// Server address policy: cleartext http only inside Tailscale (100.64.0.0/10), https everywhere else.
/// The token goes to whatever passes here, so this is checked in code and not left to ATS alone.
public enum ServerAddress {
    public static let example = "http://100.64.0.1:8788"

    public struct Rejected: Error, Equatable {
        public let reason: String
    }

    public static func parse(_ input: String) -> Result<URL, Rejected> {
        var text = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.isEmpty { return .failure(Rejected(reason: "서버 주소를 입력하세요.")) }
        if !text.contains("://") { text = "http://" + text }
        let malformed = Rejected(reason: "주소 형식이 올바르지 않습니다.")
        // Backslashes and percent escapes are read differently by different parsers.
        guard !text.contains("\\"), !text.contains("%"), !text.contains(" "),
              let parts = URLComponents(string: text),
              let scheme = parts.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = parts.host?.lowercased(), !host.isEmpty
        else { return .failure(malformed) }
        if let port = parts.port, !(1...65535).contains(port) { return .failure(malformed) }
        if parts.user != nil || parts.password != nil || !(parts.path.isEmpty || parts.path == "/")
            || parts.query != nil || parts.fragment != nil {
            return .failure(Rejected(reason: "주소에는 호스트와 포트만 넣으세요."))
        }
        if scheme == "http" && !isTailscale(host) {
            return .failure(Rejected(reason: "암호화되지 않은 http는 Tailscale 주소(100.64.0.0/10)에만 쓸 수 있습니다. 다른 주소는 https를 쓰세요."))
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
