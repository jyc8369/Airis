import XCTest
@testable import AirisCore

final class AddressTests: XCTestCase {
    private func ok(_ s: String) -> String? {
        if case .success(let url) = ServerAddress.parse(s) { return url.absoluteString }
        return nil
    }

    func testAccepted() {
        XCTAssertEqual(ok("http://100.64.0.1:8788"), "http://100.64.0.1:8788")
        XCTAssertEqual(ok(" 100.127.255.254:8788/ "), "http://100.127.255.254:8788")
        XCTAssertEqual(ok("HTTP://100.64.0.1:80"), "http://100.64.0.1")
        XCTAssertEqual(ok("https://relay.example.com"), "https://relay.example.com")
        XCTAssertEqual(ok("https://192.0.2.1:8443"), "https://192.0.2.1:8443")
    }

    func testCleartextOutsideTailscaleIsRefused() {
        for s in ["http://100.63.255.255", "http://100.128.0.1", "http://192.168.0.2:8788", "http://127.0.0.1:8788",
                  "http://relay.example.com", "relay.example.com", "http://100.64.0.1.example.com",
                  "http://100.064.0.1", "http://100.64.1", "http://[::1]:8788"] {
            XCTAssertNil(ok(s), s)
        }
    }

    func testExtraPartsAreRefused() {
        for s in ["", "   ", "ftp://100.64.0.1", "http://user@100.64.0.1", "http://100.64.0.1@example.com",
                  "http://100.64.0.1/path", "http://100.64.0.1?a=1", "http://100.64.0.1#x",
                  "http://100.64.0.1\\@example.com", "http://100.64.0.1:99999", "https://exa mple.com"] {
            XCTAssertNil(ok(s), s)
        }
    }

    func testTokenNeverPrints() {
        let config = ServerConfig(baseURL: URL(string: "http://100.64.0.1:8788")!, token: "SECRET")
        var dumped = ""
        dump(config, to: &dumped)
        XCTAssertFalse("\(config) \(String(reflecting: config)) \(dumped)".contains("SECRET"))
        XCTAssertTrue(ServerConfig.isValidToken("abc-123"))
        XCTAssertFalse(ServerConfig.isValidToken("a b"))
        XCTAssertFalse(ServerConfig.isValidToken("토큰"))
        XCTAssertFalse(ServerConfig.isValidToken(""))
    }
}
