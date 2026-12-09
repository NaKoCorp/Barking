import XCTest

/// Photos and videos in the conversation (spec partie C and D, partie H
/// "Barre de saisie", "Bulles"): the composer's "+" menu, which took over
/// the hourglass; the `album` seed, five photos captioned "Plage" sent to
/// Sam and still uploading (UI tests have no network); the `video` seed,
/// two of those photos and a 3 s video.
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
        XCTAssertTrue(app.buttons["File"].exists, "no File row")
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
        // A slow runner may still be laying the viewer out: a pinch then lands
        // before the photo can take it (CI flake on PR #143).
        XCTAssertTrue(page.waitUntilStill(), "the first page did not settle")
        page.pinch(withScale: 3, velocity: 2)
        XCTAssertTrue(page.waitUntilStill(), "the zoom did not settle")
        page.swipeLeft()
        XCTAssertEqual(title(app), "1 of 5", "a swipe on a zoomed photo turned the page")
        // A double tap brings the photo back to its fitted size: paging again.
        page.doubleTap()
        XCTAssertTrue(page.waitUntilStill(), "the photo did not settle back")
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

    /// The viewer up, the app goes to the background and comes back: once
    /// the viewer is swiped away, the album is still in the thread (C-D-T11).
    func testViewerBackFromBackgroundKeepsTheAlbum() {
        let app = openSentAlbum()
        openViewer(app)
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 10), "the app did not go to the background")
        app.activate()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: 10), "the app did not come back")
        let page = app.descendants(matching: .any)["viewer.page.0"]
        XCTAssertTrue(page.waitForExistence(timeout: 5), "the viewer did not stay")
        XCTAssertTrue(page.waitUntilStill(), "the page did not settle")
        page.swipeDown(velocity: .fast)
        XCTAssertTrue(app.buttons["viewer.close"].waitForNonExistence(timeout: 5), "a swipe down did not close")
        XCTAssertTrue(album(app, "ready").waitForExistence(timeout: 5), "the album left the thread")
        XCTAssertTrue(album(app, "ready").isHittable, "the album is not on screen")
    }

    // MARK: Videos (spec partie D, `video` seed: two photos and a 3 s video, uploading)

    /// The `video` seed's conversation, its mixed album uploading.
    private func openMixedAlbum(extra: [String] = []) -> (XCUIApplication, XCUIElement) {
        let app = XCUIApplication.seeded("video", extra: extra)
        app.launch()
        app.tabBars.buttons["Chats"].tap()
        openChat(app, "Sam")
        let bubble = album(app, "uploading")
        XCTAssertTrue(bubble.waitForExistence(timeout: 10), "no uploading album")
        return (app, bubble)
    }

    /// The system player's close button ("Close", "Done" on earlier
    /// systems), not the viewer's.
    private func playerClose(_ app: XCUIApplication) -> XCUIElement {
        app.buttons.matching(NSPredicate(format: "(label == %@ OR label == %@) AND identifier != %@",
                                         "Close", "Done", "viewer.close")).firstMatch
    }

    /// The system player's video.
    private func playerVideo(_ app: XCUIApplication) -> XCUIElement {
        app.otherElements.matching(NSPredicate(format: "label == %@", "Video")).firstMatch
    }

    /// Waits for the system player, then closes it with its own button.
    /// Its controls hide after a while: a tap above the video (away from
    /// its Play/Pause) shows them again.
    private func closePlayer(_ app: XCUIApplication) {
        let video = playerVideo(app)
        XCTAssertTrue(video.waitForExistence(timeout: 10), "the video did not play full screen")
        let close = playerClose(app)
        for _ in 1...3 where !(close.exists && close.isHittable) {
            app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.25)).tap()
            _ = close.waitForExistence(timeout: 2)
        }
        XCTAssertTrue(close.isHittable, "the player has no Close")
        close.tap()
        XCTAssertTrue(video.waitForNonExistence(timeout: 5), "the player did not close")
    }

    func testSeededMixedAlbumShowsDuration() {
        let (app, bubble) = openMixedAlbum()
        XCTAssertEqual(app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@",
                                                                            "albumBubble.")).count, 1)
        // One element: its items, its upload and its caption are its value.
        let said = value(bubble)
        XCTAssertTrue(said.contains("3 items"), said)
        XCTAssertTrue(said.contains("uploading"), said)
        XCTAssertTrue(said.contains("Plage"), said)
        // The duration badge shows while uploading too (H-V3). It is drawn
        // inside the bubble, never a VoiceOver element of its own: XCUITest
        // lists the bubble's drawn text (its caption too) under the bubble,
        // and nothing outside it says "0:03".
        let duration = NSPredicate(format: "label == %@", "0:03")
        XCTAssertTrue(bubble.descendants(matching: .any).matching(duration).firstMatch.exists,
                      "no duration on the uploading video")
        XCTAssertEqual(app.descendants(matching: .any).matching(duration).count,
                       bubble.descendants(matching: .any).matching(duration).count,
                       "the duration is an element of its own")
        // The upload can be cancelled: the ring's Cancel, inside the bubble
        // (its named action is AlbumBubbleTests': XCUITest lists none).
        XCTAssertTrue(bubble.buttons["Cancel"].exists, "no Cancel on the uploading album")
    }

    /// The video cell (the third, bottom right of one wide over two) plays
    /// full screen while the album uploads; the album is where it was after.
    func testVideoCellPlaysFullScreen() {
        let (app, bubble) = openMixedAlbum()
        let before = bubble.frame
        // The grid is as tall as it is wide; its second row's right cell, by
        // its own frame, away from the overlay at the grid's centre (F28).
        let side = before.width
        bubble.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: side * 0.8, dy: side * 0.85))
            .tap()
        closePlayer(app)
        XCTAssertTrue(app.textFields["Message"].waitForExistence(timeout: 5), "the conversation is not back")
        XCTAssertTrue(bubble.waitForExistence(timeout: 5), "the album is not uploading any more")
        XCTAssertEqual(bubble.frame, before, "the album moved")
    }

    /// The viewer pages from a photo to the video: its page offers Play, no
    /// zoom (a double tap neither zooms nor plays), and a swipe down closes.
    func testViewerPagesToVideo() {
        let (app, bubble) = openMixedAlbum()
        // The first photo: the wide top cell, above the overlay.
        bubble.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.1)).tap()
        XCTAssertTrue(app.buttons["viewer.close"].waitForExistence(timeout: 5), "the viewer did not open")
        XCTAssertEqual(title(app), "1 of 3")
        for page in 0..<2 {
            let shown = app.descendants(matching: .any)["viewer.page.\(page)"]
            XCTAssertTrue(shown.waitUntilStill(), "page \(page) did not settle")
            shown.swipeLeft()
        }
        let titleElement = app.descendants(matching: .any)["viewer.title"]
        XCTAssertTrue(titleElement.waitUntil({ $0.label == "3 of 3" }), "not on the video: \(title(app))")
        let page = app.descendants(matching: .any)["viewer.page.2"]
        XCTAssertTrue(page.waitUntilStill(), "the video page did not settle")
        let play = app.buttons["viewer.play"]
        XCTAssertTrue(play.waitForExistence(timeout: 5), "no Play on the video page")
        XCTAssertEqual(play.label, "Play")
        let at = play.frame
        // Away from Play, which a tap runs.
        page.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.8)).doubleTap()
        XCTAssertFalse(playerVideo(app).waitForExistence(timeout: 2), "a double tap played the video")
        XCTAssertEqual(title(app), "3 of 3")
        XCTAssertEqual(play.frame, at, "a double tap zoomed the video page")
        page.swipeDown(velocity: .fast)
        XCTAssertTrue(app.buttons["viewer.close"].waitForNonExistence(timeout: 5), "a swipe down did not close")
        XCTAssertTrue(bubble.exists)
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
