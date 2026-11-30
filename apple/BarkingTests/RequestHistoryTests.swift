import XCTest
@testable import Barking
@testable import BarkingKit

/// The history line of a contact request (list row and request page).
final class RequestHistoryTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)

    private func request(first: TimeInterval, last: TimeInterval, count: UInt32) -> ContactRequestInfo {
        ContactRequestInfo(fingerprint: "a11ce5a1b2c3", displayName: "Léa",
                           firstSeen: UInt64(now.timeIntervalSince1970 - first),
                           lastSeen: UInt64(now.timeIntervalSince1970 - last),
                           inviteCount: count, pendingMessages: 0, hidden: false, unseen: true, nameClash: false)
    }

    private func bundle(_ code: String) throws -> (bundle: Bundle, locale: Locale) {
        let path = try XCTUnwrap(Bundle.main.path(forResource: code, ofType: "lproj"))
        return (try XCTUnwrap(Bundle(path: path)), Locale(identifier: code))
    }

    /// One invitation: "received", dated by its first sight.
    func testHistoryFirst() throws {
        let r = request(first: 3 * 86_400, last: 3 * 86_400, count: 1)
        let en = try bundle("en")
        let ago = RequestHistory.relative(now.addingTimeInterval(-3 * 86_400), now: now, locale: en.locale)
        XCTAssertEqual(RequestHistory.short(r, now: now, bundle: en.bundle, locale: en.locale), "Invitation received \(ago)")
        XCTAssertEqual(RequestHistory.long(r, now: now, bundle: en.bundle, locale: en.locale), ["Invitation received \(ago)"])
        let fr = try bundle("fr")
        let frAgo = RequestHistory.relative(now.addingTimeInterval(-3 * 86_400), now: now, locale: fr.locale)
        XCTAssertEqual(RequestHistory.short(r, now: now, bundle: fr.bundle, locale: fr.locale), "Invitation reçue \(frAgo)")
    }

    /// Resent: "resent", dated by the last one; the long form counts them.
    func testHistoryResent() throws {
        let r = request(first: 5 * 86_400, last: 2 * 3_600, count: 3)
        let en = try bundle("en")
        let ago = RequestHistory.relative(now.addingTimeInterval(-2 * 3_600), now: now, locale: en.locale)
        XCTAssertEqual(RequestHistory.short(r, now: now, bundle: en.bundle, locale: en.locale), "Invitation resent · \(ago)")
        let long = RequestHistory.long(r, now: now, bundle: en.bundle, locale: en.locale)
        XCTAssertEqual(long.first, "Invitation resent · \(ago)")
        XCTAssertTrue(long.contains("3 invitations"), "\(long)")
        let fr = try bundle("fr")
        XCTAssertTrue(RequestHistory.long(r, now: now, bundle: fr.bundle, locale: fr.locale).contains("3 invitations"))
        XCTAssertTrue(RequestHistory.short(r, now: now, bundle: fr.bundle, locale: fr.locale)
            .hasPrefix("Invitation renvoyée · "))
    }

    /// French reads "il y a 2 h", never the bare "-2 h" that the abbreviated
    /// `RelativeDateTimeFormatter` gives (Task 9 tour, fr): the plan's
    /// `Date.RelativeFormatStyle(presentation: .named, unitsStyle: .abbreviated)`.
    func testFrenchRelativeSaysIlYA() throws {
        let fr = Locale(identifier: "fr")
        for secs in [2 * 3_600.0, 3 * 86_400.0] {
            let ago = RequestHistory.relative(now.addingTimeInterval(-secs), now: now, locale: fr)
            XCTAssertTrue(ago.hasPrefix("il y a"), ago)
            XCTAssertFalse(ago.contains("-"), ago)
        }
        let en = RequestHistory.relative(now.addingTimeInterval(-2 * 3_600), now: now, locale: Locale(identifier: "en"))
        XCTAssertTrue(en.hasSuffix("ago"), en)
    }

    /// A request dated after `now` (another device's clock ahead) reads as
    /// now, never "in 2 min".
    func testFutureDateReadsAsNow() throws {
        let en = try bundle("en")
        XCTAssertEqual(RequestHistory.relative(now.addingTimeInterval(120), now: now, locale: en.locale),
                       RequestHistory.relative(now, now: now, locale: en.locale))
        let r = request(first: -120, last: -120, count: 1)
        XCTAssertFalse(RequestHistory.short(r, now: now, bundle: en.bundle, locale: en.locale).contains("in "))
    }

    /// The list row's waiting messages, in a plural.
    func testWaitingMessages() throws {
        let en = try bundle("en")
        XCTAssertEqual(RequestHistory.waiting(2, bundle: en.bundle, locale: en.locale), "2 messages waiting")
        XCTAssertEqual(RequestHistory.waiting(1, bundle: en.bundle, locale: en.locale), "1 message waiting")
        let fr = try bundle("fr")
        XCTAssertEqual(RequestHistory.waiting(2, bundle: fr.bundle, locale: fr.locale), "2 messages en attente")
    }

    /// A request that came through a rescue copy: the history says so, and
    /// its held messages count with the others as "N messages waiting", on
    /// the row as on the page.
    func testRescueRequestShowsOriginAndHeldCount() throws {
        var r = request(first: 3_600, last: 3_600, count: 1)
        r.viaRescue = true
        r.heldCount = 3
        let en = try bundle("en")
        let short = RequestHistory.short(r, now: now, bundle: en.bundle, locale: en.locale)
        XCTAssertEqual(RequestHistory.long(r, now: now, bundle: en.bundle, locale: en.locale),
                       [short, "Arrived as a rescue copy"])
        XCTAssertEqual(RequestHistory.waitingCount(r), 3)
        XCTAssertEqual(RequestHistory.row(r, now: now, bundle: en.bundle, locale: en.locale),
                       short + " · 3 messages waiting")
        let fr = try bundle("fr")
        XCTAssertEqual(RequestHistory.long(r, now: now, bundle: fr.bundle, locale: fr.locale).last,
                       "Arrivée par une copie de secours")

        r.pendingMessages = 2
        XCTAssertEqual(RequestHistory.waitingCount(r), 5, "held and first messages are kept apart")
        let plain = request(first: 3_600, last: 3_600, count: 1)
        XCTAssertEqual(RequestHistory.row(plain, now: now, bundle: en.bundle, locale: en.locale),
                       RequestHistory.short(plain, now: now, bundle: en.bundle, locale: en.locale))
        XCTAssertFalse(RequestHistory.long(plain, now: now, bundle: en.bundle, locale: en.locale)
            .contains("Arrived as a rescue copy"))
    }
}
