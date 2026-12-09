import XCTest

/// The share sheet (spec partie G), shown in the app by
/// `-BarkingUITestShareSheet` with `UITestShare.sampleItems()`: a PNG, the
/// sample PDF and the text `https://example.org`, sent through the seeded
/// core. UI tests have no network: what is sent stays preparing or
/// uploading.
@MainActor
final class ShareUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func any(_ app: XCUIApplication, _ id: String) -> XCUIElement {
        app.descendants(matching: .any)[id].firstMatch
    }

    private func labelled(_ app: XCUIApplication, _ format: String, _ args: CVarArg...) -> XCUIElementQuery {
        app.descendants(matching: .any).matching(NSPredicate(format: format, argumentArray: args))
    }

    private func targets(_ app: XCUIApplication) -> XCUIElementQuery {
        app.buttons.matching(identifier: "share.target")
    }

    /// Waits for the sheet's recipients (Sam's row) and returns his row.
    @discardableResult
    private func waitForRecents(_ app: XCUIApplication, file: StaticString = #filePath,
                                line: UInt = #line) -> XCUIElement {
        let sam = targets(app).matching(NSPredicate(format: "label == %@", "Sam")).firstMatch
        if !sam.waitForExistence(timeout: 15) { print("TREE>>>\n\(app.debugDescription)\n<<<TREE") }
        XCTAssertTrue(sam.exists, "no Sam among the recipients", file: file, line: line)
        return sam
    }

    func testShareSheetSendsToConversation() {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestShareSheet"])
        app.launch()
        let sam = waitForRecents(app)
        // Two items: the photo and the PDF; the URL is the text.
        let photo = labelled(app, "label == %@", "Photo 1 of 2").firstMatch
        XCTAssertTrue(photo.waitForExistence(timeout: 10), "no photo item")
        XCTAssertTrue(labelled(app, "label == %@", "File, Rapport annuel 2026.pdf").firstMatch.exists, "no PDF item")
        XCTAssertEqual(labelled(app, "label BEGINSWITH %@ OR label BEGINSWITH %@", "Photo ", "File").count, 2)
        let text = app.textViews["share.text"].exists ? app.textViews["share.text"] : app.textFields["share.text"]
        XCTAssertEqual(text.value as? String, "https://example.org")

        let send = app.buttons["share.send"]
        XCTAssertFalse(send.isEnabled, "Send is enabled without a recipient")
        sam.tap()
        XCTAssertTrue(sam.waitUntil({ $0.isSelected }, timeout: 5), "Sam's row is not selected")
        XCTAssertTrue(send.waitUntil({ $0.isEnabled }, timeout: 10), "Send stays disabled")
        send.tap()
        XCTAssertTrue(send.waitForNonExistence(timeout: 15), "the sheet did not close")

        // Sam's conversation: the album, preparing or uploading, its caption the text.
        app.tabBars.buttons["Chats"].tap()
        openChat(app, "Sam")
        let album = labelled(app, "identifier BEGINSWITH %@", "albumBubble.").firstMatch
        if !album.waitForExistence(timeout: 15) { print("TREE>>>\n\(app.debugDescription)\n<<<TREE") }
        XCTAssertTrue(album.exists, "no album in Sam's conversation")
        let said = album.value as? String ?? ""
        XCTAssertTrue(said.contains("preparing") || said.contains("uploading"), said)
        XCTAssertTrue(said.contains("https://example.org"), said)
    }

    func testFiveRecipientsMax() {
        let app = XCUIApplication.seeded("contacts6", extra: ["-BarkingUITestShareSheet"])
        app.launch()
        waitForRecents(app)
        let rows = targets(app)
        XCTAssertTrue(rows.element(boundBy: 5).waitForExistence(timeout: 10), "fewer than 6 recipients")
        XCTAssertEqual(rows.count, 6)
        let limit = app.staticTexts["share.limit"]
        for i in 0..<5 {
            rows.element(boundBy: i).tap()
            XCTAssertFalse(limit.exists, "the limit shows after \(i + 1) recipients")
        }
        rows.element(boundBy: 5).tap()
        XCTAssertTrue(limit.waitForExistence(timeout: 5), "no limit hint on the 6th")
        XCTAssertEqual(limit.label, "Up to 5 recipients")
        XCTAssertFalse(rows.element(boundBy: 5).isSelected, "the 6th was chosen")
        XCTAssertEqual(rows.matching(NSPredicate(format: "isSelected == true")).count, 5)
        XCTAssertEqual(app.buttons.matching(identifier: "share.chip").count, 5)
    }

    func testLockedSheetAsksFirst() {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestShareSheet", "-BarkingUITestShareLocked"])
        app.launch()
        XCTAssertTrue(app.staticTexts["Barking is locked"].waitForExistence(timeout: 15), "no locked view")
        // Nothing about the conversations before the check.
        // The word "Sam" (the app mark's "Samoyed" does not count).
        let name = labelled(app, "label MATCHES %@ OR value MATCHES %@", ".*\\bSam\\b.*", ".*\\bSam\\b.*")
        XCTAssertFalse(name.firstMatch.exists, "a name shows while locked")
        XCTAssertFalse(targets(app).firstMatch.exists, "recipients show while locked")
        XCTAssertFalse(app.buttons["share.send"].exists, "the sheet shows while locked")
        app.buttons["share.unlock"].tap()
        waitForRecents(app)
        XCTAssertTrue(app.staticTexts["Recent"].exists, "no Recent section")
        XCTAssertFalse(app.staticTexts["Barking is locked"].exists)
    }

    /// H-V8: the chips row is reserved from the start, so choosing a
    /// recipient moves nothing under the finger.
    func testChoosingRecipientMovesNothing() {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestShareSheet"])
        app.launch()
        waitForRecents(app)
        let recent = app.staticTexts["Recent"]
        XCTAssertTrue(recent.waitUntilStill(), "the list does not settle")
        let before = recent.frame
        let first = targets(app).firstMatch
        first.tap()
        XCTAssertTrue(first.waitUntil({ $0.isSelected }, timeout: 5), "the first row is not selected")
        XCTAssertTrue(app.buttons["share.chip"].waitForExistence(timeout: 5), "no chip")
        XCTAssertTrue(recent.waitUntilStill(), "the list does not settle")
        XCTAssertEqual(recent.frame, before, "choosing a recipient moved the list")
    }

    /// H-V9: a file's tile names its type, the extension under its symbol
    /// (« PDF »); its VoiceOver label stays « File, name ».
    func testFileTileShowsExtension() {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestShareSheet"])
        app.launch()
        waitForRecents(app)
        let tile = labelled(app, "label == %@", "File, Rapport annuel 2026.pdf").firstMatch
        XCTAssertTrue(tile.waitForExistence(timeout: 10), "no PDF item")
        XCTAssertTrue(tile.waitUntil({ $0.identifier.contains("PDF") }, timeout: 5),
                      "the PDF tile shows no « PDF »: \(tile.identifier)")
    }
}
