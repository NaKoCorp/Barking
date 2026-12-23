import XCTest

/// Settings › Media, the warning (spec §9.4, §9.5; spec GIF §9.2,
/// §9.3), the composer's media icon and the tabbed sheet (spec §9.1 to §9.3):
/// the switch only turns on after "Use Klipy"; anything else leaves it off.
private enum SheetMetrics {
    /// From the sheet title up to the sheet's grabber, in points.
    static let grabber: CGFloat = 24
}

@MainActor
final class MediaUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    private func launch(extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication.seeded(card: nil, extra: extra)
        app.launch()
        return app
    }

    private func mediaRow(_ app: XCUIApplication) -> XCUIElement {
        app.tabBars.buttons["Settings"].tap()
        let row = app.buttons["settings.media"]
        XCTAssertTrue(row.waitForExistence(timeout: 10), "no Media row")
        return row
    }

    /// Opens Settings › Media and returns its switch.
    private func openGifs(_ app: XCUIApplication) -> XCUIElement {
        mediaRow(app).tap()
        let toggle = app.switches["media.use"]
        XCTAssertTrue(toggle.waitForExistence(timeout: 10), "no Use Klipy switch")
        return toggle
    }

    /// Taps the switch itself (its right end) and waits for the sheet.
    private func openSheet(_ app: XCUIApplication, _ toggle: XCUIElement) -> XCUIElement {
        let sheet = app.descendants(matching: .any)["providerWarning"]
        for _ in 0..<3 where !sheet.exists {
            toggle.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
            _ = sheet.waitForExistence(timeout: 5)
        }
        XCTAssertTrue(sheet.exists, "the switch did not open the warning")
        return sheet
    }

    func testMediaRowShowsOff() {
        let app = launch()
        let row = mediaRow(app)
        XCTAssertTrue(row.label.contains("Media"), row.label)
        XCTAssertTrue(row.label.contains("Off"), row.label)
    }

    func testToggleOpensWarningAndNotNowKeepsOff() {
        let app = launch()
        let toggle = openGifs(app)
        XCTAssertEqual(toggle.value as? String, "0")
        let sheet = openSheet(app, toggle)
        XCTAssertTrue(app.staticTexts["Use Klipy?"].exists)
        app.buttons["providerWarning.notNow"].tap()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 5), "Not now did not close the sheet")
        XCTAssertEqual(toggle.value as? String, "0")
    }

    func testSwipeDownKeepsOff() {
        let app = launch()
        let toggle = openGifs(app)
        let sheet = openSheet(app, toggle)
        // From the sheet's top edge (its grabber), not inside the text, which scrolls.
        let window = app.windows.firstMatch
        let top = sheet.frame.minY - SheetMetrics.grabber
        let start = window.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: window.frame.midX, dy: top))
        start.press(forDuration: 0.1, thenDragTo: start.withOffset(CGVector(dx: 0, dy: window.frame.height - top)))
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 5), "a swipe did not close the sheet")
        XCTAssertEqual(toggle.value as? String, "0")
        XCTAssertFalse(app.switches["media.autoLoad"].exists)
        XCTAssertFalse(app.switches["media.clipSound"].exists)
    }

    func testUseKlipyTurnsOn() {
        let app = launch()
        let toggle = openGifs(app)
        let sheet = openSheet(app, toggle)
        app.buttons["providerWarning.use"].tap()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 5))
        XCTAssertTrue(toggle.waitUntil({ $0.value as? String == "1" }, timeout: 5), "the switch stayed off")
        XCTAssertTrue(app.switches["media.autoLoad"].waitForExistence(timeout: 5), "no auto-load switch once on")
        XCTAssertEqual(app.switches["media.autoLoad"].value as? String, "0", "auto-load is off by default")
        // Both switches at once, each on its own (spec §9.4).
        let sound = app.switches["media.clipSound"]
        XCTAssertTrue(sound.waitForExistence(timeout: 5), "no clip sound switch with auto-load off")
        XCTAssertEqual(sound.value as? String, "0", "clip sound is off by default")
        sound.coordinate(withNormalizedOffset: CGVector(dx: 0.9, dy: 0.5)).tap()
        XCTAssertTrue(sound.waitUntil({ $0.value as? String == "1" }, timeout: 5), "clip sound stayed off")
        XCTAssertEqual(app.switches["media.autoLoad"].value as? String, "0", "clip sound turned auto-load on")
        app.navigationBars.buttons.firstMatch.tap()
        let row = app.buttons["settings.media"]
        XCTAssertTrue(row.waitUntil({ $0.label.contains("On · Klipy sees your IP address") }, timeout: 5), row.label)
    }

    func testWarningShowsLinkedDevicesLine() {
        let app = launch(extra: ["-BarkingUITestLinkedDevices", "2"])
        let toggle = openGifs(app)
        _ = openSheet(app, toggle)
        let line = app.staticTexts.containing(NSPredicate(format: "label CONTAINS %@",
                                                          "Applies to your 2 linked devices")).firstMatch
        XCTAssertTrue(line.waitForExistence(timeout: 5), "no linked devices line")
    }

    /// Without another device, the line is not there.
    func testWarningWithoutLinkedDevicesHasNoLine() {
        let app = launch()
        let toggle = openGifs(app)
        _ = openSheet(app, toggle)
        let line = app.staticTexts.containing(NSPredicate(format: "label CONTAINS %@", "Applies to your")).firstMatch
        XCTAssertFalse(line.exists)
    }

    // MARK: Conversation (spec GIF §9.1, §9.4)

    /// A ready identity with a conversation with Sam (the seed's messages).
    private func launchWithSam(extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication.seeded("deliveries", extra: extra)
        app.launch()
        return app
    }

    /// Opens Sam's conversation and returns the media icon of the field.
    private func mediaButton(_ app: XCUIApplication) -> XCUIElement {
        openSamChat(app)
        let button = app.buttons["composer.media"]
        XCTAssertTrue(button.waitForExistence(timeout: 5), "no media icon")
        return button
    }

    /// A tab of the sheet, whatever the language.
    private func tab(_ app: XCUIApplication, _ kind: String) -> XCUIElement {
        app.buttons["mediaPicker.tab.\(kind)"]
    }

    /// Turns GIFs on from the conversation: the sheet opens on its tab's
    /// warning (spec §9.3), then "Use Klipy" shows the grid in place.
    private func enableFromConversation(_ app: XCUIApplication) -> XCUIElement {
        mediaButton(app).tap()
        let picker = app.descendants(matching: .any)["mediaPicker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 10), "the media icon did not open the sheet")
        let warning = app.descendants(matching: .any)["providerWarning"]
        XCTAssertTrue(warning.waitForExistence(timeout: 5), "no warning in the tab")
        app.buttons["mediaPicker.use"].tap()
        XCTAssertTrue(warning.waitForNonExistence(timeout: 5), "the warning stayed")
        XCTAssertTrue(picker.exists, "the sheet closed")
        return picker
    }

    /// The same icon whether media are on or off, in the field, named
    /// "GIFs and stickers"; the old "GIF" button is gone (spec §9.1).
    func testMediaIconAlwaysVisible() {
        let app = launchWithSam()
        let button = mediaButton(app)
        XCTAssertEqual(button.label, "GIFs and stickers")
        XCTAssertTrue(button.isHittable)
        XCTAssertFalse(app.buttons["composer.gif"].exists, "the GIF button is still there")
        // In the field's capsule: after the text, before the right circle
        // (the microphone while the field is empty), on the field's line; a
        // 44 pt target that leaves the field's height.
        let field = app.textFields["Message"]
        let circle = app.buttons["composer.mic"]
        XCTAssertGreaterThanOrEqual(button.frame.minX, field.frame.maxX - 1, "over the text")
        XCTAssertLessThanOrEqual(button.frame.maxX, circle.frame.minX, "over the microphone")
        XCTAssertEqual(button.frame.height, 44, accuracy: 1)
        XCTAssertEqual(button.frame.midY, field.frame.midY, accuracy: 4, "not on the field's line")
        // Typing keeps it.
        field.tap()
        field.typeText("Hello")
        XCTAssertTrue(button.isHittable, "gone while typing")
    }

    /// The icon opens the sheet on GIFs the first time, then on the last
    /// tab opened (spec §9.2), whatever the language.
    func testComposerIconOpensLastTab() {
        let app = launchWithSam()
        mediaButton(app).tap()
        let picker = app.descendants(matching: .any)["mediaPicker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 10), "the media icon did not open the sheet")
        XCTAssertTrue(tab(app, "gif").waitUntil({ $0.isSelected }, timeout: 5), "not on GIFs the first time")
        tab(app, "sticker").tap()
        XCTAssertTrue(tab(app, "sticker").waitUntil({ $0.isSelected }, timeout: 5), "Stickers not selected")
        app.buttons["mediaPicker.notNow"].tap()
        XCTAssertTrue(picker.waitForNonExistence(timeout: 5), "the sheet stayed")
        app.buttons["composer.media"].tap()
        XCTAssertTrue(picker.waitForExistence(timeout: 10), "the sheet did not open again")
        XCTAssertTrue(tab(app, "sticker").waitUntil({ $0.isSelected }, timeout: 5), "not back on Stickers")
        XCTAssertFalse(tab(app, "gif").isSelected)
    }

    /// The tab's provider is off: its warning in the tab; "Use Klipy" turns
    /// it on and the grid shows in place (spec §9.3).
    func testConsentFromTab() {
        let app = launchWithSam(extra: ["-BarkingUITestGifResults"])
        mediaButton(app).tap()
        let picker = app.descendants(matching: .any)["mediaPicker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 10), "the media icon did not open the sheet")
        let warning = app.descendants(matching: .any)["providerWarning"]
        XCTAssertTrue(warning.waitForExistence(timeout: 5), "no warning in the tab")
        XCTAssertTrue(app.staticTexts["Use Klipy?"].exists)
        XCTAssertFalse(app.buttons["mediaPicker.cell.0"].exists, "a grid while off")
        app.buttons["mediaPicker.use"].tap()
        XCTAssertTrue(warning.waitForNonExistence(timeout: 5), "the warning stayed")
        XCTAssertTrue(app.buttons["mediaPicker.cell.0"].waitForExistence(timeout: 5), "no grid once on")
        XCTAssertTrue(picker.exists, "the sheet closed")
    }

    /// A sticker sent from its tab shows in the conversation as a sticker
    /// (no bubble fill), not as a GIF.
    func testSendSticker() {
        let app = launchWithSam(extra: ["-BarkingUITestGifResults"])
        let picker = enableFromConversation(app)
        tab(app, "sticker").tap()
        XCTAssertTrue(tab(app, "sticker").waitUntil({ $0.isSelected }, timeout: 5), "Stickers not selected")
        let first = app.buttons["mediaPicker.cell.0"]
        XCTAssertTrue(first.waitForExistence(timeout: 5), "no sticker")
        first.tap()
        let send = app.buttons["mediaPicker.send"]
        XCTAssertTrue(send.waitForExistence(timeout: 5), "no preview before sending")
        send.tap()
        XCTAssertTrue(picker.waitForNonExistence(timeout: 5), "the picker stayed")
        let sticker = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH %@ AND label == %@", "mediaBubble.", "Sticker")).firstMatch
        XCTAssertTrue(sticker.waitForExistence(timeout: 5), "no sticker in the conversation")
        XCTAssertTrue(sticker.waitUntil({ ($0.value as? String ?? "").contains("Pending since") }),
                      "not my sent sticker: \(sticker.value ?? "nil")")
        // Drawn without a bubble: the sticker's own square, not a bubble's width.
        XCTAssertLessThan(sticker.frame.width, 200, "a bubble around the sticker")
        XCTAssertFalse(app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH %@ AND label == %@", "mediaBubble.", "GIF")).firstMatch.exists,
                       "sent as a GIF")
    }

    /// Off: the sheet opens with the warning in its tab, in place of the
    /// grid and the search field; "Not now" closes the sheet.
    func testMediaIconWhenOffOpensWarning() {
        let app = launchWithSam(extra: ["-BarkingUITestGifResults"])
        mediaButton(app).tap()
        let picker = app.descendants(matching: .any)["mediaPicker"]
        XCTAssertTrue(picker.waitForExistence(timeout: 10), "the media icon did not open the sheet")
        XCTAssertTrue(app.descendants(matching: .any)["providerWarning"].waitForExistence(timeout: 5),
                      "no warning in the tab")
        XCTAssertTrue(app.staticTexts["Use Klipy?"].exists)
        XCTAssertTrue(app.descendants(matching: .any)["mediaPicker.tabs"].exists, "no tabs")
        XCTAssertFalse(app.textFields["Search KLIPY"].exists, "a search field while off")
        app.buttons["mediaPicker.notNow"].tap()
        XCTAssertTrue(picker.waitForNonExistence(timeout: 5), "Not now did not close the sheet")
    }

    /// "Use Klipy" shows the grid in place: still the conversation, no
    /// other tab. With animations, as a user sees it.
    func testEnableFromConversationOpensPicker() {
        let app = launchWithSam(extra: ["-BarkingUITestGifResults", "-BarkingUITestKeepAnimations"])
        _ = enableFromConversation(app)
        XCTAssertTrue(app.textFields["Search KLIPY"].waitForExistence(timeout: 5), "no search field")
        XCTAssertTrue(app.buttons["mediaPicker.cell.0"].waitForExistence(timeout: 5), "no trending")
        XCTAssertTrue(app.textFields["Message"].exists, "left the conversation")
        XCTAssertFalse(app.tabBars.buttons["Settings"].isHittable, "another tab")
    }

    /// A tap on a result shows it with its title and tags, without
    /// sending; "Back" returns to the grid; "Send" sends: the picker closes
    /// and my GIF shows.
    func testTapResultShowsDetailsThenSends() {
        let app = launchWithSam(extra: ["-BarkingUITestGifResults"])
        let picker = enableFromConversation(app)
        let first = app.buttons["mediaPicker.cell.0"]
        XCTAssertTrue(first.waitForExistence(timeout: 5), "no result")
        first.tap()
        let send = app.buttons["mediaPicker.send"]
        XCTAssertTrue(send.waitForExistence(timeout: 5), "no preview before sending")
        XCTAssertTrue(picker.exists, "the tap sent")
        let title = app.descendants(matching: .any)["gifDetails.title"]
        XCTAssertTrue(title.exists, "no title")
        XCTAssertTrue(title.label.contains("hello-hi-662"), title.label)
        let tags = app.descendants(matching: .any)["gifDetails.tags"]
        XCTAssertTrue(tags.exists, "no tags")
        XCTAssertTrue(tags.label.contains("hello, wave"), tags.label)
        // Klipy names no author: no row for it.
        XCTAssertFalse(app.descendants(matching: .any)["gifDetails.author"].exists, "an empty author row")
        app.buttons["mediaPicker.back"].tap()
        XCTAssertTrue(first.waitForExistence(timeout: 5), "Back did not return to the grid")
        // A result without tags: the title only.
        app.buttons["mediaPicker.cell.1"].tap()
        XCTAssertTrue(send.waitForExistence(timeout: 5), "no preview before sending")
        XCTAssertFalse(app.descendants(matching: .any)["gifDetails.tags"].exists, "an empty tags row")
        send.tap()
        XCTAssertTrue(picker.waitForNonExistence(timeout: 5), "the picker stayed")
        // My GIF's bubble: auto-play is off, so it waits for a tap.
        let bubble = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH %@ AND label == %@", "mediaBubble.", "GIF")).firstMatch
        XCTAssertTrue(bubble.waitForExistence(timeout: 5), "no GIF bubble")
        // The value: the caption shown ("Tap to load"), then the state.
        XCTAssertTrue(bubble.waitUntil({ ($0.value as? String ?? "").contains("Pending since") }),
                      "not my sent GIF: \(bubble.value ?? "nil")")
    }

    // MARK: Received GIFs (spec GIF §7, §6.7)

    /// Sam's conversation with three received GIFs (`-BarkingUITestFakeGifs`).
    private func launchWithGifs(extra: [String] = []) -> XCUIApplication {
        launchWithSam(extra: ["-BarkingUITestFakeGifs"] + extra)
    }

    /// The GIF bubbles in a state (`mediaBubble.<state>`).
    private func bubbles(_ app: XCUIApplication, _ state: String) -> XCUIElementQuery {
        app.descendants(matching: .any).matching(identifier: "mediaBubble.\(state)")
    }

    /// Turns Klipy on in Settings › Media, then opens Sam's conversation.
    private func enableInSettingsThenOpenSam(_ app: XCUIApplication) {
        let toggle = openGifs(app)
        _ = openSheet(app, toggle)
        app.buttons["providerWarning.use"].tap()
        XCTAssertTrue(toggle.waitUntil({ $0.value as? String == "1" }, timeout: 5), "GIFs stayed off")
        app.tabBars.buttons["Chats"].tap()
        openSamChat(app)
    }

    /// GIFs off (the default): three neutral bubbles, "GIF · from Klipy,
    /// off" (their state), and Klipy is never asked: Transparency, which
    /// counts each media request of this test device, has no Klipy line.
    func testReceivedGifWhenOffMakesNoRequest() {
        let app = launchWithGifs()
        openSamChat(app)
        let off = bubbles(app, "off")
        XCTAssertTrue(off.firstMatch.waitForExistence(timeout: 5), "no GIF bubble off")
        XCTAssertEqual(off.count, 3)
        XCTAssertEqual(off.firstMatch.label, "GIF")
        // The caption shown, read as the bubble's value.
        XCTAssertTrue((off.firstMatch.value as? String ?? "").hasPrefix("GIF · from Klipy, off"),
                      "caption: \(off.firstMatch.value ?? "nil")")
        XCTAssertEqual(bubbles(app, "loading").count, 0)
        app.navigationBars.buttons.firstMatch.tap()
        app.tabBars.buttons["Settings"].tap()
        let row = app.buttons["settings.transparency"]
        XCTAssertTrue(row.waitForExistence(timeout: 10))
        row.tap()
        XCTAssertTrue(app.descendants(matching: .any)["transparency.data"].waitForExistence(timeout: 10))
        let line = app.staticTexts["transparency.media.day"]
        for _ in 0..<4 where !line.exists { app.swipeUp() }
        XCTAssertFalse(line.waitForExistence(timeout: 2), "a request was made: \(line.label)")
        let media = app.buttons["transparency.map.media"]
        for _ in 0..<6 where !media.exists { app.swipeDown() }
        XCTAssertEqual(media.value as? String, "off", "Klipy on the map while off")
    }

    /// A tap on a GIF that is off opens the warning (never anything else);
    /// once on, that GIF loads and the picker stays closed.
    func testTapOffBubbleOpensWarning() {
        let app = launchWithGifs()
        openSamChat(app)
        let off = bubbles(app, "off").firstMatch
        XCTAssertTrue(off.waitForExistence(timeout: 5), "no GIF bubble off")
        off.tap()
        let sheet = app.descendants(matching: .any)["providerWarning"]
        XCTAssertTrue(sheet.waitForExistence(timeout: 5), "the bubble did not open the warning")
        app.buttons["providerWarning.use"].tap()
        XCTAssertTrue(sheet.waitForNonExistence(timeout: 5), "the warning stayed")
        XCTAssertTrue(bubbles(app, "loaded").firstMatch.waitForExistence(timeout: 10), "the GIF did not load")
        XCTAssertFalse(app.descendants(matching: .any)["mediaPicker"].exists, "the picker opened")
        XCTAssertEqual(bubbles(app, "loaded").count, 1, "more than the GIF tapped loaded")
        XCTAssertEqual(bubbles(app, "tapToLoad").count, 2)
        // Loaded, a tap opens the message, as for any bubble, with what
        // Klipy says about the GIF (from the bubble, not asked again).
        bubbles(app, "loaded").firstMatch.tap()
        XCTAssertTrue(app.buttons["sheet.delete"].waitForExistence(timeout: 5), "the message did not open")
        let tags = app.descendants(matching: .any)["gifDetails.tags"]
        XCTAssertTrue(tags.waitForExistence(timeout: 5), "no GIF section in the message sheet")
        XCTAssertEqual(tags.label, "Tags, hello")
        XCTAssertTrue(app.descendants(matching: .any)["gifDetails.title"].exists, "no title")
        XCTAssertFalse(app.descendants(matching: .any)["gifDetails.author"].exists, "an empty author row")
    }

    /// The sheet of a GIF not loaded yet says how to see its details.
    func testSheetOfGifNotLoadedSaysToLoadIt() {
        let app = launchWithGifs()
        enableInSettingsThenOpenSam(app)
        let tap = bubbles(app, "tapToLoad").firstMatch
        XCTAssertTrue(tap.waitForExistence(timeout: 5), "no GIF bubble to load")
        tap.press(forDuration: 1)
        let details = app.buttons["Details"]
        XCTAssertTrue(details.waitForExistence(timeout: 5), "no context menu")
        details.tap()
        XCTAssertTrue(app.descendants(matching: .any)["sheet.gifNotLoaded"].waitForExistence(timeout: 5),
                      "no line for a GIF not loaded")
        XCTAssertFalse(app.descendants(matching: .any)["gifDetails.title"].exists)
    }

    /// Auto-load off: one "Load automatically ›" for the conversation,
    /// under the first GIF; it opens Settings › Media over the conversation.
    func testAutoPlayHintOnlyUnderFirstGif() {
        let app = launchWithGifs()
        enableInSettingsThenOpenSam(app)
        let tap = bubbles(app, "tapToLoad")
        XCTAssertTrue(tap.firstMatch.waitForExistence(timeout: 5), "no GIF bubble to load")
        XCTAssertEqual(tap.count, 3)
        let hint = app.buttons.matching(identifier: "media.autoPlayHint")
        XCTAssertTrue(hint.firstMatch.waitForExistence(timeout: 5), "no auto-play line")
        XCTAssertEqual(hint.count, 1)
        XCTAssertEqual(hint.firstMatch.label, "Load automatically ›")
        hint.firstMatch.tap()
        let auto = app.switches["media.autoLoad"]
        XCTAssertTrue(auto.waitForExistence(timeout: 5), "Settings › Media did not open")
        XCTAssertTrue(app.textFields["Message"].exists, "left the conversation")
        app.buttons["mediaSettings.close"].tap()
        XCTAssertTrue(auto.waitForNonExistence(timeout: 5), "the sheet stayed")
        XCTAssertTrue(app.textFields["Message"].isHittable, "not back in the conversation")
    }

    /// Transparency once GIFs are on: the map opens on Klipy, and the day's
    /// line counts every call.
    func testTransparencyShowsKlipyWhenOn() {
        let app = launch(extra: ["-BarkingUITestGifUsage"])
        let toggle = openGifs(app)
        _ = openSheet(app, toggle)
        app.buttons["providerWarning.use"].tap()
        XCTAssertTrue(toggle.waitUntil({ $0.value as? String == "1" }, timeout: 5), "GIFs stayed off")
        let link = app.buttons["media.transparency"]
        XCTAssertTrue(link.waitForExistence(timeout: 5))
        link.tap()
        let media = app.buttons["transparency.map.media"]
        XCTAssertTrue(media.waitForExistence(timeout: 10))
        XCTAssertTrue(media.isSelected)
        XCTAssertEqual(media.label, "Media service: Klipy")
        XCTAssertEqual(media.value as? String, "on")
        let line = app.staticTexts["transparency.media.day"]
        for _ in 0..<6 where !line.exists { app.swipeUp() }
        XCTAssertTrue(line.waitForExistence(timeout: 5), "no Klipy line")
        XCTAssertEqual(line.label, "Klipy contacted 3 times · 2 searches, 0 previews, 1 item shown")
    }
}
