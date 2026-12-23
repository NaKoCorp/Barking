import SwiftUI
import UIKit
import XCTest
@testable import Barking
import BarkingKit

/// Welcome and its sky, the choice of a way back, the link sheet's
/// countdown, the recover paste and the copy polish.
@MainActor
final class WelcomeTests: XCTestCase {
    private let en = Locale(identifier: "en_US")
    private let fr = Locale(identifier: "fr_FR")

    // MARK: The sky

    /// The large sky from its 164 pt and its margins, the low one from its
    /// 68 pt and its margins, else none: never a sky cut or squeezed.
    func testTheSkyFollowsTheFreeHeight() {
        let margins = 2 * WelcomeSky.margin
        XCTAssertEqual(WelcomeSky.choose(free: 400), "route")
        XCTAssertEqual(WelcomeSky.choose(free: 164 + margins), "route")
        XCTAssertEqual(WelcomeSky.choose(free: 163 + margins), "welcome-low")
        XCTAssertEqual(WelcomeSky.choose(free: 68 + margins), "welcome-low")
        XCTAssertNil(WelcomeSky.choose(free: 67 + margins))
        XCTAssertNil(WelcomeSky.choose(free: 0))
    }

    /// A sky whose labels do not fit would leave a hole: the next one takes
    /// its place.
    func testASkyWhoseLabelsDoNotFitGivesWay() {
        XCTAssertEqual(WelcomeSky.choose(free: 400) { $0 != "route" }, "welcome-low")
        XCTAssertNil(WelcomeSky.choose(free: 400) { _ in false })
    }

    func testTheHeightsAreThoseOfTheScenes() throws {
        XCTAssertEqual(WelcomeSky.heights.map(\.id), ["route", "welcome-low"])
        for (id, height) in WelcomeSky.heights {
            let scene = try XCTUnwrap(SkyScene.load(id), id)
            XCTAssertEqual(CGFloat(scene.drawing.rows) * DotSky.pitch, height, id)
        }
    }

    /// The height Welcome needs without its sky, at a width, in a language.
    private func height(width: CGFloat, _ locale: Locale) -> CGFloat {
        let screen = WelcomeView(onCreate: {}, onExisting: {})
            .environment(AppSettings(defaults: UserDefaults(suiteName: "test.\(UUID())")!))
            .environment(\.locale, locale)
            .dynamicTypeSize(.large)
            .fixedSize(horizontal: false, vertical: true)
        return UIHostingController(rootView: screen).sizeThatFits(in: CGSize(width: width, height: 5000)).height
    }

    /// The smallest iPhone (375 × 667, 20 pt of status bar) keeps the low sky
    /// at the default text size, in both languages; a current one (393 × 852,
    /// 59 pt above and 34 below) has the large one.
    func testEveryPhoneHasItsSkyAtTheDefaultSize() {
        for locale in [en, fr] {
            let small = 667 - 20 - height(width: 375, locale) + WelcomeSky.gap
            XCTAssertEqual(WelcomeSky.choose(free: small), "welcome-low", "\(small) pt free in \(locale.identifier)")
            let current = 852 - 59 - 34 - height(width: 393, locale) + WelcomeSky.gap
            XCTAssertEqual(WelcomeSky.choose(free: current), "route", "\(current) pt free in \(locale.identifier)")
        }
    }

    // MARK: The choice of a way back

    /// Each choice is one button: its title, then what comes back. Its scene
    /// is not read on top.
    func testEachChoiceIsOneButton() throws {
        let screen = IdentityChoiceView(onDevice: {}, onWords: {}).environment(\.locale, en)
        let device = ["I still have my other device", "Your identity and your contacts", "Your history, if you choose it",
                      "It must be your admin device: the one where you created or recovered your identity, or the one you handed that role to."]
        let words = ["I only have my 24 words", "Your identity", "Your contacts, if you had turned on their backup",
                     "Your history does not come back"]
        for lines in [device, words] {
            let label = lines.joined(separator: ", ")
            let button = try XCTUnwrap(AccessibilityProbe.element(labelled: label, in: screen), label)
            XCTAssertTrue(button.accessibilityTraits.contains(.button))
        }
        for id in ["second-device", "key-again"] {
            let title = try XCTUnwrap(SkyScene.load(id)).title(en)
            XCTAssertNil(AccessibilityProbe.element(labelled: title, in: screen), "\(title) is read on top")
        }
    }

    // MARK: Link a new device (U-28)

    /// The offer's own expiry: postcard (root 32, secret 32, varint seconds).
    func testOfferExpiryIsReadFromTheOffer() {
        let seconds: UInt64 = 1_799_999_999
        var bytes = Data(repeating: 0xAB, count: 64)
        var v = seconds
        repeat {
            var b = UInt8(v & 0x7F)
            v >>= 7
            if v != 0 { b |= 0x80 }
            bytes.append(b)
        } while v != 0
        XCTAssertEqual(LinkOfferExpiry.date(of: bytes), Date(timeIntervalSince1970: TimeInterval(seconds)))
        XCTAssertNil(LinkOfferExpiry.date(of: Data(repeating: 0, count: 64)), "no date")
        XCTAssertNil(LinkOfferExpiry.date(of: bytes + Data([1])), "trailing byte")
        XCTAssertNil(LinkOfferExpiry.date(of: Data(repeating: 0xFF, count: 80)), "unterminated varint")
    }

