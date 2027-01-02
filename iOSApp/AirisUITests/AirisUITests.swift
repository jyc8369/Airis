import XCTest

/// Runs against iOSApp/tools/fake_relay.py. Give the server through
/// TEST_RUNNER_AIRIS_TEST_SERVER; without it the tests are skipped.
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

    private func launch(injected: Bool = true, extra: [String: String] = [:]) throws {
        guard let server = env["AIRIS_TEST_SERVER"] else {
            throw XCTSkip("no test server")
        }
        app = XCUIApplication()
        if injected {
            app.launchEnvironment = ["AIRIS_TEST_SERVER": server].merging(extra) { $1 }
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

    /// The composer's model pill shows its value: the model (or engine) label and the effort.
    private func pill(_ value: String, _ timeout: TimeInterval = 15) {
        let match = NSPredicate(format: "value == %@", value)
        let expectation = XCTNSPredicateExpectation(predicate: match, object: element("model-pill"))
        XCTAssertEqual(XCTWaiter().wait(for: [expectation], timeout: timeout), .completed, "pill value \(value)")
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
        appear(app.buttons["Opus"])
        app.buttons["Opus"].tap()
        appear(app.buttons["high"])
        app.buttons["high"].tap()
        shot("01-new-conversation")
        element("engine-confirm").tap()
        gone(element("engine-confirm"))
        appear(element("message-input"))
        pill("Opus High")

        // Send and watch the answer arrive.
        type("상태를 알려 줘")
        XCTAssertEqual(element("message-input").value as? String, "상태를 알려 줘")
        element("send").tap()
        allowNotifications()
        appear(element("copy-code"), 20)
        appear(text(containing: "Context 12.3k"))
        XCTAssertEqual(element("message-input").value as? String, "")
        shot("02-answer")

        // A long turn: add a message while it runs, then stop.
        type("느리게 해 줘")
        element("send").tap()
        appear(element("stop"))
        appear(text(containing: "Running ·"))
        appear(text(containing: "계속 계속"))
        type("덧붙이는 말")
        element("send").tap()
        appear(text(containing: "덧붙이는 말"))
        appear(element("stop"))
        shot("03-running")

        // Scrolling up is not fought by new text.
        app.swipeDown(velocity: .fast)
        app.swipeDown(velocity: .fast)
        appear(app.buttons["Scroll to bottom"])
        sleep(2)
        XCTAssertTrue(app.buttons["Scroll to bottom"].exists)
        shot("04-scrolled-up")
        app.buttons["Scroll to bottom"].tap()
        gone(app.buttons["Scroll to bottom"])

        element("stop").tap()
        appear(text(containing: "Stopped."))
        gone(element("stop"))
        shot("05-stopped")

        // Change the engine of an existing conversation.
        element("model-pill").tap()
        appear(element("engine-codex"))
        element("engine-codex").tap()
        element("engine-confirm").tap()
        pill("Codex")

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
        app.buttons["Delete"].firstMatch.tap()
        appear(app.alerts["Delete conversation?"])
        shot("07-delete")
        app.alerts.buttons["Cancel"].tap()
        appear(element("conversation"))
        element("conversation").swipeLeft()
        app.buttons["Delete"].firstMatch.tap()
        app.alerts.buttons["Delete"].tap()
        appear(text(containing: "No conversations yet."))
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
        let server = env["AIRIS_TEST_SERVER"]!
        func call(_ method: String, _ path: String) -> Data {
            var request = URLRequest(url: URL(string: server + path)!)
            request.httpMethod = method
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
            .matching(NSPredicate(format: "label CONTAINS %@", "Task stopped")).firstMatch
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
        appear(text(containing: "Usage limit"))
        shot("09-engine-error")
    }

    func testSettingsErrorsAndSaving() throws {
        try launch(injected: false)
        let server = env["AIRIS_TEST_SERVER"]!
        // Left over from an earlier run.
        if element("new-conversation").waitForExistence(timeout: 3) {
            element("settings").tap()
            element("clear").tap()
            app.alerts.buttons["Clear"].tap()
        }
        appear(element("server-address"))
        shot("10-settings-empty")

        let address = element("server-address")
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

        test("Enter the server address.")
        replace(address, "http://192.0.2.1:8788")
        test("with a Tailscale address (100.64.0.0/10)")
        replace(address, "http://100.64.0.1:9")
        test("Cannot reach the server.")
        replace(address, server)
        test("Connected.")
        shot("12-settings-ok")
        element("save").tap()
        allowNotifications()
        appear(element("new-conversation"))

        // The saved address survives a restart.
        app.terminate()
        app.launch()
        appear(element("new-conversation"))
        element("settings").tap()
        appear(text(containing: "Clear saved connection"))
        element("clear").tap()
        app.alerts.buttons["Clear"].tap()
        appear(element("server-address"))
    }

    /// Screens for the review: run against `fake_relay.py --seed`. Saves PNGs to AIRIS_TEST_SHOTS.
    func testScreensOfTheConversationAndListChanges() throws {
        try launch(extra: ["AIRIS_TEST_ATTACH": "1"])
        appear(element("conversation"))

        // (d) long press menu on the list row.
        element("conversation").press(forDuration: 1.2)
        appear(app.buttons["Rename"])
        shot("d-list-long-press-menu")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.97)).tap()
        gone(app.buttons["Rename"])

        // (e) the folded archive section.
        element("archive-section").tap()
        appear(text(containing: "지난 주 정리"))
        shot("e-archive-section")
        element("archive-section").tap()

        // By title: the order of the list is not fixed.
        app.buttons.matching(identifier: "conversation")
            .containing(NSPredicate(format: "label CONTAINS %@", "디자인 리뷰")).firstMatch.tap()
        appear(element("context-meter"))
        appear(element("usage-line"))
        appear(element("attach"))
        // The sent message: the picture is fetched from the fake relay and drawn large; the PDF is a card.
        appear(element("bubble-attachment-image"), 20)
        appear(element("attachment-card"))
        shot("a-chat-meter-usage-plus")

        // (b) detail sheet from the meter.
        element("context-meter").tap()
        appear(element("compact"))
        shot("b-context-report")
        app.swipeDown(velocity: .fast)
        gone(element("compact"))

        // (c) input bar: the picked image and the first page of the PDF as thumbnails.
        appear(element("composer-attachment-image"))
        sleep(3)
        shot("c-composer-attachments")

        // (i) the sub-agent line above the input bar, and (j) its list.
        appear(element("agents-line"))
        shot("i-agents-line")
        element("agents-line").tap()
        appear(text(containing: "자료 조사"))
        shot("j-agents-sheet")
        // (k) tapping a card opens its detail; one swipe closes the detail, another closes the tree.
        app.staticTexts["서버 기능 만들기"].tap()
        appear(element("agent-detail"))
        shot("k-agent-detail")
        app.swipeDown(velocity: .fast)
        gone(element("agent-detail"))
        app.swipeDown(velocity: .fast)
        appear(element("agents-line"))

        // (f) title menu.
        element("chat-menu").tap()
        appear(app.buttons["Rename"])
        shot("f-chat-menu")
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.97)).tap()
        gone(app.buttons["Rename"])

        // (g) the bubble with a picture and a file card.
        shot("g-bubble-preview")

        // (h) tapping the picture opens QuickLook.
        element("bubble-attachment-image").tap()
        sleep(5)
        print("QUICKLOOK-DUMP", app.debugDescription)
        shot("h-quicklook")
        if app.buttons["Done"].exists { app.buttons["Done"].tap() } else if app.buttons["Done"].exists { app.buttons["Done"].tap() }
    }
}
