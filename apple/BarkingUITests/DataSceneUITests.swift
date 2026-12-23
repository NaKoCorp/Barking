import XCTest

/// The small scenes of the screens that explain data, in the running app:
/// where they show, and that they leave what matters on the first screen.
@MainActor
final class DataSceneUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func settings(_ app: XCUIApplication, _ row: String) {
        app.tabBars.buttons["Settings"].tap()
        let button = app.buttons[row]
        XCTAssertTrue(button.waitForExistence(timeout: 10), "no \(row)")
        for _ in 0..<6 where !button.isHittable { app.swipeUp() }
        button.tap()
    }

    private func back(_ app: XCUIApplication) { app.navigationBars.buttons.element(boundBy: 0).tap() }

    /// The first switch of Notifications and of Media, and the whole safety
    /// code, without a scroll.
    func testTheFirstScreenKeepsWhatMatters() throws {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestPushAuthorized"])
        app.launch()
        XCTAssertTrue(app.tabBars.buttons["Settings"].waitForExistence(timeout: 15))
        for (row, id, scene) in [("settings.notifications", "notifications.instant", "How your iPhone is woken"),
                                 ("settings.media", "media.use", "GIFs and stickers come straight from their service")] {
            settings(app, row)
            let toggle = app.switches[id]
            XCTAssertTrue(toggle.waitForExistence(timeout: 10), id)
            XCTAssertTrue(app.images[scene].waitForExistence(timeout: 10), scene)
            XCTAssertTrue(toggle.waitUntilStill())
            XCTAssertLessThan(toggle.frame.maxY, app.tabBars.firstMatch.frame.minY, id)
            back(app)
        }
        settings(app, "settings.backup")
        XCTAssertTrue(app.images["A sealed copy of your contacts"].waitForExistence(timeout: 10))
        back(app)
        app.tabBars.buttons["Contacts"].tap()
        let sam = app.staticTexts["Sam"].firstMatch
        XCTAssertTrue(sam.waitForExistence(timeout: 10))
        sam.tap()
        let code = app.descendants(matching: .any)["contact.safetyCode"].firstMatch
        XCTAssertTrue(code.waitForExistence(timeout: 10))
        XCTAssertTrue(app.images["Two codes to compare"].exists)
        XCTAssertTrue(code.waitUntilStill())
        XCTAssertLessThanOrEqual(code.frame.maxY, app.windows.firstMatch.frame.maxY)
    }

    /// Bob has the name of a contact: the warning, and no scene. Without a
    /// wake-up relay in the build, none on Notifications either.
    func testNoSceneWithAWarningNorWithoutARelay() throws {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestRequests"])
        app.launch()
        let scene = app.images["You read their messages once you accept"]
        let alice = app.buttons["chats.request.a11ce000"]
        XCTAssertTrue(alice.waitForExistence(timeout: 15))
        alice.tap()
        XCTAssertTrue(scene.waitForExistence(timeout: 10), "Alice's invitation has its scene")
        back(app)
        app.buttons["chats.invitations"].tap()
        let bob = app.buttons["invitations.row.b0b00000"]
        XCTAssertTrue(bob.waitForExistence(timeout: 10))
        bob.tap()
        XCTAssertTrue(app.descendants(matching: .any)["request.clash"].firstMatch.waitForExistence(timeout: 10))
        XCTAssertFalse(scene.exists, "a scene beside a warning")
        back(app)
        XCTAssertTrue(bob.waitForExistence(timeout: 10))
        back(app)
        settings(app, "settings.notifications")
        XCTAssertTrue(app.staticTexts["No wake-up relay in this build"].waitForExistence(timeout: 10))
        XCTAssertFalse(app.images["How your iPhone is woken"].exists)
    }
}
