import XCTest
@testable import Barking

/// A voice message's words (plan, Task 4): the speeds, what VoiceOver says
/// of a voice bubble and its playback, the remaining time, the haptics.
final class VoiceTextTests: XCTestCase {
    private let en = Locale(identifier: "en")
    private let fr = Locale(identifier: "fr")

    private func bundle(_ lang: String) throws -> Bundle {
        let path = try XCTUnwrap(Bundle.main.path(forResource: lang, ofType: "lproj"))
        return try XCTUnwrap(Bundle(path: path))
    }

    /// French puts a no-break space between a number and its unit; VoiceOver
    /// reads it as a space.
    private func plain(_ text: String) -> String {
        text.replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " ")
    }

    func testRatesCycle() {
        XCTAssertEqual(VoiceRate.allCases, [.normal, .fast, .faster])
        XCTAssertEqual(VoiceRate.normal.next, .fast)
        XCTAssertEqual(VoiceRate.fast.next, .faster)
        XCTAssertEqual(VoiceRate.faster.next, .normal)
        XCTAssertEqual(VoiceRate.fast.rawValue, 1.5)
    }

    func testRateLabelsFollowTheLocale() {
        XCTAssertEqual(VoiceRate.fast.label(locale: fr), "1,5×")
        XCTAssertEqual(VoiceRate.fast.label(locale: en), "1.5×")
        XCTAssertEqual(VoiceRate.faster.label(locale: en), "2×")
        XCTAssertEqual(VoiceRate.normal.label(locale: fr), "1×")
    }

    /// F22: the duration in words, so VoiceOver does not read "0:42" as a time.
    func testSpokenLabel() throws {
        let fb = try bundle("fr"), eb = try bundle("en")
        XCTAssertEqual(plain(VoiceText.spokenLabel(durationMs: 42_000, unplayed: true, bundle: fb, locale: fr)),
                       "Message vocal, 42 secondes, non écouté")
        XCTAssertEqual(plain(VoiceText.spokenLabel(durationMs: 42_000, unplayed: true, bundle: eb, locale: en)),
                       "Voice message, 42 seconds, not played")
        XCTAssertEqual(plain(VoiceText.spokenLabel(durationMs: 42_000, unplayed: false, bundle: fb, locale: fr)),
                       "Message vocal, 42 secondes")
        XCTAssertEqual(VoiceText.spokenLabel(durationMs: nil, unplayed: true, bundle: fb, locale: fr),
                       "Message vocal, non écouté")
        XCTAssertEqual(VoiceText.spokenLabel(durationMs: nil, unplayed: false, bundle: eb, locale: en), "Voice message")
    }

    func testSpokenPlayback() throws {
        let fb = try bundle("fr"), eb = try bundle("en")
        XCTAssertEqual(VoiceText.spokenPlayback(playing: true, positionMs: 12_500, bundle: fb, locale: fr), "en lecture")
        XCTAssertEqual(VoiceText.spokenPlayback(playing: true, positionMs: 0, bundle: eb, locale: en), "playing")
        XCTAssertEqual(plain(VoiceText.spokenPlayback(playing: false, positionMs: 12_500, bundle: fb, locale: fr)),
                       "en pause, 12 secondes")
        XCTAssertEqual(plain(VoiceText.spokenPlayback(playing: false, positionMs: 12_500, bundle: eb, locale: en)),
                       "paused, 12 seconds")
    }

    func testRemainingIsTheRestOnTheClock() {
        XCTAssertEqual(VoiceText.remaining(durationMs: 42_000, positionMs: 12_500), "0:29", "29.5 s rounded down")
        XCTAssertEqual(VoiceText.remaining(durationMs: 42_000, positionMs: 0), "0:42")
        XCTAssertEqual(VoiceText.remaining(durationMs: 42_000, positionMs: 50_000), "0:00", "never negative")
    }

    /// Plan Decisions "haptics": start medium, lock light, cancel warning.
    func testVoiceHaptics() {
        XCTAssertEqual(Haptic.voiceStart.feedback, .impact(weight: .medium))
        XCTAssertEqual(Haptic.voiceLock.feedback, .impact(weight: .light))
        XCTAssertEqual(Haptic.voiceCancel.feedback, .warning)
    }
}
