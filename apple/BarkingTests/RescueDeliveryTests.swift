import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// The rescued state (spec invitations/rescue §10): a rescue copy carrying
/// the message left and no receipt came back. Its glyph, its word, how
/// VoiceOver reads it, the legend, and "Awaiting acceptance".
@MainActor
final class RescueDeliveryTests: XCTestCase {
    private let utc = TimeZone(identifier: "UTC")!
    /// 2026-11-27 14:02:00 UTC.
    private let rescueAt: UInt64 = 1_795_788_120

    private func lang(_ code: String) throws -> (bundle: Bundle, locale: Locale) {
        let path = try XCTUnwrap(Bundle.main.path(forResource: code, ofType: "lproj"))
        return (try XCTUnwrap(Bundle(path: path)), Locale(identifier: code))
    }

    private func delivery(_ state: DeliveryState) -> Delivery {
        Delivery(state: state, sealedAt: rescueAt - 50 * 3_600, depositedAt: rescueAt - 50 * 3_600 + 34,
                 receivedAt: nil, expiredAt: nil, devices: 1, devicesReceived: 0, devicesLeft: 1, devicesPending: 0)
    }

    // MARK: Glyph

    /// A life buoy, filled like the not-delivered triangle, in the warn tint (never red).
    func testRescuedGlyphIsLifepreserverFillWarn() {
        XCTAssertEqual(DeliveryState.rescued.symbol, "lifepreserver.fill")
        XCTAssertNotNil(UIImage(systemName: DeliveryState.rescued.symbol), "the symbol exists")
        XCTAssertFalse(DeliveryState.rescued.isDouble)
        XCTAssertEqual(DeliveryState.rescued.tintToken, "warnFg")
        XCTAssertEqual(DeliveryState.rescued.tint, .warnFg)
        // The same filled family as the triangle.
        XCTAssertTrue(DeliveryState.notDelivered.symbol.hasSuffix(".fill"))
        XCTAssertTrue(DeliveryState.rescued.symbol.hasSuffix(".fill"))
    }

    /// Ink pixels of a glyph drawn black on clear (`scale` pixels per point).
    private func ink<V: View>(_ view: V, scale: CGFloat = 3) throws -> Int {
        let renderer = ImageRenderer(content: view.frame(width: 24, height: 24).foregroundStyle(Color.black))
        renderer.scale = scale
        let cg = try XCTUnwrap(renderer.cgImage)
        let data = try XCTUnwrap(cg.dataProvider?.data as Data?)
        var count = 0
        for y in 0..<cg.height { for x in 0..<cg.width where data[y * cg.bytesPerRow + x * 4 + 3] > 40 { count += 1 } }
        return count
    }

    /// At 12 pt, beside `clock` (Pending), the filled buoy carries clearly
    /// more ink than the clock's outline: the two read apart by shape too,
    /// not only by tint. (The repository has no snapshot tests; this
    /// measures the same thing.)
    func testRescuedGlyphStandsApartFromClockAt12pt() throws {
        let font = Font.system(size: 12, weight: .semibold)
        let clock = try ink(DeliveryState.pending.symbolView(size: 12).font(font))
        let buoy = try ink(DeliveryState.rescued.symbolView(size: 12).font(font))
        XCTAssertGreaterThan(clock, 0)
        XCTAssertGreaterThan(Double(buoy), Double(clock) * 1.3, "buoy \(buoy) px, clock \(clock) px")
    }

    // MARK: Word and VoiceOver

    func testRescuedWordInBothLanguages() throws {
        let en = try lang("en"), fr = try lang("fr")
        XCTAssertEqual(DeliveryState.rescued.wordString(bundle: en.bundle, locale: en.locale), "Rescue sent")
        XCTAssertEqual(DeliveryState.rescued.wordString(bundle: fr.bundle, locale: fr.locale), "Secours envoyé")
    }

