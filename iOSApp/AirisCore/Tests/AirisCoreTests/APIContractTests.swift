import Foundation
import XCTest
@testable import AirisCore

final class APIContractTests: XCTestCase {
    func testMatchingVersionPasses() {
        XCTAssertNil(judgeApi("0.1"))
        XCTAssertNil(judgeApi(" 0.1 "))
    }

    func testOlderServerMeansUpdateTheServer() {
        XCTAssertEqual(judgeApi("0.0"), ApiMismatch(serverApi: "0.0", side: .serverOlder))
        XCTAssertEqual(judgeApi("0.0.9"), ApiMismatch(serverApi: "0.0.9", side: .serverOlder))
    }

    func testNewerServerMeansUpdateTheApp() {
        XCTAssertEqual(judgeApi("0.2"), ApiMismatch(serverApi: "0.2", side: .appOlder))
        XCTAssertEqual(judgeApi("1.0"), ApiMismatch(serverApi: "1.0", side: .appOlder))
    }

    func testMissingFieldIsAMismatchWithoutDirection() {
        XCTAssertEqual(judgeApi(nil), ApiMismatch(serverApi: nil, side: .unknown))
        XCTAssertEqual(judgeApi("  "), ApiMismatch(serverApi: nil, side: .unknown))
    }

    func testUnreadableOrEqualNumbersAreAMismatchWithoutDirection() {
        XCTAssertEqual(judgeApi("beta"), ApiMismatch(serverApi: "beta", side: .unknown))
        XCTAssertEqual(judgeApi("0.1.0"), ApiMismatch(serverApi: "0.1.0", side: .unknown))
    }

    func testComparisonIsNumericPerPart() {
        XCTAssertEqual(compareApiVersions("0.9", "0.10"), .orderedAscending)
        XCTAssertEqual(compareApiVersions("1.0", "0.99"), .orderedDescending)
        XCTAssertEqual(compareApiVersions("0.1", "0.1.0"), .orderedSame)
        XCTAssertNil(compareApiVersions("x", "0.1"))
    }

    func testPopupTextNamesBothVersionsAndTheSideToUpdate() {
        let text = apiBlockText(ApiMismatch(serverApi: "0.2", side: .appOlder))
        XCTAssertEqual(text, "The app and server API versions do not match, so this app cannot be used.\n\nApp API version: 0.1\nServer API version: 0.2\n\nUpdate the app.")
        let missing = apiBlockText(ApiMismatch(serverApi: nil, side: .unknown))
        XCTAssertTrue(missing.contains("Server API version: unknown"))
        XCTAssertTrue(missing.hasSuffix("The server may be an older version."))
    }
}