    func testCountdown() {
        let expiry = Date(timeIntervalSince1970: 10_000)
        XCTAssertEqual(LinkCountdown.of(now: expiry.addingTimeInterval(-582), expiry: expiry, reduceMotion: false), .live("09:42"))
        XCTAssertEqual(LinkCountdown.of(now: expiry.addingTimeInterval(-0.4), expiry: expiry, reduceMotion: false), .live("00:01"))
        XCTAssertEqual(LinkCountdown.of(now: expiry, expiry: expiry, reduceMotion: false), .expired)
        // Reduce Motion: a fixed time, not a ticking clock; still expires.
        XCTAssertEqual(LinkCountdown.of(now: expiry.addingTimeInterval(-582), expiry: expiry, reduceMotion: true), .until(expiry))
        XCTAssertEqual(LinkCountdown.of(now: expiry.addingTimeInterval(1), expiry: expiry, reduceMotion: true), .expired)
    }

    // MARK: Recover paste (carry 5)

    /// A clipboard that counts its reads and can change behind our back.
    private final class FakeClipboard: PhraseClipboard {
        var text: String?
        var changeCount = 1
        var reads = 0
        var changesOnRead = false
        var cleared = false
        init(_ text: String?) { self.text = text }
        var string: String? {
            reads += 1
            if changesOnRead { changeCount += 1 }
            return text
        }
        func clear() { cleared = true; text = nil; changeCount += 1 }
    }

    private var words: [String] { Array(bip39Words().prefix(24)) }
    private func freshDefaults() -> UserDefaults { UserDefaults(suiteName: "test.\(UUID())")! }

    /// The clipboard is read once (one paste prompt on a device), and
    /// cleared when nothing else was copied meanwhile.
    func testPasteReadsOnceThenClears() {
        let board = FakeClipboard(words.joined(separator: " "))
        let m = OnboardingModel(defaults: freshDefaults())
        XCTAssertEqual(RecoverPaste.take(from: board, into: m), .init(result: .filled, cleared: true))
        XCTAssertEqual(board.reads, 1)
        XCTAssertTrue(board.cleared)
        XCTAssertEqual(RecoverPaste.message(for: .init(result: .filled, cleared: true)), "Pasted. The clipboard was cleared.")
    }

    /// Something new was copied after the read: it is not ours to clear,
    /// and the line does not say "cleared".
    func testPasteLeavesAChangedClipboard() {
        let board = FakeClipboard(words.prefix(20).joined(separator: " "))
        board.changesOnRead = true
        let m = OnboardingModel(defaults: freshDefaults())
        let outcome = RecoverPaste.take(from: board, into: m)
        XCTAssertEqual(outcome, .init(result: .wrongCount(20), cleared: false))
        XCTAssertFalse(board.cleared)
        XCTAssertEqual(board.reads, 1)
        XCTAssertEqual(RecoverPaste.message(for: outcome), "Found 20 words; 24 are needed.")
        XCTAssertEqual(RecoverPaste.message(for: .init(result: .filled, cleared: false)), "Pasted.")
        XCTAssertEqual(RecoverPaste.message(for: .init(result: .wrongCount(1), cleared: true)),
                       "Found 1 word; 24 are needed. The clipboard was cleared.")
    }

    /// Digits or blanks hold no word: nothing is cleared, and the line says
    /// "no words", not "no text".
    func testPasteOfNoWords() {
        let m = OnboardingModel(defaults: freshDefaults())
        for text in ["  \n ", "1234 5678"] {
            let board = FakeClipboard(text)
            let outcome = RecoverPaste.take(from: board, into: m)
            XCTAssertEqual(outcome, .init(result: .empty, cleared: false), text)
            XCTAssertFalse(board.cleared)
            XCTAssertEqual(RecoverPaste.message(for: outcome), "The clipboard holds no words.")
        }
    }

    /// Review B5 #5: a read that gives nothing (no text, or "Don't Allow
    /// Paste") claims nothing about the clipboard.
    func testDeniedPasteSaysNothingWasPasted() {
        let board = FakeClipboard(nil)
        let outcome = RecoverPaste.take(from: board, into: OnboardingModel(defaults: freshDefaults()))
        XCTAssertEqual(outcome, .init(result: nil, cleared: false))
        XCTAssertFalse(board.cleared)
        XCTAssertEqual(RecoverPaste.message(for: outcome), "Nothing was pasted.")
        XCTAssertFalse(RecoverPaste.isProblem(outcome))
        XCTAssertTrue(RecoverPaste.isProblem(.init(result: .empty, cleared: false)))
    }

    /// Carry 4: the count of words left is a plural, through the key the
    /// Recover button draws (review B5 #7).
    func testWordsLeftIsAPlural() {
        // LocalizedStringKey's == fails on format arguments: compare what it holds.
        let holds = { (k: LocalizedStringKey?) in String(describing: k) }
        XCTAssertEqual(holds(RecoverView.reason(for: .missing(7))), holds("\(7) words left to fill in."))
        XCTAssertTrue(holds(RecoverView.reason(for: .missing(7))).contains(#"key: "%lld words left to fill in.""#))
        XCTAssertEqual(holds(RecoverView.reason(for: .unknownWord(6))), holds("Word \(6) is not in the word list."))
        XCTAssertNil(RecoverView.reason(for: nil))
        XCTAssertEqual(String(localized: "\(1) words left to fill in."), "1 word left to fill in.")
        XCTAssertEqual(String(localized: "\(7) words left to fill in."), "7 words left to fill in.")
    }
}
