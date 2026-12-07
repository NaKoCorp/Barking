import XCTest
@testable import Barking

/// A video's duration on its badge, for VoiceOver, and a compression's
/// whole percent (plan, Task 5).
final class DurationTextTests: XCTestCase {
    private let en = Locale(identifier: "en")
    private let fr = Locale(identifier: "fr")

    func testClockUnderAnHourAndFromAnHour() {
        XCTAssertEqual(DurationText.clock(ms: 0), "0:00")
        XCTAssertEqual(DurationText.clock(ms: 42_999), "0:42", "seconds rounded down")
        XCTAssertEqual(DurationText.clock(ms: 725_000), "12:05")
        XCTAssertEqual(DurationText.clock(ms: 3_723_000), "1:02:03")
    }

    func testSpokenInBothLanguages() {
        let english = DurationText.spoken(ms: 62_000, locale: en)
        XCTAssertTrue(english.contains("1 minute"), english)
        XCTAssertTrue(english.contains("2 seconds"), english)
        // French puts a no-break space before a unit.
        let french = DurationText.spoken(ms: 62_000, locale: fr)
            .replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " ")
        XCTAssertTrue(french.contains("1 minute"), french)
        XCTAssertTrue(french.contains("2 secondes"), french)
    }

    func testPercentIsWholeAndRoundedDown() {
        XCTAssertEqual(DurationText.percent(0.42, locale: en), "42%")
        let french = DurationText.percent(0.42, locale: fr)
        XCTAssertTrue(french.hasPrefix("42"), french)
        XCTAssertTrue(french.hasSuffix("%"), french)
        XCTAssertEqual(DurationText.percent(0.999, locale: en), "99%", "100 % only once done")
        XCTAssertEqual(DurationText.percent(0.29, locale: en), "29%", "0.29 × 100 is not 28")
        XCTAssertEqual(DurationText.percent(1, locale: en), "100%")
        XCTAssertEqual(DurationText.percent(0, locale: en), "0%")
    }
}
