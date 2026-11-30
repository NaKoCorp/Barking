import Observation
import XCTest
@testable import Barking
@testable import BarkingKit

/// Sent invitations, readable (invitations/rescue spec §11.1): the line
/// under a contact's name, and "Awaiting acceptance" under my bubbles.
@MainActor
final class InvitationStateTests: XCTestCase {
    private let t0: UInt64 = 1_800_000_000

    private func lang(_ code: String) throws -> (bundle: Bundle, locale: Locale) {
        let path = try XCTUnwrap(Bundle.main.path(forResource: code, ofType: "lproj"))
        return (try XCTUnwrap(Bundle(path: path)), Locale(identifier: code))
    }

    private func date(_ secs: UInt64) -> Date { Date(timeIntervalSince1970: TimeInterval(secs)) }

    private func row(_ line: InviteLine) -> ContactRow {
        ContactRow(fingerprint: "b", name: "Bob", verified: false, inviteLine: line)
    }

    // MARK: Received invitations under Contacts (§11.2)

    /// The Contacts tab leads to every invitation, hidden or not, as soon as
    /// there is one: its count and its "new" dot. With no contact, it sits
    /// above "No contacts yet", which still shows.
    func testInvitationsEntryVisibleWithAnyRequestAboveEmptyState() async {
        let d = FakeDevice()
        let m = ContactsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertFalse(m.showsInvitations, "no invitation, no entry")
        XCTAssertTrue(m.showsEmptyState)

        func request(_ fp: String, hidden: Bool, unseen: Bool) -> ContactRequestInfo {
            ContactRequestInfo(fingerprint: fp, displayName: fp, firstSeen: t0, lastSeen: t0, inviteCount: 1,
                               pendingMessages: 0, hidden: hidden, unseen: unseen, nameClash: false)
        }
        d.requestList = [request("h", hidden: true, unseen: true)]
        await m.reload()
        XCTAssertTrue(m.showsInvitations, "a hidden invitation is enough")
        XCTAssertEqual(m.invitationCount, 1)
        XCTAssertEqual(m.invitationUnseen, 1)
        XCTAssertTrue(m.showsEmptyState, "the entry goes above the empty state, not in its place")

        d.requestList = [request("h", hidden: true, unseen: false), request("v", hidden: false, unseen: true)]
        await m.reload()
        XCTAssertEqual(m.invitationCount, 2, "hidden and visible alike")
        XCTAssertEqual(m.invitationUnseen, 1)
    }

    // MARK: The contact list

