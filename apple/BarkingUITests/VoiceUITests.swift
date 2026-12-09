import XCTest

/// Voice messages in the conversation (spec partie E, spec H
/// "Enregistrement", "Bulles"): hold the microphone to record, slide left
/// to cancel, slide up to lock, review before sending; the VoiceOver path
/// of two taps; the `voice` seed, a 3 s voice sent to Sam and still
/// uploading (UI tests have no network). Every app records with the fake
/// microphone (`-BarkingUITestFakeMic`): the simulator has none.
@MainActor
final class VoiceUITests: XCTestCase {
    override func setUp() { continueAfterFailure = false }

    /// `VoiceBubble`'s horizontal padding and its 44 pt control slot, at
    /// the bubble's leading edge, vertically centred in a bubble with no
    /// quote nor caption.
    private static let bubblePadding: CGFloat = 12
    private static let controlSide: CGFloat = 44

    private func launch(_ scenario: String = "ready", extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication.seeded(scenario, extra: ["-BarkingUITestFakeMic"] + extra)
        app.launch()
        return app
    }

    /// Every voice bubble on screen (`voiceBubble.<state>`).
    private func bubbles(_ app: XCUIApplication) -> XCUIElementQuery {
        app.descendants(matching: .any).matching(NSPredicate(format: "identifier BEGINSWITH %@", "voiceBubble."))
    }

    private func mic(_ app: XCUIApplication) -> XCUIElement { app.descendants(matching: .any)["composer.mic"] }

    /// The microphone's centre, where a press starts.
    private func micCentre(_ app: XCUIApplication) -> XCUICoordinate {
        let mic = mic(app)
        XCTAssertTrue(mic.waitForExistence(timeout: 5), "no microphone in the composer")
        return mic.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
    }

    /// Holds the microphone, slides up past the lock and lifts: recording,
    /// locked.
    private func lock(_ app: XCUIApplication) {
        let start = micCentre(app)
        start.press(forDuration: 1.0, thenDragTo: start.withOffset(CGVector(dx: 0, dy: -90)))
        XCTAssertTrue(app.buttons["voice.stop"].waitForExistence(timeout: 5), "the recording did not lock")
    }

    /// Waits until the locked row says at least `seconds` of recording.
    private func recordAtLeast(_ app: XCUIApplication, seconds: Int) {
        let row = app.descendants(matching: .any).matching(identifier: "Recording").firstMatch
        let recorded = row.waitUntil({ element in
            let said = element.value as? String ?? ""
            return Int(said.prefix { $0.isNumber }).map { $0 >= seconds } ?? false
        })
        XCTAssertTrue(recorded, "the recording did not reach \(seconds) s")
    }

    private func label(_ e: XCUIElement) -> String { e.label }

    func testHoldSendsVoice() {
        let app = launch()
        openSamChat(app)
        micCentre(app).press(forDuration: 1.5)
        let bubble = bubbles(app).firstMatch
        XCTAssertTrue(bubble.waitForExistence(timeout: 10), "no voice bubble after a hold")
        XCTAssertTrue(bubble.label.hasPrefix("Voice message"), bubble.label)
        XCTAssertEqual(bubbles(app).count, 1)
    }

    /// The fake microphone's clock runs ten times slower here: the 0.2 s
    /// press is 20 ms to the recorder, under the minimum on any runner.
    func testShortPressShowsHint() {
        let app = launch(extra: ["-BarkingUITestSlowMic"])
        let field = openSamChat(app)
        micCentre(app).press(forDuration: 0.2)
        XCTAssertTrue(app.staticTexts["Hold to record"].waitForExistence(timeout: 5), "no hint after a short press")
        XCTAssertFalse(bubbles(app).firstMatch.exists, "a short press sent a voice")
        XCTAssertTrue(field.exists)
    }

    func testSlideLeftCancels() {
        let app = launch()
        openSamChat(app)
        let start = micCentre(app)
        start.press(forDuration: 1.0, thenDragTo: start.withOffset(CGVector(dx: -150, dy: 0)))
        XCTAssertTrue(app.textFields["Message"].waitForExistence(timeout: 5), "the field is not back")
        XCTAssertFalse(app.buttons["voice.send"].exists, "a draft was kept")
        XCTAssertFalse(bubbles(app).firstMatch.exists, "a cancelled voice was sent")
    }

