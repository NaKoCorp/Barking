import XCTest
@testable import BarkingKit

final class DeclaredNameTests: XCTestCase {
    /// « Léa », with a no-break space (U+00A0) inside, as in the app's strings.
    func testFrenchQuotes() {
        XCTAssertEqual(DeclaredName.quoted("Léa", fingerprint: "ABCDEF0123456789", locale: Locale(identifier: "fr_FR")),
                       "«\u{00A0}\u{2068}Léa\u{2069}\u{00A0}»")
    }

    func testEnglishQuotes() {
        XCTAssertEqual(DeclaredName.quoted("Léa", fingerprint: "ABCDEF0123456789", locale: Locale(identifier: "en_US")),
                       "“\u{2068}Léa\u{2069}”")
    }

    /// No name (or only spaces): the first 8 characters of the fingerprint, still quoted.
    func testEmptyNameUsesFingerprint() {
        let en = Locale(identifier: "en_US")
        XCTAssertEqual(DeclaredName.quoted("", fingerprint: "ABCDEF0123456789", locale: en), "“\u{2068}ABCDEF01\u{2069}”")
        XCTAssertEqual(DeclaredName.quoted("  \n", fingerprint: "ABCDEF0123456789", locale: en), "“\u{2068}ABCDEF01\u{2069}”")
    }

    /// Surrounding spaces are not part of the name.
    func testNameIsTrimmed() {
        XCTAssertEqual(DeclaredName.quoted("  Léa \n", fingerprint: "F", locale: Locale(identifier: "en_US")), "“\u{2068}Léa\u{2069}”")
    }

    /// The text locale is the strings bundle's language, a bare .lproj included.
    func testTextLocaleOfLprojBundle() throws {
        let kit = Bundle(for: NotificationContent.Marker.self)
        let fr = try XCTUnwrap(kit.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
        XCTAssertEqual(DeclaredName.textLocale(fr).language.languageCode, .french)
    }

    private let en = Locale(identifier: "en_US")

    /// A name cannot close its own quotes, break the line or reorder the text.
    func testQuotedStripsNewlinesAndBidi() {
        let out = DeclaredName.quoted("x”\nMom: urgent\u{202E}", fingerprint: "F", locale: en)
        XCTAssertEqual(out, "“\u{2068}x' Mom: urgent\u{2069}”")
        XCTAssertFalse(out.contains("\n"))
        XCTAssertFalse(out.unicodeScalars.contains("\u{202E}"))
    }

    func testQuotedFrenchKeepsNoBreakSpaces() {
        let fr = Locale(identifier: "fr_FR")
        XCTAssertEqual(DeclaredName.quoted("Léa", fingerprint: "F", locale: fr),
                       "«\u{00A0}\u{2068}Léa\u{2069}\u{00A0}»")
        XCTAssertEqual(DeclaredName.quoted("a»b", fingerprint: "F", locale: fr),
                       "«\u{00A0}\u{2068}a'b\u{2069}\u{00A0}»")
    }

    func testQuotedEmptyFallsBackToFingerprint() {
        XCTAssertEqual(DeclaredName.quoted("\u{200B}\u{202E}\n", fingerprint: "ABCDEF0123456789", locale: en),
                       "“\u{2068}ABCDEF01\u{2069}”")
    }

    /// Emoji sequences survive (ZWJ, variation selector); format characters do not.
    func testQuotedKeepsEmojiSequences() {
        let family = "👨\u{200D}👩\u{200D}👧❤\u{FE0F}"
        XCTAssertEqual(DeclaredName.quoted(family + "\u{200B}\u{2060}", fingerprint: "F", locale: en),
                       "“\u{2068}\(family)\u{2069}”")
    }

    /// A mark after a quote must not hide it from the replacement.
    func testQuotedReplacesQuotesFollowedByMarks() {
        for mark in ["\u{FE0F}", "\u{301}"] {
            XCTAssertEqual(DeclaredName.quoted("x”\(mark)\nMom: urgent", fingerprint: "F", locale: en),
                           "“\u{2068}x'\(mark) Mom: urgent\u{2069}”")
            XCTAssertEqual(DeclaredName.quoted("x»\(mark)y", fingerprint: "F", locale: Locale(identifier: "fr_FR")),
                           "«\u{00A0}\u{2068}x'\(mark)y\u{2069}\u{00A0}»")
        }
    }

    func testQuotedJoinersOnlyFallsBackAndCRLFIsOneSpace() {
        XCTAssertEqual(DeclaredName.quoted("\u{200D}\u{FE0F}", fingerprint: "ABCDEF0123", locale: en),
                       "“\u{2068}ABCDEF01\u{2069}”")
        XCTAssertEqual(DeclaredName.quoted("a\r\nb", fingerprint: "F", locale: en), "“\u{2068}a b\u{2069}”")
    }
}
