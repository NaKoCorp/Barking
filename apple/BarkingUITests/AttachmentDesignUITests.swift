import XCTest

/// Spec partie H on screen: the thread stays usable at accessibility text
/// sizes, and a bubble keeps its height between states.
@MainActor
final class AttachmentDesignUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// AX3 (`UICTContentSizeCategoryAccessibilityXL`; …XXXL is AX5).
    private static let ax3 = ["-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXL"]

    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    /// Review Focus 3: AX3, Sam unverified with a pending invitation (the
    /// seed's two banners), an album being sent. The banners are the
    /// thread's first rows, so after swiping up the album's Cancel is on
    /// screen and can be tapped. The album must still be uploading to have
    /// a Cancel: `-BarkingUITestAlbumSent` would show it sent, with none.
    func testAX3ThreadShowsAlbumCancel() {
        let app = XCUIApplication.seeded("album", extra: Self.ax3)
        app.launch()
        app.tabBars.buttons["Chats"].tap()
        openChat(app, "Sam")
        let bubble = element(app, "albumBubble.uploading")
        XCTAssertTrue(bubble.waitForExistence(timeout: 10), "no uploading album")
        XCTAssertTrue(element(app, "conversation.unverified").waitForExistence(timeout: 10), "no unverified banner")
        let thread = app.scrollViews["conversation.thread"]
        XCTAssertTrue(thread.waitForExistence(timeout: 5), "no thread")
        // AX3 took effect: the banner is one of the thread's rows, not pinned above it.
        XCTAssertTrue(thread.descendants(matching: .any)["conversation.unverified"].exists,
                      "the banners are pinned above the thread: the text size is not an accessibility size")
        thread.swipeUp()
        thread.swipeUp()
        let cancel = bubble.buttons["Cancel"]
        XCTAssertTrue(cancel.waitForExistence(timeout: 5), "no Cancel on the uploading album")
        cancel.waitUntilStill()
        let window = app.windows.firstMatch.frame
        XCTAssertTrue(window.contains(cancel.frame), "Cancel is cut: \(cancel.frame) in \(window)")
        XCTAssertTrue(cancel.isHittable, "Cancel out of reach: \(cancel.frame)")
        let field = app.textFields["Message"]
        XCTAssertTrue(field.waitForExistence(timeout: 5), "no composer field")
        XCTAssertLessThanOrEqual(cancel.frame.maxY, field.frame.minY, "Cancel under the composer")
        add(XCTAttachment(screenshot: app.screenshot()))
    }

    /// Spec H, reserved space: my voice keeps its height when its upload
    /// ends. UI tests have no network, so the `voice` seed stays uploading;
    /// the same seed read as sent (`-BarkingUITestAlbumSent`) is the after.
    /// Default text size (at AX sizes a transfer line may wrap: ruled).
    func testVoiceBubbleHeightStable() {
        let uploading = voiceBubbleHeight(state: "uploading", extra: [])
        let sent = voiceBubbleHeight(state: "play", extra: ["-BarkingUITestAlbumSent"])
        XCTAssertGreaterThan(uploading, 0)
        XCTAssertEqual(uploading, sent, accuracy: 0.5, "the voice bubble changed height when sent")
    }

    /// The `voice` seed's bubble in `state`, its height once still.
    private func voiceBubbleHeight(state: String, extra: [String]) -> CGFloat {
        let app = XCUIApplication.seeded("voice", extra: extra)
        app.launch()
        app.tabBars.buttons["Chats"].tap()
        openChat(app, "Sam")
        let bubble = element(app, "voiceBubble.\(state)")
        XCTAssertTrue(bubble.waitForExistence(timeout: 10), "no voice bubble \(state)")
        bubble.waitUntilStill()
        let height = bubble.frame.height
        add(XCTAttachment(screenshot: app.screenshot()))
        app.terminate()
        return height
    }
}
