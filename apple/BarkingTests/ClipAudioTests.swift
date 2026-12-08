import UIKit
import XCTest
@testable import Barking

/// One clip with sound at a time (spec §7.1).
@MainActor
final class ClipAudioTests: XCTestCase {
    private var applied: [AudioFocus.Role?] = []
    private var focus: AudioFocus!
    /// The app's focus for videos before the test, put back after (T2).
    private var previousFocus: AudioFocus?

    override func setUp() async throws {
        previousFocus = VideoPlayback.focus
        applied = []
        focus = AudioFocus { [weak self] role in self?.applied.append(role) }
    }

    override func tearDown() async throws {
        VideoPlayback.focus = previousFocus
    }

    private func audio() -> ClipAudio { ClipAudio(focus: focus) }

    func testStartingASecondClipMutesTheFirst() {
        let a = audio()
        a.turnOn(1, explicit: false)
        a.turnOn(2, explicit: false)
        XCTAssertEqual(a.sounding, 2)
    }

    func testDisappearingMutes() {
        let a = audio()
        a.turnOn(1, explicit: false)
        a.disappeared(1)
        XCTAssertNil(a.sounding)
        a.turnOn(1, explicit: false)
        a.disappeared(2)
        XCTAssertEqual(a.sounding, 1)
    }

    func testSheetTakesTheSound() {
        let a = audio()
        a.turnOn(1, explicit: false)
        a.turnOn(ClipAudio.sheetID, explicit: true)
        XCTAssertEqual(a.sounding, ClipAudio.sheetID)
    }

    /// Turning off another clip leaves the one sounding.
    func testTurnOffOnlyTheOneSounding() {
        let a = audio()
        a.turnOn(1, explicit: false)
        a.turnOff(2)
        XCTAssertEqual(a.sounding, 1)
        a.turnOff(1)
        XCTAssertNil(a.sounding)
    }

    /// Automatic sound respects the silent switch and other audio
    /// (`.ambient`); `.playback` only after a tap. Off, the session goes.
    func testSessionCategories() {
        let a = audio()
        a.turnOn(1, explicit: false)
        a.turnOn(2, explicit: true)
        a.turnOff(2)
        XCTAssertEqual(applied, [.clip(ambient: true), .clip(ambient: false), nil])
    }

    /// Clip B takes the sound from clip A without the session going in
    /// between (pre-flight F6).
    func testClipReplacesClip() {
        let a = audio()
        a.turnOn(1, explicit: false)
        a.turnOn(2, explicit: false)
        XCTAssertEqual(a.sounding, 2)
        XCTAssertFalse(applied.contains(nil))
        a.turnOff(2)
        XCTAssertNil(a.sounding)
        XCTAssertEqual(applied.last, .some(nil))
    }

    /// Automatic sound waits while a voice is heard: refused, nothing
    /// changes.
    func testAutomaticClipRefusedWhileVoiceHolds() {
        let a = audio()
        a.turnOn(1, explicit: false)
        XCTAssertNotNil(focus.take(.voice) {})
        XCTAssertNil(a.sounding)
        a.turnOn(2, explicit: false)
        XCTAssertNil(a.sounding)
        XCTAssertEqual(focus.holder, .voice)
    }

    /// A video shown mutes the clip that had the sound (the deferred D
    /// issue), and closing it lets the session go.
    func testVideoMutesClip() async throws {
        let a = audio()
        VideoPlayback.focus = focus
        a.turnOn(5, explicit: true)
        XCTAssertEqual(a.sounding, 5)

        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        let host = UIViewController()
        window.rootViewController = host
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        let player = PlayerController()
        var closed = false
        VideoPlayback.present(player, from: host, messageId: 41) { closed = true }
        XCTAssertEqual(VideoPlayback.showing, 41)
        XCTAssertEqual(focus.holder, .video)
        XCTAssertNil(a.sounding)

        // Let the presentation end before dismissing.
        for _ in 0..<100 where player.isBeingPresented {
            try await Task.sleep(for: .milliseconds(20))
        }
        VideoPlayback.dismiss(messageId: 41)
        for _ in 0..<100 where !closed {
            try await Task.sleep(for: .milliseconds(20))
        }
        XCTAssertTrue(closed)
        XCTAssertNil(VideoPlayback.showing)
        XCTAssertNil(focus.holder)
        XCTAssertEqual(applied, [.clip(ambient: false), .video, nil])
    }
}