    func testLockListenDeleteThenSend() {
        let app = launch()
        openSamChat(app)
        lock(app)
        // Long enough to still be playing when the label is read.
        recordAtLeast(app, seconds: 4)
        app.buttons["voice.stop"].tap()
        let listen = app.buttons["voice.listen"]
        XCTAssertTrue(listen.waitForExistence(timeout: 5), "no Listen again in review")
        XCTAssertTrue(app.buttons["voice.delete"].exists, "no Delete in review")
        XCTAssertTrue(app.buttons["voice.send"].exists, "no Send in review")
        listen.tap()
        XCTAssertTrue(listen.waitUntil({ $0.label == "Pause" }, timeout: 5), "Listen again did not play: \(listen.label)")
        app.buttons["voice.delete"].tap()
        XCTAssertTrue(app.textFields["Message"].waitForExistence(timeout: 5), "the field is not back after Delete")
        XCTAssertFalse(bubbles(app).firstMatch.exists, "a deleted draft was sent")
        lock(app)
        app.buttons["voice.stop"].tap()
        let send = app.buttons["voice.send"]
        XCTAssertTrue(send.waitForExistence(timeout: 5), "no Send in review")
        send.tap()
        XCTAssertTrue(bubbles(app).firstMatch.waitForExistence(timeout: 10), "no voice bubble after Send")
        XCTAssertEqual(bubbles(app).count, 1)
    }

    func testVoiceOverPath() {
        let app = launch(extra: ["-BarkingUITestVoiceOver"])
        openSamChat(app)
        let mic = mic(app)
        XCTAssertTrue(mic.waitForExistence(timeout: 5), "no microphone in the composer")
        mic.tap()
        XCTAssertTrue(mic.waitUntil({ $0.label == "Stop recording" }, timeout: 5),
                      "the microphone did not become Stop recording: \(mic.label)")
        recordAtLeast(app, seconds: 1)
        mic.tap()
        let send = app.buttons["voice.send"]
        XCTAssertTrue(send.waitForExistence(timeout: 5), "the second tap did not stop into review")
        XCTAssertTrue(app.buttons["voice.listen"].exists, "no Listen again in review")
        send.tap()
        XCTAssertTrue(bubbles(app).firstMatch.waitForExistence(timeout: 10), "no voice bubble after Send")
        XCTAssertEqual(bubbles(app).count, 1)
    }

    func testBackgroundKeepsDraft() {
        let app = launch()
        openSamChat(app)
        lock(app)
        recordAtLeast(app, seconds: 1)
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: 10), "the app did not go to the background")
        app.activate()
        XCTAssertTrue(app.buttons["voice.send"].waitForExistence(timeout: 10), "no review draft after the background")
        XCTAssertTrue(app.buttons["voice.listen"].exists, "no Listen again in review")
        XCTAssertFalse(bubbles(app).firstMatch.exists, "the background sent the voice")
    }

    /// The `voice` seed: my voice, still uploading, shows its upload state
    /// and offers Cancel (pre-flight F17).
    func testSeededVoiceUploads() {
        let app = launch("voice")
        app.tabBars.buttons["Chats"].tap()
        openChat(app, "Sam")
        let bubble = app.descendants(matching: .any)["voiceBubble.uploading"]
        XCTAssertTrue(bubble.waitForExistence(timeout: 10), "no uploading voice")
        XCTAssertEqual(bubbles(app).count, 1)
        XCTAssertTrue(bubble.label.hasPrefix("Voice message"), bubble.label)
        let said = bubble.value as? String ?? ""
        XCTAssertTrue(said.contains("uploading"), said)
        // XCUITest can neither list nor perform VoiceOver's named actions
        // (the bubble's "Cancel" is `VoiceBubbleTests.testSpokenLabel`'s),
        // and the ring's Cancel is no element of its own (one element per
        // bubble, spec H): it is tapped where the bubble draws its control
        // slot, and the voice goes.
        bubble.tapControlSlot(padding: Self.bubblePadding, side: Self.controlSide, in: app)
        let gone = bubble.waitForNonExistence(timeout: 10)
        if !gone { print("SLOTTREE>>>\n\(app.debugDescription)\n<<<SLOTTREE") }
        XCTAssertTrue(gone, "Cancel did not remove the voice")
        XCTAssertFalse(app.buttons["Details"].exists, "the slot tap opened the message's menu")
        XCTAssertEqual(bubbles(app).count, 0)
        XCTAssertTrue(app.textFields["Message"].isHittable, "the conversation is not on screen")
    }
}
