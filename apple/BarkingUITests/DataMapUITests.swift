import XCTest

/// Settings › Transparency, the map "Who sees what", in the running app: its
/// seven buttons, the card of the one selected, and the links that open it.
@MainActor
final class DataMapUITests: XCTestCase {
    private static let points = ["you", "relays", "contact", "wakeRelay", "apple", "media", "admission"]

    override func setUp() { continueAfterFailure = false }

    private func open(_ app: XCUIApplication, _ row: String) {
        app.tabBars.buttons["Settings"].tap()
        let button = app.buttons[row]
        XCTAssertTrue(button.waitForExistence(timeout: 10), "no \(row)")
        for _ in 0..<6 where !button.isHittable { app.swipeUp() }
        button.tap()
    }

    private func card(_ app: XCUIApplication, _ point: String) -> XCUIElement {
        app.descendants(matching: .any)["transparency.card.\(point)"].firstMatch
    }

    func testEachPointShowsItsCard() throws {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestPushAuthorized"])
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 15))
        open(app, "settings.transparency")
        let buttons = Self.points.map { app.buttons["transparency.map.\($0)"] }
        XCTAssertTrue(buttons[0].waitForExistence(timeout: 10))
        XCTAssertTrue(buttons[0].waitUntilStill())
        XCTAssertTrue(buttons[1].isSelected, "the relays come first")
        let screen = app.windows.firstMatch.frame
        let frames = buttons.map(\.frame)
        for (i, frame) in frames.enumerated() {
            XCTAssertGreaterThanOrEqual(frame.width.rounded(), 44, Self.points[i])
            XCTAssertGreaterThanOrEqual(frame.height.rounded(), 44, Self.points[i])
            XCTAssertTrue(screen.contains(frame), Self.points[i])
            for (j, other) in frames.enumerated() where j > i {
                XCTAssertFalse(frame.intersects(other), "\(Self.points[i]) and \(Self.points[j])")
            }
        }
        for (point, button) in zip(Self.points, buttons) {
            button.tap()
            XCTAssertTrue(button.waitUntil({ $0.isSelected }, timeout: 5), point)
            XCTAssertTrue(card(app, point).waitForExistence(timeout: 5), point)
            XCTAssertEqual(buttons.count { $0.isSelected }, 1)
            XCTAssertEqual(Self.points.count { card(app, $0).exists }, 1)
            // The map does not move under the finger.
            XCTAssertEqual(buttons.map(\.frame), frames)
        }
        XCTAssertEqual(app.buttons["transparency.map.apple"].value as? String, "on")
        XCTAssertEqual(app.buttons["transparency.map.media"].value as? String, "off")
    }

    /// Three screens open it on the point they are about.
    func testTheLinksOpenTheirPoint() throws {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestPushAuthorized"])
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 15))
        for (row, link, point) in [("settings.notifications", "notifications.who", "apple"),
                                   ("settings.backup", "backup.who", "relays"),
                                   ("settings.media", "media.transparency", "media")] {
            open(app, row)
            let who = app.buttons[link]
            XCTAssertTrue(who.waitForExistence(timeout: 10), link)
            app.bring(who, above: app.tabBars.firstMatch.frame.minY)
            XCTAssertEqual(who.label, "Who sees what")
            XCTAssertGreaterThanOrEqual(who.frame.height.rounded(), 44)
            who.tap()
            let button = app.buttons["transparency.map.\(point)"]
            XCTAssertTrue(button.waitForExistence(timeout: 10), point)
            XCTAssertTrue(button.isSelected, point)
            XCTAssertTrue(card(app, point).exists, point)
            app.navigationBars.buttons.firstMatch.tap()
            XCTAssertTrue(who.waitForExistence(timeout: 10))
            app.navigationBars.buttons.firstMatch.tap()
        }
    }

    /// A backup being erased, on the device that holds the phrase and on a
    /// linked one: the row, the page and the card of the relays say so, and
    /// only the first has something to press.
    func testABackupBeingErasedSaysSoEverywhere() throws {
        try erasing(language: "en", settings: "Settings", row: "Being erased", page: "Being erased: 3 nodes left",
                    map: "being erased")
    }

    func testABackupBeingErasedSaysSoInFrench() throws {
        try erasing(language: "fr", settings: "Réglages", row: "En cours d’effacement",
                    page: "En cours d’effacement\u{00A0}: il reste 3 nœuds", map: "en cours d’effacement")
    }

    /// Pictures too with `TEST_RUNNER_BARKING_ERASE_SHOTS` (a folder on the
    /// Mac), `..._NAME` (a prefix) and `..._DARK`.
    private func erasing(language: String, settings: String, row: String, page: String, map: String) throws {
        let env = ProcessInfo.processInfo.environment
        let look = env["BARKING_ERASE_SHOTS_DARK"] == nil ? "light" : "dark"
        for device in ["admin", "linked"] {
            let app = XCUIApplication.seeded(language: language, extra: [
                "-BarkingUITestBackupErasing", device, "-barking.appearance", look])
            app.launch()
            func shot(_ screen: String) throws {
                guard let dir = env["BARKING_ERASE_SHOTS"], !dir.isEmpty else { return }
                let name = [env["BARKING_ERASE_SHOTS_NAME"] ?? "shot", language, look, device, screen].joined(separator: "-")
                try app.screenshot().pngRepresentation
                    .write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
            }
            let tab = app.tabBars.buttons[settings]
            XCTAssertTrue(tab.waitForExistence(timeout: 15))
            tab.tap()
            let backup = app.buttons["settings.backup"]
            XCTAssertTrue(backup.waitForExistence(timeout: 10))
            app.bring(backup, above: app.tabBars.firstMatch.frame.minY)
            XCTAssertTrue(backup.waitUntil({ $0.label.contains(row) }, timeout: 10), "\(device): \(backup.label)")
            try shot("1-row")
            backup.tap()
            XCTAssertTrue(app.staticTexts[page].waitForExistence(timeout: 10), device)
            XCTAssertEqual(app.buttons["backup.retryErase"].exists, device == "admin", device)
            try shot("2-page")
            let who = app.buttons["backup.who"]
            app.bring(who, above: app.tabBars.firstMatch.frame.minY)
            who.tap()
            XCTAssertTrue(card(app, "relays").waitForExistence(timeout: 10), device)
            let sees = app.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", map)).firstMatch
            XCTAssertTrue(sees.waitForExistence(timeout: 5), device)
            app.bring(sees, above: app.tabBars.firstMatch.frame.minY)
            try shot("3-map")
            app.terminate()
        }
    }

    /// At the largest text sizes, the seven cards and no map.
    func testTheCardsAloneAtTheLargestSizes() throws {
        let app = XCUIApplication.seeded(extra: ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL"])
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 15))
        open(app, "settings.transparency")
        XCTAssertTrue(card(app, "you").waitForExistence(timeout: 10))
        XCTAssertFalse(app.buttons["transparency.map.you"].exists)
        for point in Self.points {
            for _ in 0..<12 where !card(app, point).exists { app.swipeUp() }
            XCTAssertTrue(card(app, point).exists, point)
        }
    }

    /// At the largest text sizes, a link opens the page on its card, not on
    /// the first of the seven.
    func testALinkGoesToItsCardAtTheLargestSizes() throws {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestPushAuthorized", "-UIPreferredContentSizeCategoryName",
                                                 "UICTContentSizeCategoryAccessibilityXXXL"])
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 15))
        open(app, "settings.notifications")
        let who = app.buttons["notifications.who"]
        XCTAssertTrue(who.waitForExistence(timeout: 10))
        app.bring(who, above: app.tabBars.firstMatch.frame.minY)
        who.tap()
        let apple = card(app, "apple")
        XCTAssertTrue(apple.waitForExistence(timeout: 10))
        let top = app.navigationBars.firstMatch.frame.maxY, middle = app.windows.firstMatch.frame.midY
        XCTAssertTrue(apple.waitUntil({ $0.frame.minY > top - 20 && $0.frame.minY < middle }, timeout: 5), "\(apple.frame)")
        // It is not pulled back there afterwards.
        app.swipeDown()
        app.swipeDown()
        XCTAssertTrue(apple.waitUntilStill())
        XCTAssertGreaterThan(apple.frame.minY, middle)
    }
}