    /// The word first, then the day and time the rescue copy left.
    func testRescuedSpokenStartsWithWord() throws {
        let en = try lang("en"), fr = try lang("fr")
        let d = delivery(.rescued)
        let at = Date(timeIntervalSince1970: TimeInterval(rescueAt))
        let spokenFr = d.state.spoken(d, rescueSentAt: at, bundle: fr.bundle, locale: fr.locale, timeZone: utc)
        XCTAssertEqual(spokenFr, "Secours envoyé le 27 nov. à 14:02. Pas encore reçu.")
        let spokenEn = d.state.spoken(d, rescueSentAt: at, bundle: en.bundle, locale: en.locale, timeZone: utc)
        XCTAssertTrue(spokenEn.hasPrefix("Rescue sent on Nov 27"), spokenEn)
        XCTAssertTrue(spokenEn.hasSuffix(". Not received yet."), spokenEn)
        // Without its date (a bubble holds no rescue time), the word alone:
        // never the contact packet's deposit time passed off as the rescue's.
        XCTAssertEqual(d.state.spoken(d, bundle: fr.bundle, locale: fr.locale, timeZone: utc), "Secours envoyé")
    }

    /// The bubble's VoiceOver value: its delivery carries the rescue time,
    /// and the conversation passes it on.
    func testRescuedBubbleSpeaksTheRescueDate() throws {
        let fr = try lang("fr"), en = try lang("en")
        var d = delivery(.rescued)
        d.rescueSentAt = rescueAt
        let item = ConversationModel.Item(id: 7, outgoing: true, text: "On se voit au marché",
                                          at: Date(timeIntervalSince1970: TimeInterval(d.sealedAt)), delivery: d)
        let spokenFr = ConversationView.spoken(item, bundle: fr.bundle, locale: fr.locale)
        XCTAssertTrue(spokenFr.hasPrefix("Secours envoyé le "), spokenFr)
        XCTAssertTrue(spokenFr.hasSuffix(". Pas encore reçu."), spokenFr)
        let spokenEn = ConversationView.spoken(item, bundle: en.bundle, locale: en.locale)
        XCTAssertTrue(spokenEn.hasPrefix("Rescue sent on "), spokenEn)
        XCTAssertTrue(spokenEn.hasSuffix(". Not received yet."), spokenEn)
    }

    // MARK: Legend

    func testLegendShowsRescuedOnlyWhenCurrent() {
        let normal: [DeliveryState] = [.pending, .onNetwork, .received]
        for shown in [DeliveryState.pending, .onNetwork, .received] {
            XCTAssertEqual(DeliveryLegend.states(current: shown), normal, "\(shown)")
        }
        XCTAssertEqual(DeliveryLegend.states(current: .rescued), [.pending, .onNetwork, .rescued, .received])
        XCTAssertEqual(DeliveryLegend.states(current: .notDelivered), normal + [.notDelivered])
        // The warn chip, like Not delivered.
        XCTAssertTrue(DeliveryLegend.isWarn(.rescued))
        XCTAssertTrue(DeliveryLegend.isWarn(.notDelivered))
        XCTAssertFalse(DeliveryLegend.isWarn(.onNetwork))
    }

    // MARK: Awaiting acceptance

    /// The invitation is unanswered: only "On the network" reads "Awaiting acceptance".
    func testAwaitingAcceptanceReplacesOnNetworkOnly() throws {
        let en = try lang("en"), fr = try lang("fr")
        XCTAssertEqual(DeliveryState.onNetwork.wordString(awaitingAcceptance: true, bundle: en.bundle, locale: en.locale),
                       "Awaiting acceptance")
        XCTAssertEqual(DeliveryState.onNetwork.wordString(awaitingAcceptance: true, bundle: fr.bundle, locale: fr.locale),
                       "En attente d’acceptation")
        XCTAssertEqual(DeliveryState.onNetwork.wordString(awaitingAcceptance: false, bundle: en.bundle, locale: en.locale),
                       "On the network")
        for state in [DeliveryState.pending, .rescued, .received, .notDelivered] {
            XCTAssertEqual(state.wordString(awaitingAcceptance: true, bundle: en.bundle, locale: en.locale),
                           state.wordString(bundle: en.bundle, locale: en.locale), "\(state)")
        }
    }
}