    /// The list reads the invitation from the core, and the line reuses the
    /// contact page's texts: sent and unanswered with their age, none
    /// without an invitation.
    func testContactRowShowsSentLine() async throws {
        let en = try lang("en"), fr = try lang("fr")
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: "b", alias: nil, displayName: "Bob", verified: false,
                                 inviteLine: .sent(at: t0))]
        let m = ContactsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        let r = try XCTUnwrap(m.rows.first)
        XCTAssertEqual(r.inviteLine, .sent(at: t0))
        let now = date(t0 + 2 * 3600)
        let ago = RequestHistory.relative(date(t0), now: now, locale: en.locale)
        XCTAssertEqual(r.inviteText(now: now, bundle: en.bundle, locale: en.locale), "Invitation sent · \(ago)")
        let agoFr = RequestHistory.relative(date(t0), now: now, locale: fr.locale)
        XCTAssertEqual(r.inviteText(now: now, bundle: fr.bundle, locale: fr.locale), "Invitation envoyée · \(agoFr)")

        let late = date(t0 + 8 * 86_400)
        let lateAgo = RequestHistory.relative(date(t0), now: late, locale: fr.locale)
        XCTAssertEqual(row(.unanswered(at: t0)).inviteText(now: late, bundle: fr.bundle, locale: fr.locale),
                       "Sans réponse · envoyée \(lateAgo)")
        XCTAssertNil(row(.none).inviteText(now: late, bundle: en.bundle, locale: en.locale))
    }

    /// "Accepted" stays 7 days from when I learned it, then the line goes,
    /// also in a list left open past that (the core only drops it at the
    /// next read).
    func testAcceptedLineHiddenAfter7Days() throws {
        let en = try lang("en"), fr = try lang("fr")
        let accepted = row(.accepted(at: t0))
        XCTAssertEqual(accepted.inviteText(now: date(t0), bundle: en.bundle, locale: en.locale), "Accepted")
        XCTAssertEqual(accepted.inviteText(now: date(t0 + 7 * 86_400 - 1), bundle: fr.bundle, locale: fr.locale),
                       "Acceptée")
        XCTAssertNil(accepted.inviteText(now: date(t0 + 7 * 86_400), bundle: en.bundle, locale: en.locale))
        XCTAssertNil(accepted.inviteText(now: date(t0 + 30 * 86_400), bundle: en.bundle, locale: en.locale))
    }

    /// An acceptance alone brings no message, only the end of a sync: the
    /// list reloads on `.network` too, but only while an invitation waits
    /// for its answer; a reload that finds the same rows redraws nothing.
    func testContactsReloadOnNetwork() async throws {
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: "b", alias: nil, displayName: "Bob", verified: false, inviteLine: .none)]
        let m = ContactsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertTrue(m.reloads(on: .contacts))
        XCTAssertFalse(m.reloads(on: .network), "nothing to wait for")
        XCTAssertFalse(m.reloads(on: .syncStarted))
        for line in [InviteLine.sent(at: t0), .unanswered(at: t0)] {
            d.contactList = [Contact(fingerprint: "b", alias: nil, displayName: "Bob", verified: false, inviteLine: line)]
            await m.reload()
            XCTAssertTrue(m.reloads(on: .network), "\(line)")
        }
        d.contactList = [Contact(fingerprint: "b", alias: nil, displayName: "Bob", verified: false,
                                 inviteLine: .accepted(at: t0))]
        await m.reload()
        XCTAssertFalse(m.reloads(on: .network), "answered")

        // The same rows: no change is published to the list.
        let changes = ChangeCount()
        withObservationTracking { _ = m.rows } onChange: { changes.add() }
        await m.reload()
        XCTAssertEqual(changes.value, 0, "the same list redraws nothing")
        d.contactList = [Contact(fingerprint: "b", alias: "Bobby", displayName: "Bob", verified: false,
                                 inviteLine: .accepted(at: t0))]
        await m.reload()
        XCTAssertEqual(changes.value, 1)
    }

    // MARK: The bubble (ruling R36)

    private func item(_ state: DeliveryState) -> ConversationModel.Item {
        ConversationModel.Item(id: 1, outgoing: true, text: "hi", at: date(t0),
                               delivery: Delivery(state: state, sealedAt: t0, depositedAt: t0 + 2, receivedAt: nil,
                                                  expiredAt: state == .notDelivered ? t0 + 86_400 : nil,
                                                  devices: 1, devicesReceived: 0, devicesLeft: 1, devicesPending: 0))
    }

    /// On the network while the contact has not accepted: the bubble's
    /// Large Content Viewer and its VoiceOver value say "Awaiting
    /// acceptance", as the message sheet does.
    func testAwaitingAcceptanceBubbleWord() throws {
        let en = try lang("en"), fr = try lang("fr")
        let meta = BubbleMeta(state: .onNetwork, at: date(t0), alignment: .trailing, retry: nil,
                              awaitingAcceptance: true)
        XCTAssertEqual(meta.largeContentWord(bundle: en.bundle, locale: en.locale), "Awaiting acceptance")
        XCTAssertEqual(meta.largeContentWord(bundle: fr.bundle, locale: fr.locale), "En attente d’acceptation")
        // The word, then the bubble's time, which VoiceOver does not read
        // elsewhere (R38).
        let utc = TimeZone(identifier: "UTC")!
        func time(_ l: (bundle: Bundle, locale: Locale)) -> String {
            date(t0).formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: l.locale, timeZone: utc))
        }
        XCTAssertEqual(time(fr), "8:00")
        XCTAssertEqual(ConversationView.spoken(item(.onNetwork), awaitingAcceptance: true,
                                               bundle: en.bundle, locale: en.locale, timeZone: utc),
                       "Awaiting acceptance, \(time(en))")
        XCTAssertEqual(ConversationView.spoken(item(.onNetwork), awaitingAcceptance: true,
                                               bundle: fr.bundle, locale: fr.locale, timeZone: utc),
                       "En attente d’acceptation, 8:00")
        // Accepted (or never invited): the usual word and sentence.
        let plain = BubbleMeta(state: .onNetwork, at: date(t0), alignment: .trailing, retry: nil)
        XCTAssertEqual(plain.largeContentWord(bundle: fr.bundle, locale: fr.locale), "Sur le réseau")
        XCTAssertTrue(ConversationView.spoken(item(.onNetwork), awaitingAcceptance: false,
                                              bundle: en.bundle, locale: en.locale).hasPrefix("On the network since "))
        // A received message has no time line to replace, nor a pending one.
        XCTAssertNil(BubbleMeta(state: nil, at: date(t0), alignment: .leading, retry: nil, awaitingAcceptance: true)
            .largeContentWord(bundle: en.bundle, locale: en.locale))
    }

    /// Only On the network is replaced: Not delivered keeps its word, its
    /// sentence and its Retry; Pending, Rescued and Received keep theirs.
    func testAwaitingAcceptanceKeepsOtherStatesAndRetry() throws {
        let en = try lang("en")
        let failed = BubbleMeta(state: .notDelivered, at: date(t0), alignment: .trailing, retry: {},
                                awaitingAcceptance: true)
        XCTAssertEqual(failed.largeContentWord(bundle: en.bundle, locale: en.locale), "Not delivered")
        XCTAssertNotNil(failed.retry)
        XCTAssertTrue(ConversationView.spoken(item(.notDelivered), awaitingAcceptance: true,
                                              bundle: en.bundle, locale: en.locale).hasPrefix("Not delivered."))
        for state in [DeliveryState.pending, .rescued, .received] {
            let meta = BubbleMeta(state: state, at: date(t0), alignment: .trailing, retry: nil, awaitingAcceptance: true)
            XCTAssertEqual(meta.largeContentWord(bundle: en.bundle, locale: en.locale),
                           state.wordString(bundle: en.bundle, locale: en.locale), "\(state)")
            XCTAssertEqual(ConversationView.spoken(item(state), awaitingAcceptance: true, bundle: en.bundle,
                                                   locale: en.locale),
                           ConversationView.spoken(item(state), awaitingAcceptance: false, bundle: en.bundle,
                                                   locale: en.locale), "\(state)")
        }
    }
}

/// Counts observation callbacks, which may come from any thread.
private final class ChangeCount: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }
    func add() { lock.withLock { count += 1 } }
}
