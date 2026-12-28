import XCTest

/// Runs against iOSApp/tools/fake_relay.py. Give the server through
/// TEST_RUNNER_AIRIS_TEST_SERVER and TEST_RUNNER_AIRIS_TEST_TOKEN; without them the tests are skipped.
/// TEST_RUNNER_AIRIS_TEST_SHOTS may name a folder for screenshots.
final class AirisUITests: XCTestCase {
    private var app: XCUIApplication!
    private var env: [String: String] { ProcessInfo.processInfo.environment }

    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    override func tearDown() {
        if app != nil, (testRun?.failureCount ?? 0) > 0 {
            shot("failed-" + name.filter { $0.isLetter })
            print(app.debugDescription)
        }
    }

    private func launch(injected: Bool = true) throws {
        guard let server = env["AIRIS_TEST_SERVER"], let token = env["AIRIS_TEST_TOKEN"] else {
            throw XCTSkip("no test server")
        }
        app = XCUIApplication()
        if injected {
            app.launchEnvironment = ["AIRIS_TEST_SERVER": server, "AIRIS_TEST_TOKEN": token]
        }
        app.launch()
    }

    private func shot(_ name: String) {
        let image = XCUIScreen.main.screenshot()
        if let folder = env["AIRIS_TEST_SHOTS"] {
            try? image.pngRepresentation.write(to: URL(fileURLWithPath: folder).appendingPathComponent(name + ".png"))
        }
        let attachment = XCTAttachment(screenshot: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    private func text(containing part: String) -> XCUIElement {
        app.descendants(matching: .any).matching(NSPredicate(format: "label CONTAINS %@", part)).firstMatch
    }

    private func appear(_ e: XCUIElement, _ timeout: TimeInterval = 15, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertTrue(e.waitForExistence(timeout: timeout), "\(e) did not appear", file: file, line: line)
    }

    private func gone(_ e: XCUIElement, _ timeout: TimeInterval = 15, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertTrue(e.waitForNonExistence(timeout: timeout), "\(e) stayed", file: file, line: line)
    }

    private func allowNotifications() {
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        for label in ["허용", "Allow"] where springboard.buttons[label].waitForExistence(timeout: 3) {
            springboard.buttons[label].tap()
            return
        }
    }

    private func type(_ message: String) {
        let input = element("message-input")
        appear(input)
        input.tap()
        input.typeText(message)
    }

    func testConversationFlow() throws {
        try launch()
        appear(element("new-conversation"))

        // New conversation with engine, model and effort from the lists.
        element("new-conversation").tap()
        appear(element("engine-claude"))
        element("pick-model").tap()
        appear(app.buttons["Opus"])
        app.buttons["Opus"].tap()
        element("pick-effort").tap()
        appear(app.buttons["high"])
        app.buttons["high"].tap()
        shot("01-new-conversation")
        element("engine-confirm").tap()
        gone(element("engine-confirm"))
        appear(element("message-input"))
        appear(text(containing: "opus · high"))

        // Send and watch the answer arrive.
        type("상태를 알려 줘")
        XCTAssertEqual(element("message-input").value as? String, "상태를 알려 줘")
        element("send").tap()
        allowNotifications()
        appear(element("copy-code"), 20)
        appear(text(containing: "컨텍스트 12.3k"))
        XCTAssertEqual(element("message-input").value as? String, "")
        shot("02-answer")

        // A long turn: add a message while it runs, then stop.
        type("느리게 해 줘")
        element("send").tap()
        appear(element("stop"))
        appear(text(containing: "작업 중 ·"))
        appear(text(containing: "계속 계속"))
        type("덧붙이는 말")
        element("send").tap()
        appear(text(containing: "덧붙이는 말"))
        appear(element("stop"))
        shot("03-running")

        // Scrolling up is not fought by new text.
        app.swipeDown(velocity: .fast)
        app.swipeDown(velocity: .fast)
        appear(app.buttons["맨 아래로"])
        sleep(2)
        XCTAssertTrue(app.buttons["맨 아래로"].exists)
        shot("04-scrolled-up")
        app.buttons["맨 아래로"].tap()
        gone(app.buttons["맨 아래로"])

        element("stop").tap()
        appear(text(containing: "멈췄습니다."))
        gone(element("stop"))
        shot("05-stopped")

        // Change the engine of an existing conversation.
        element("switch-engine").tap()
        appear(element("engine-grok"))
        element("engine-grok").tap()
        element("engine-confirm").tap()
        appear(text(containing: "Grok"))

        element("back").tap()
        appear(element("conversation"))
        shot("06-list")

        // Returning from the background reloads.
        XCUIDevice.shared.press(.home)
        sleep(2)
        app.activate()
        appear(element("conversation"))

        // Swipe to delete, with confirmation; cancel keeps it.
        element("conversation").swipeLeft()
        app.buttons["삭제"].firstMatch.tap()
        appear(app.alerts["대화를 삭제할까요?"])
        shot("07-delete")
        app.alerts.buttons["취소"].tap()
        appear(element("conversation"))
        element("conversation").swipeLeft()
        app.buttons["삭제"].firstMatch.tap()
        app.alerts.buttons["삭제"].tap()
        appear(text(containing: "아직 대화가 없습니다."))
    }

    func testNotificationWhenTurnEndsInBackground() throws {
        try launch()
        appear(element("new-conversation"))
        element("new-conversation").tap()
        element("engine-confirm").tap()
        gone(element("engine-confirm"))
        type("알림 시험 느리게")
        element("send").tap()
        allowNotifications()
        appear(element("stop"))
        XCUIDevice.shared.press(.home)
        // The fake relay writes a slow answer for up to a minute; stop it from outside the app.
        let server = env["AIRIS_TEST_SERVER"]!, token = env["AIRIS_TEST_TOKEN"]!
        func call(_ method: String, _ path: String) -> Data {
            var request = URLRequest(url: URL(string: server + path)!)
            request.httpMethod = method
            request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
            let done = expectation(description: path)
            var out = Data()
            URLSession.shared.dataTask(with: request) { data, _, _ in
                out = data ?? Data()
                done.fulfill()
            }.resume()
            wait(for: [done], timeout: 10)
            return out
        }
        let list = try JSONSerialization.jsonObject(with: call("GET", "/v1/conversations")) as! [[String: Any]]
        let id = list[0]["id"] as! Int
        sleep(3)
        _ = call("POST", "/v1/conversations/\(id)/interrupt")
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        let banner = springboard.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", "작업을 멈췄습니다")).firstMatch
        appear(banner, 20)
        shot("08-notification")
        banner.tap()
        appear(element("message-input"))
        _ = call("DELETE", "/v1/conversations/\(id)")
    }

    func testErrorFromTheEngineIsShown() throws {
        try launch()
        appear(element("new-conversation"))
        element("new-conversation").tap()
        element("engine-confirm").tap()
        gone(element("engine-confirm"))
        type("한도 오류")
        element("send").tap()
        allowNotifications()
        appear(text(containing: "사용 한도"))
        shot("09-engine-error")
    }

    func testSettingsErrorsAndSaving() throws {
        try launch(injected: false)
        let server = env["AIRIS_TEST_SERVER"]!, token = env["AIRIS_TEST_TOKEN"]!
        // Left over from an earlier run.
        if element("new-conversation").waitForExistence(timeout: 3) {
            element("settings").tap()
            element("clear").tap()
            app.alerts.buttons["지우기"].tap()
        }
        appear(element("server-address"))
        shot("10-settings-empty")

        let address = element("server-address")
        let secret = element("token")
        func replace(_ field: XCUIElement, _ value: String) {
            field.tap()
            if let old = field.value as? String, !old.isEmpty {
                field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: old.count + 8))
            }
            field.typeText(value)
        }
        func test(_ expected: String) {
            element("test").tap()
            appear(text(containing: expected), 20)
        }

        test("서버 주소를 입력하세요.")
        replace(address, "http://192.0.2.1:8788")
        test("Tailscale 주소(100.64.0.0/10)에만")
        replace(address, server)
        test("토큰을 입력하세요.")
        replace(secret, "wrong-token")
        test("토큰이 올바르지 않습니다.")
        shot("11-settings-wrong-token")
        replace(address, "http://100.64.0.1:9")
        replace(secret, token)
        test("서버에 연결할 수 없습니다.")
        replace(address, server)
        test("연결되었습니다.")
        shot("12-settings-ok")
        element("save").tap()
        allowNotifications()
        appear(element("new-conversation"))

        // The token survives a restart (Keychain).
        app.terminate()
        app.launch()
        appear(element("new-conversation"))
        element("settings").tap()
        appear(text(containing: "저장한 연결 정보 지우기"))
        element("clear").tap()
        app.alerts.buttons["지우기"].tap()
        appear(element("server-address"))
    }
}
