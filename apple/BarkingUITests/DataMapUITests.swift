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
