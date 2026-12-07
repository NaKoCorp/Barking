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
}
