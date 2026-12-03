import AVFoundation
import XCTest
@testable import Barking

/// One clip with sound at a time (spec §7.1).
@MainActor
final class ClipAudioTests: XCTestCase {
    private var categories: [AVAudioSession.Category?] = []

    private func audio() -> ClipAudio {
        let a = ClipAudio()
        a.session = { [weak self] in self?.categories.append($0) }
        return a
    }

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
        XCTAssertEqual(categories, [.ambient, .playback, nil])
    }
}
