import XCTest

/// Files in the conversation (spec partie F, partie H "Barre de saisie",
/// "Fichier"): the "+" menu's File row; a file picked (the UI tests' sample
/// PDF, `-BarkingUITestPickFile`, no system picker) shown as is in its own
/// preview sheet, then sent; the `file` seed, that PDF sent to Sam under a
/// name with a right-to-left override, still uploading (UI tests have no
/// network), or read as sent (`-BarkingUITestAlbumSent`) and opened in
/// Quick Look.
@MainActor
final class FileUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// `FileBubble`'s horizontal padding and its 44 pt control slot, at the
    /// bubble's leading edge, vertically centred in a bubble with no quote
    /// nor caption.
    private static let bubblePadding: CGFloat = 12
    private static let controlSide: CGFloat = 44

    /// The sample file's name (`UITestFiles.name`).
    private static let name = "Rapport annuel 2026.pdf"

    /// Every file bubble on screen (`fileBubble.<state>`).
    private func bubbles(_ app: XCUIApplication) -> XCUIElementQuery {
        app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@", "fileBubble."))
    }

    private func value(_ e: XCUIElement) -> String { e.value as? String ?? "" }

    /// The message details sheet, which a tap on a file must never open.
    private func detailsSheet(_ app: XCUIApplication) -> XCUIElement {
        app.descendants(matching: .any)["sheet.timeline"]
    }

    /// The `file` seed's conversation with Sam.
    private func openSeededFile(extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication.seeded("file", extra: extra)
        app.launch()
        app.tabBars.buttons["Chats"].tap()
        openChat(app, "Sam")
        return app
    }

    /// The "+" menu's rows, top to bottom as drawn: Photos, Camera (on an
    /// iPhone with one), File, then Disappearing messages (spec H). The
    /// system reverses a menu that opens upwards unless told not to
    /// (`menuOrder(.fixed)`): the frames are what the eye reads.
    func testAttachMenuHasFile() {
        let app = XCUIApplication.seeded()
        app.launch()
        openSamChat(app)
        let attach = app.buttons["composer.attach"]
        XCTAssertTrue(attach.waitForExistence(timeout: 5), "no + in the composer")
        attach.tap()
        let photos = app.buttons["Photos"]
        XCTAssertTrue(photos.waitForExistence(timeout: 5), "no Photos row")
        let file = app.buttons["File"]
        XCTAssertTrue(file.exists, "no File row")
        let delays = app.buttons["Disappearing messages"]
        XCTAssertTrue(delays.exists, "no Disappearing messages row")
        var above = [photos]
        let camera = app.buttons["Camera"]
        if camera.exists { above.append(camera) }
        for row in above {
            XCTAssertLessThan(row.frame.midY, file.frame.midY, "\(row.label) is not above File")
        }
        if camera.exists { XCTAssertLessThan(photos.frame.midY, camera.frame.midY, "Photos is not above Camera") }
        XCTAssertLessThan(file.frame.midY, delays.frame.midY, "File is not above Disappearing messages")
    }

    /// A picked file opens its own preview sheet, "sent as is", with its
    /// name; Send puts one file bubble in the thread. The original being
    /// left untouched is `FilePreparerTests.testOriginalUntouched`'s.
    func testPickFileShowsAsIsAndSends() {
        let app = XCUIApplication.seeded(extra: ["-BarkingUITestPickFile"])
        app.launch()
        openSamChat(app)
        app.buttons["composer.attach"].tap()
        let file = app.buttons["File"]
        XCTAssertTrue(file.waitForExistence(timeout: 5), "no File row")
        file.tap()
        let asIs = app.descendants(matching: .any)["preview.asIs"]
        XCTAssertTrue(asIs.waitForExistence(timeout: 10), "no preview sheet for the file")
        XCTAssertEqual(asIs.label, "The file is sent as is")
        let card = app.descendants(matching: .any)["preview.file"]
        XCTAssertTrue(card.exists, "no file card")
        XCTAssertTrue(card.label.contains(Self.name), card.label)
        // A file is never "n of 10 max": the photos' counter is hidden.
        XCTAssertFalse(app.staticTexts.matching(NSPredicate(format: "label CONTAINS %@", "10 max")).firstMatch.exists,
                       "the photos' counter shows over a file")
        let send = app.buttons["preview.send"]
        XCTAssertTrue(send.waitUntil({ $0.isEnabled }), "Send is not enabled")
        send.tap()
        XCTAssertTrue(asIs.waitForNonExistence(timeout: 10), "the preview sheet did not close")
        let bubble = bubbles(app).firstMatch
        XCTAssertTrue(bubble.waitForExistence(timeout: 10), "no file bubble after Send")
        XCTAssertEqual(bubbles(app).count, 1)
        XCTAssertTrue(bubble.label.hasPrefix("File, \(Self.name)"), bubble.label)
        XCTAssertTrue(app.textFields["Message"].isHittable, "the conversation is not on screen")
    }

    /// The `file` seed: my file, still uploading, says so and offers
    /// Cancel (as F17 for voices). XCUITest can neither list nor perform
    /// VoiceOver's named actions (the bubble's "Cancel" is
    /// `FileBubbleTests`'), and the ring's Cancel is no element of its own
    /// (one element per bubble, spec H): it is tapped where the bubble draws
    /// its control slot, and the file goes. A tap elsewhere on the bubble
    /// first opens nothing: no Quick Look while uploading (OQ6), no details.
    func testSeededFileUploads() {
        let app = openSeededFile()
        let bubble = app.descendants(matching: .any)["fileBubble.uploading"]
        XCTAssertTrue(bubble.waitForExistence(timeout: 10), "no uploading file")
        XCTAssertEqual(bubbles(app).count, 1)
        XCTAssertTrue(bubble.label.hasPrefix("File, \(Self.name)"), bubble.label)
        XCTAssertTrue(value(bubble).contains("uploading"), value(bubble))
        // The name, away from the ring.
        bubble.coordinate(withNormalizedOffset: CGVector(dx: 0.75, dy: 0.5)).tap()
        XCTAssertFalse(detailsSheet(app).waitForExistence(timeout: 2), "a tap on the file opened its details")
        XCTAssertTrue(bubble.exists, "a tap on the name cancelled the upload")
        bubble.tapControlSlot(padding: Self.bubblePadding, side: Self.controlSide, in: app)
        let gone = bubble.waitForNonExistence(timeout: 10)
        if !gone { print("SLOTTREE>>>\n\(app.debugDescription)\n<<<SLOTTREE") }
        XCTAssertTrue(gone, "Cancel did not remove the file")
        XCTAssertFalse(app.buttons["Details"].exists, "the slot tap opened the message's menu")
        XCTAssertEqual(bubbles(app).count, 0)
        XCTAssertFalse(detailsSheet(app).exists, "Cancel opened the details")
        XCTAssertTrue(app.textFields["Message"].isHittable, "the conversation is not on screen")
    }

    /// The `file` seed read as sent: its name is the cleaned one (the core
    /// removed the U+202E); a tap opens Quick Look on it, never the
    /// details; Done brings the conversation back with the bubble.
    func testSeededFileOpensQuickLook() {
        let app = openSeededFile(extra: ["-BarkingUITestAlbumSent"])
        let bubble = app.descendants(matching: .any)["fileBubble.open"]
        XCTAssertTrue(bubble.waitForExistence(timeout: 10), "no sent file")
        XCTAssertEqual(bubbles(app).count, 1)
        XCTAssertTrue(bubble.label.contains(Self.name), bubble.label)
        XCTAssertFalse(bubble.label.unicodeScalars.contains("\u{202E}"), "the name kept its U+202E")
        bubble.tap()
        // Quick Look's title, whatever element type the system gives it,
        // inside Quick Look (the bubble shows the name too).
        let quickLook = app.descendants(matching: .any)
            .matching(identifier: "QLPreviewControllerView").firstMatch
        XCTAssertTrue(quickLook.waitForExistence(timeout: 10), "Quick Look did not open")
        let title = quickLook.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", "Rapport annuel 2026")).firstMatch
        if !title.waitForExistence(timeout: 10) { print("QLTREE>>>\n\(app.debugDescription)\n<<<QLTREE") }
        XCTAssertTrue(title.exists, "Quick Look does not show the file's name")
        XCTAssertFalse(detailsSheet(app).exists, "the tap opened the details")
        // "Done" on earlier systems; a close button since iOS 26.
        let done = quickLook.buttons.matching(NSPredicate(
            format: "identifier == %@ OR label IN %@", "QLOverlayDoneButtonAccessibilityIdentifier",
            ["Done", "Close", "close"])).firstMatch
        XCTAssertTrue(done.waitForExistence(timeout: 5), "Quick Look has no Done")
        done.tap()
        XCTAssertTrue(done.waitForNonExistence(timeout: 10), "Quick Look did not close")
        XCTAssertTrue(bubble.waitForExistence(timeout: 5), "the file left the thread")
        XCTAssertTrue(bubble.isHittable, "the file is not on screen")
        XCTAssertFalse(detailsSheet(app).exists, "closing Quick Look opened the details")
    }
}
