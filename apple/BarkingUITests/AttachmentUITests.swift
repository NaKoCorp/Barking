import XCTest

/// Photos in the conversation (spec partie C, partie H "Barre de saisie",
/// "Bulles"): the composer's "+" menu, which took over the hourglass, and
/// the `album` seed, five photos captioned "Plage" sent to Sam and still
/// uploading (UI tests have no network).
@MainActor
final class AttachmentUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// The album's row: one element for the whole bubble, its grid and
    /// caption folded into its value.
    private func album(_ app: XCUIApplication, _ state: String) -> XCUIElement {
        app.descendants(matching: .any)["albumBubble.\(state)"].firstMatch
    }

    private func value(_ e: XCUIElement) -> String { e.value as? String ?? "" }

    func testAttachMenuRows() {
        let app = XCUIApplication.seeded()
        app.launch()
        openSamChat(app)
        // The hourglass left the bar: the delays are in the "+" menu now.
        XCTAssertFalse(app.buttons["composer.delay"].exists, "the old delay button is still in the bar")
        let attach = app.buttons["composer.attach"]
        XCTAssertTrue(attach.waitForExistence(timeout: 5), "no + in the composer")
        attach.tap()
        XCTAssertTrue(app.buttons["Photos"].waitForExistence(timeout: 5), "no Photos row")
        let delays = app.buttons["Disappearing messages"]
        XCTAssertTrue(delays.exists, "no Disappearing messages row")
        delays.tap()
        let hour = app.buttons["1 hour"]
        XCTAssertTrue(hour.waitForExistence(timeout: 5), "no 1 hour in the submenu")
        hour.tap()
        XCTAssertTrue(app.descendants(matching: .any)["composer.delayBanner"].waitForExistence(timeout: 5),
                      "no delay banner after choosing 1 hour")
        XCTAssertTrue(value(attach).contains("1 hour"), "the + does not say the delay: \(value(attach))")
    }

    func testSeededAlbumShowsUploadOverlay() {
        let app = XCUIApplication.seeded("album")
        app.launch()
        app.tabBars.buttons["Chats"].tap()
        openChat(app, "Sam")
        let bubble = album(app, "uploading")
        XCTAssertTrue(bubble.waitForExistence(timeout: 10), "no uploading album")
        XCTAssertEqual(app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@",
                                                                            "albumBubble.")).count, 1)
        // Five photos: four cells, the fourth with "+1" (drawn on the grid,
        // which VoiceOver reads as the count).
        let said = value(bubble)
        XCTAssertTrue(said.contains("5 photos"), said)
        XCTAssertTrue(said.contains("uploading"), said)
        XCTAssertTrue(said.contains("Plage"), said)
        // The ring's Cancel sits at the centre of the grid, above the caption.
        let frame = bubble.frame
        let caption: CGFloat = 40
        bubble.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: frame.width / 2, dy: (frame.height - caption) / 2))
            .tap()
        XCTAssertTrue(bubble.waitForNonExistence(timeout: 10), "Cancel did not remove the album")
        // Removed from the thread, not hidden under the viewer a cell opens.
        XCTAssertFalse(app.descendants(matching: .any)["viewer.title"].exists, "the tap opened the viewer")
        XCTAssertTrue(app.textFields["Message"].isHittable, "the conversation is not on screen")
        XCTAssertEqual(app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@",
                                                                            "albumBubble.")).count, 0)
    }

    // MARK: The viewer (spec partie H "Visionneuse")

    /// The `album` seed read as sent (`-BarkingUITestAlbumSent`), its
    /// conversation open: its photos open in the viewer.
    private func openSentAlbum(extra: [String] = [], askPhotosAgain: Bool = false) -> XCUIApplication {
        let app = XCUIApplication.seeded("album", extra: ["-BarkingUITestAlbumSent"] + extra)
        if askPhotosAgain { app.resetAuthorizationStatus(for: .photos) }
        app.launch()
        app.tabBars.buttons["Chats"].tap()
        openChat(app, "Sam")
        XCTAssertTrue(album(app, "ready").waitForExistence(timeout: 10), "no sent album")
        return app
    }

    /// Taps the album's first cell (its top-left quarter) and waits for the viewer.
    private func openViewer(_ app: XCUIApplication) {
        album(app, "ready").coordinate(withNormalizedOffset: CGVector(dx: 0.25, dy: 0.2)).tap()
        XCTAssertTrue(app.buttons["viewer.close"].waitForExistence(timeout: 5), "the viewer did not open")
    }

    private func title(_ app: XCUIApplication) -> String {
        app.descendants(matching: .any)["viewer.title"].label
    }

    func testViewerPagingLocksWhileZoomedAndSwipeDownCloses() {
        let app = openSentAlbum()
        openViewer(app)
        XCTAssertEqual(title(app), "1 of 5")
        // VoiceOver reaches every control of the bars.
        for id in ["viewer.close", "viewer.details", "viewer.share", "viewer.save", "viewer.reply"] {
            XCTAssertTrue(app.buttons[id].isHittable, "\(id) is not reachable")
        }
        let page = app.descendants(matching: .any)["viewer.page.0"]
        page.pinch(withScale: 3, velocity: 2)
        page.swipeLeft()
        XCTAssertEqual(title(app), "1 of 5", "a swipe on a zoomed photo turned the page")
        // A double tap brings the photo back to its fitted size: paging again.
        page.doubleTap()
        page.swipeLeft()
        XCTAssertTrue(app.descendants(matching: .any)["viewer.title"].waitUntil({ $0.label == "2 of 5" }),
                      "the page did not turn: \(title(app))")
        // Once the page has settled: a drag while the pager still moves is the pager's.
        let second = app.descendants(matching: .any)["viewer.page.1"]
        XCTAssertTrue(second.waitUntilStill(), "the second page did not settle")
        second.swipeDown(velocity: .fast)
        XCTAssertTrue(app.buttons["viewer.close"].waitForNonExistence(timeout: 5), "a swipe down did not close")
        XCTAssertTrue(album(app, "ready").exists)
    }

    /// The viewer is a cover of the conversation, not a way out of it: the
    /// delay chosen before opening it is still set once it closes (final
    /// review C1).
    func testDelayOutlivesTheViewer() {
        let app = openSentAlbum()
        app.buttons["composer.attach"].tap()
        let delays = app.buttons["Disappearing messages"]
        XCTAssertTrue(delays.waitForExistence(timeout: 5), "no Disappearing messages row")
        delays.tap()
        let hour = app.buttons["1 hour"]
        XCTAssertTrue(hour.waitForExistence(timeout: 5), "no 1 hour in the submenu")
        hour.tap()
        let banner = app.descendants(matching: .any)["composer.delayBanner"]
        XCTAssertTrue(banner.waitForExistence(timeout: 5), "no delay banner after choosing 1 hour")
        openViewer(app)
        app.buttons["viewer.close"].tap()
        XCTAssertTrue(app.buttons["viewer.close"].waitForNonExistence(timeout: 5), "the viewer did not close")
        XCTAssertTrue(banner.waitForExistence(timeout: 5), "the viewer dropped the delay")
    }

    /// The album deleted while the viewer shows it (here from its Details,
    /// as from another device): the viewer closes with it (final review I2).
    func testViewerClosesWhenItsAlbumIsDeleted() {
        let app = openSentAlbum()
        openViewer(app)
        app.buttons["viewer.details"].tap()
        let delete = app.buttons["sheet.delete"]
        XCTAssertTrue(delete.waitForExistence(timeout: 5), "the details did not open")
        delete.tap()
        let confirm = app.buttons.matching(NSPredicate(format: "label BEGINSWITH %@ AND identifier != %@",
                                                       "Delete", "sheet.delete")).firstMatch
        XCTAssertTrue(confirm.waitForExistence(timeout: 5), "the deletion did not ask")
        confirm.tap()
        XCTAssertTrue(app.buttons["viewer.close"].waitForNonExistence(timeout: 10),
                      "the viewer stayed open on a deleted album")
        XCTAssertTrue(album(app, "ready").waitForNonExistence(timeout: 5), "the album is still in the thread")
    }

    func testViewerSaveAsksOnceAndReplyLandsInComposer() {
        let app = openSentAlbum(askPhotosAgain: true)
        let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
        openViewer(app)
        let saved = app.descendants(matching: .any)["viewer.saved"]
        // The add-only prompt shows in the app's tree or SpringBoard's.
        let allow = NSPredicate(format: "label == %@", "Allow")
        let prompts = [app, springboard].map { $0.alerts.buttons.matching(allow).firstMatch }
        var asked = 0
        for attempt in 1...2 {
            app.buttons["viewer.save"].tap()
            // The note stays 2 s: watched for together with a prompt.
            XCTAssertTrue(saved.waitUntil({ note in
                if let prompt = prompts.first(where: \.exists) {
                    asked += 1
                    // Counted once: gone before the next poll looks again. A
                    // tap while the alert still slides in can be lost (iOS 26):
                    // the same prompt is tapped again, not counted again.
                    for _ in 1...3 where prompt.exists {
                        prompt.tap()
                        if prompt.waitForNonExistence(timeout: 3) { break }
                    }
                }
                return note.exists
            }), "save \(attempt) did not say saved")
            XCTAssertTrue(saved.waitForNonExistence(timeout: 5))
        }
        // Reset before launch: asked at the first save, never again.
        XCTAssertEqual(asked, 1, "the permission was asked \(asked) times")
        app.buttons["viewer.reply"].tap()
        XCTAssertTrue(app.buttons["viewer.close"].waitForNonExistence(timeout: 5), "Reply did not close the viewer")
        let banner = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "Replying to")).firstMatch
        XCTAssertTrue(banner.waitForExistence(timeout: 5), "Reply did not land in the composer")
        // The reply waits in the composer, which is on screen again. Reply
        // does not raise the keyboard (nor does it from a bubble's menu).
        XCTAssertTrue(app.textFields["Message"].isHittable, "the composer is not on screen")
    }
}
