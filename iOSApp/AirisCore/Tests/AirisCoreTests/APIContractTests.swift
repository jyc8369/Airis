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
        XCTAssertEqual(text, "앱과 서버의 API 버전이 맞지 않아 이 앱을 사용할 수 없습니다.\n\n앱 API 버전: 0.1\n서버 API 버전: 0.2\n\n앱을 업데이트하세요.")
        let missing = apiBlockText(ApiMismatch(serverApi: nil, side: .unknown))
        XCTAssertTrue(missing.contains("서버 API 버전: 알 수 없음"))
        XCTAssertTrue(missing.hasSuffix("구버전 서버일 수 있습니다."))
    }
}
