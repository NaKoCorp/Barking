import CoreImage
import XCTest
@testable import Barking
@testable import BarkingKit

/// A real identity in a temporary directory (for real card bytes).
func tempDevice(_ name: String = "Alice") throws -> Device {
    let created = try createDevice(config: TestDevice.config(), deviceName: "\(name)-phone")
    try created.device.setDisplayName(name: name)
    return created.device
}

final class QRPayloadTests: XCTestCase {
    private func roundTrip(_ data: Data) -> Data? {
        let image = QRPayload.ciImage(for: data)
        let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: nil,
                                  options: [CIDetectorAccuracy: CIDetectorAccuracyHigh])!
        let feature = detector.features(in: image).first as? CIQRCodeFeature
        return feature?.symbolDescriptor.flatMap(QRPayload.bytes(from:))
    }

    func testRoundTripCardBytes() throws {
        let card = try tempDevice().contactCardBytes()
        XCTAssertGreaterThan(card.count, 1500)
        XCTAssertEqual(roundTrip(card), card)
    }

    /// A card link (another Barking or the CLI's `card`) is about 2,400
    /// characters: its QR is read back whole.
    @MainActor
    func testRoundTripCardLink() async throws {
        // Whether the generator splits a link depends on the card: several.
        let m = AddContactModel(core: CoreService(device: try tempDevice(), runner: DirectRunner()))
        for _ in 0..<5 {
            let link = "barking://card#" + (try tempDevice("Bob").contactCard(displayName: "Bob"))
            let read = try XCTUnwrap(roundTrip(Data(link.utf8)), "the symbol was not read as bytes")
            XCTAssertEqual(read, Data(link.utf8))
            await m.scanned(read)
            XCTAssertEqual(m.preview?.displayName, "Bob")
        }
    }

    /// The generator splits some payloads into segments of other modes (a
    /// run of digits, of capitals): every segment is read, up to the
    /// terminator.
    func testEverySegmentIsRead() throws {
        var bits = ""
        func put(_ v: Int, _ n: Int) {
            let b = String(v, radix: 2)
            bits += String(repeating: "0", count: n - b.count) + b
        }
        put(0b0100, 4); put(2, 8); put(0x61, 8); put(0x62, 8)    // byte "ab"
        put(0b0010, 4); put(3, 9); put(12 * 45 + 13, 11); put(36, 6) // alphanumeric "CD "
        put(0b0001, 4); put(4, 10); put(123, 10); put(4, 4)      // numeric "1234"
        put(0b0111, 4); put(26, 8)                               // ECI 26 (UTF-8)
        put(0b0100, 4); put(1, 8); put(0x7A, 8)                  // byte "z"
        put(0, 4)
        while bits.count % 8 != 0 { bits += "0" }
        var payload = Data()
        var i = bits.startIndex
        while i < bits.endIndex {
            let next = bits.index(i, offsetBy: 8)
            payload.append(UInt8(bits[i..<next], radix: 2)!)
            i = next
        }
        payload.append(contentsOf: [0xEC, 0x11])
        let d = try XCTUnwrap(CIQRCodeDescriptor(payload: payload, symbolVersion: 2, maskPattern: 0, errorCorrectionLevel: .levelL))
        XCTAssertEqual(QRPayload.bytes(from: d), Data("abCD 1234z".utf8))
    }

    func testForeignAndTruncatedPayloadsAreRejected() throws {
        let url = Data("https://example.org".utf8)
        XCTAssertThrowsError(try inspectCard(bytes: roundTrip(url) ?? url))
        let cut = try tempDevice().contactCardBytes().prefix(100)
        XCTAssertThrowsError(try inspectCard(bytes: Data(cut)))
    }
}

@MainActor
final class AddContactModelTests: XCTestCase {
    func testForeignLinkShowsNotACard() async throws {
        let m = AddContactModel(core: CoreService(device: try tempDevice(), runner: DirectRunner()))
        await m.opened(link: "barking3:garbage")
        XCTAssertEqual(m.error, .notACard)
        XCTAssertNil(m.preview)
    }

    /// A `barking1:` or `barking2:` card (old formats), as a link, bare text
    /// or a QR text, says the card is too old rather than "not a Barking card".
    func testOldFormatCardShowsStaleCard() async throws {
        let m = AddContactModel(core: CoreService(device: try tempDevice(), runner: DirectRunner()))
        await m.opened(link: "barking1:AAAA")
        XCTAssertEqual(m.error, .staleCard)
        XCTAssertNil(m.preview)
        await m.scannedText("WIFI:S:home;;")
        XCTAssertEqual(m.error, .notACard)
        await m.scannedText("barking://card#barking1:AAAA")
        XCTAssertEqual(m.error, .staleCard)
        await m.scanned(Data("barking://card#barking1:AAAA".utf8))
        XCTAssertEqual(m.error, .staleCard)
        await m.opened(link: "barking2:AAAA")
        XCTAssertEqual(m.error, .staleCard)
        await m.scannedText("barking://card#barking2:AAAA")
        XCTAssertEqual(m.error, .staleCard)
    }

    /// The invitation sent with the add meets a card too old: the add
    /// stands and the page says the card is too old.
    func testInviteStaleCardKeepsAddAndSaysSo() async throws {
        let d = FakeDevice()
        d.inviteError = .StaleCard
        let m = try await previewing(d)
        let ok = await m.add(alias: "")
        XCTAssertTrue(ok)
        XCTAssertEqual(m.added, "fp-new")
        XCTAssertEqual(m.inviteResult, .staleCard)
    }

    /// A device of the card already belongs to a contact (spec B4): the
    /// page says whose, and stays on the card.
    func testDeviceTakenNamesTheHolder() async throws {
        let d = FakeDevice()
        d.addError = .DeviceTaken(name: "Léa", fingerprint: "abcdefgh12345678")
        let m = try await previewing(d)
        let ok = await m.add(alias: "")
        XCTAssertFalse(ok)
        XCTAssertNil(m.added)
        XCTAssertNotNil(m.preview)
        XCTAssertEqual(m.error, .deviceTaken(name: "Léa", fingerprint: "abcdefgh12345678"))
    }

    func testOwnCardShowsOwnCard() async throws {
        let me = try tempDevice()
        let m = AddContactModel(core: CoreService(device: me, runner: DirectRunner()))
        await m.scanned(try me.contactCardBytes())
        XCTAssertEqual(m.error, .ownCard)
    }

    func testAddTwiceAddsOnce() async throws {
        let me = try tempDevice()
        let bob = try tempDevice("Bob")
        let m = AddContactModel(core: CoreService(device: me, runner: DirectRunner()))
        await m.scanned(try bob.contactCardBytes())
        XCTAssertEqual(m.preview?.displayName, "Bob")
        // No invitation: its sync goes on after the add, and the reads below
        // can meet its lock as it starts (`Locked`).
        m.sendsInvitation = false
        async let a: Bool = m.add(alias: "bob")
        async let b: Bool = m.add(alias: "bob")
        let results = await [a, b]
        XCTAssertEqual(results.filter { $0 }.count, 1)
        XCTAssertEqual(try me.contacts().count, 1)
        // The sheet goes on to this contact's safety code.
        XCTAssertEqual(m.added, try me.contacts().first?.fingerprint)
        let read = try XCTUnwrap(me.contacts().first)
        XCTAssertEqual(m.known, KnownContact(name: read.alias ?? read.displayName, verified: false), "its page opens as it stays")
        XCTAssertNotNil(m.added)
    }

    // MARK: Invitation on add (design decision 5)

    /// A model on a fake core, with Bob's real card previewed (`inspectCard`
    /// reads real bytes; the fake adds it as "fp-new").
    private func previewing(_ d: FakeDevice) async throws -> AddContactModel {
        let m = AddContactModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.scanned(try tempDevice("Bob").contactCardBytes())
        XCTAssertNotNil(m.preview)
        return m
    }

    func testAddSendsInvitationByDefault() async throws {
        let d = FakeDevice()
        let m = try await previewing(d)
        XCTAssertTrue(m.sendsInvitation)
        let ok = await m.add(alias: "")
        XCTAssertTrue(ok)
        XCTAssertEqual(d.invited, ["fp-new"])
        XCTAssertEqual(m.inviteResult, .sent)
    }

    /// The sync that carries the invitation takes the database: a read that
    /// comes as it starts waits for it, and gives up. The contact is read first.
    func testAddReadsTheContactBeforeTheInvitationsSync() async throws {
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: "fp-new", alias: nil, displayName: "Bob", verified: false, inviteLine: .none)]
        d.onInvite = { [weak d] _ in d?.contactsError = BarkingError.Locked }
        let m = try await previewing(d)
        _ = await m.add(alias: "")
        XCTAssertEqual(d.invited, ["fp-new"])
        XCTAssertEqual(m.known, KnownContact(name: "Bob", verified: false))
    }

    func testAddWithoutInvitation() async throws {
        let d = FakeDevice()
        let m = try await previewing(d)
        m.sendsInvitation = false
        let ok = await m.add(alias: "")
        XCTAssertTrue(ok)
        XCTAssertEqual(m.added, "fp-new")
        XCTAssertEqual(d.invited, [])
        XCTAssertNil(m.inviteResult)
    }

    func testInviteTooSoonKeepsAdd() async throws {
        let d = FakeDevice()
        d.inviteError = .TooSoon(retryAt: 1_000)
        let m = try await previewing(d)
        let ok = await m.add(alias: "")
        XCTAssertTrue(ok)
        XCTAssertEqual(m.added, "fp-new")
        XCTAssertEqual(m.inviteResult, .tooSoon(retryAt: 1_000), "the core's date reaches the page")
    }

    /// `CoreError::TooLarge` reaches Swift as `InvalidInput("data too large")`.
    func testInviteTooLarge() async throws {
        let d = FakeDevice()
        d.inviteError = .InvalidInput(detail: "data too large")
        let m = try await previewing(d)
        let ok = await m.add(alias: "")
        XCTAssertTrue(ok)
        XCTAssertEqual(m.added, "fp-new")
        XCTAssertEqual(m.inviteResult, .tooLarge)
    }

    /// Any other failure keeps the add, and is said on the page that follows
    /// (never read as sent): `.failed`, not an add error.
    func testInviteOtherErrorKeepsAddAndSaysSo() async throws {
        let d = FakeDevice()
        d.inviteError = .InvalidInput(detail: "malformed")
        let m = try await previewing(d)
        let ok = await m.add(alias: "")
        XCTAssertTrue(ok)
        XCTAssertEqual(m.added, "fp-new")
        XCTAssertEqual(m.inviteResult, .failed)
        XCTAssertNil(m.error)
    }
}

@MainActor
final class ChatsModelTests: XCTestCase {
    func contact(_ fp: String, _ name: String, alias: String? = nil) -> Contact {
        Contact(fingerprint: fp, alias: alias, displayName: name, verified: false, inviteLine: .none)
    }

    func testRowsSortedByLastMessageAndFiltered() async {
        let d = FakeDevice()
        d.contactList = [contact("a", "Léa"), contact("b", "Sam", alias: "sammy")]
        d.messageList = [
            "a": [Message(id: 1, outgoing: false, body: "old", at: 100)],
            "b": [Message(id: 2, outgoing: true, body: "new", at: 200, delivery: .state(.onNetwork))],
        ]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertEqual(m.visibleRows.map(\.contact), ["b", "a"])
        m.query = "lea"
        XCTAssertEqual(m.visibleRows.map(\.contact), ["a"])
        m.query = "SAMMY"
        XCTAssertEqual(m.visibleRows.map(\.contact), ["b"])
    }

    func testOfflineBannerFollowsLastSync() async {
        let d = FakeDevice()
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        let core = CoreService(device: d, runner: DirectRunner())
        let m = ChatsModel(core: core)
        _ = await core.sync(reason: .pull)
        await m.reload()
        XCTAssertTrue(m.offline)
        XCTAssertFalse(m.syncFailedHere)
        // Stopped on this iPhone: the banner does not blame the relays.
        d.syncError = BarkingError.Storage(detail: "locked")
        _ = await core.sync(reason: .pull)
        await m.reload()
        XCTAssertFalse(m.offline)
        XCTAssertTrue(m.syncFailedHere)
    }

    /// UI review U-20/U-22: the second line is the last message, else the
    /// contact's trust, as a glyph and a word.
    func testRowSecondLine() {
        let row = { (text: String?, verified: Bool) in
            ChatRow(contact: "a", name: "Sam", verified: verified, lastText: text, lastAt: nil,
                    lastStatus: nil, unread: 0)
        }
        XCTAssertEqual(row(nil, false).line, .trust(.notVerified))
        XCTAssertEqual(row("", true).line, .trust(.verified))
        XCTAssertEqual(row("hello", false).line, .preview("hello"))
        XCTAssertEqual(Trust.verified.glyph, "✓")
        XCTAssertEqual(Trust.verified.token, "ok")
        XCTAssertEqual(Trust.notVerified.glyph, "○")
        XCTAssertEqual(Trust.notVerified.token, "fgMuted")
        XCTAssertEqual(Trust(verified: true), .verified)
    }

    /// The last message is a media: the list shows its kind in the app's
    /// language ("Mème" in French), not the core's English word; a kind
    /// this version does not know reads "Média".
    func testChatRowShowsMediaKindInTheAppLanguage() async {
        let fr = Locale(identifier: "fr")
        let d = FakeDevice()
        d.contactList = [contact("a", "Léa"), contact("b", "Max")]
        d.messageList = [
            "a": [Message(id: 1, outgoing: false, body: "Meme", at: 100,
                          media: MediaInfo(kind: 4, provider: 1, id: "m", width: 10, height: 10))],
            "b": [Message(id: 2, outgoing: false, body: "Media", at: 50,
                          mediaUnavailable: MediaUnavailableInfo(kind: 9, width: 10, height: 10))],
        ]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertEqual(m.rows.map { $0.preview(bundle: .strings(for: fr), locale: fr) }, ["Mème", "Média"])
    }

    /// The last message is an album: the list words its attachments in
    /// the app's language, never an empty line for a captionless one; a
    /// caption follows the kind.
    func testChatRowShowsAttachmentsInTheAppLanguage() async throws {
        let fr = Locale(identifier: "fr")
        let d = FakeDevice()
        d.contactList = [contact("a", "Léa"), contact("b", "Max")]
        d.messageList = [
            "a": [Message(id: 1, outgoing: false, body: "", at: 100)],
            "b": [Message(id: 2, outgoing: false, body: "La plage", at: 50)],
        ]
        d.attachmentPreviews = [
            "a": AttachmentPreview(kind: .photo, count: 3, mixed: true),
            "b": AttachmentPreview(kind: .video, count: 1, mixed: false),
        ]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertEqual(m.rows.first?.line, .attachments(AttachmentPreview(kind: .photo, count: 3, mixed: true), caption: ""))
        XCTAssertEqual(m.rows.map { $0.preview(bundle: .strings(for: fr), locale: fr) }, ["3 éléments", "Vidéo · La plage"])
        XCTAssertEqual(m.rows.map { $0.preview(locale: Locale(identifier: "en")) }, ["3 items", "Video · La plage"])
    }

    /// The last message is ephemeral: the list never shows its text
    /// (spec §5.5), only that it disappears.
    func testChatRowShowsDisappearingPreview() async {
        let d = FakeDevice()
        d.contactList = [contact("a", "Léa")]
        d.messageList = ["a": [Message(id: 1, outgoing: false, body: "plain", at: 100),
                               Message(id: 2, outgoing: false, body: "secret", at: 200, ttlSecs: 300)]]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertEqual(m.rows.first?.line, .disappearing)
        d.messageList = ["a": [Message(id: 1, outgoing: false, body: "plain", at: 100)]]
        await m.reload()
        XCTAssertEqual(m.rows.first?.line, .preview("plain"), "after the expiry, the message before")
    }

    func request(_ fp: String, _ name: String, lastSeen: UInt64, hidden: Bool = false,
                 unseen: Bool = false) -> ContactRequestInfo {
        ContactRequestInfo(fingerprint: fp, displayName: name, firstSeen: lastSeen, lastSeen: lastSeen,
                           inviteCount: 1, pendingMessages: 0, hidden: hidden, unseen: unseen, nameClash: false)
    }

    /// A request takes its place among the chats by date: seen a minute ago,
    /// it comes before a chat of ten minutes ago; a contact without a
    /// message has no conversation and stays out of the list.
    func testRequestsMergedByDate() async {
        let now = UInt64(Date().timeIntervalSince1970)
        let d = FakeDevice()
        d.contactList = [contact("a", "Léa"), contact("z", "Zoé")]
        d.messageList = ["a": [Message(id: 1, outgoing: false, body: "hi", at: now - 600)]]
        d.requestList = [request("r", "Sam", lastSeen: now - 60)]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertEqual(m.items.map(\.id), ["request:r", "chat:a"])
        // The search filters requests too, on their declared name.
        m.query = "lea"
        XCTAssertEqual(m.items.map(\.id), ["chat:a"])
    }

    /// Contacts without a message: no conversation, but the empty list
    /// knows there are contacts to write to.
    func testContactsWithoutMessagesAreNotConversations() async {
        let d = FakeDevice()
        d.contactList = [contact("a", "Léa")]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertTrue(m.items.isEmpty)
        XCTAssertTrue(m.isEmpty)
        XCTAssertTrue(m.hasContacts)
    }

    /// Deleting a conversation erases its messages, never the contact.
    func testDeleteConversationKeepsTheContact() async {
        let d = FakeDevice()
        d.contactList = [contact("a", "Léa")]
        d.messageList = ["a": [Message(id: 1, outgoing: false, body: "hi", at: 100),
                               Message(id: 2, outgoing: true, body: "yo", at: 200)]]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        let ok = await m.deleteConversation("a")
        XCTAssertTrue(ok)
        XCTAssertEqual(d.deleted, [[1, 2]])
        XCTAssertTrue(d.removedContacts.isEmpty, "the contact stays")
    }

    /// The search finds a request by its declared name, ignoring case and
    /// accents; a search without a match is not the empty list.
    func testSearchMatchesRequestName() async {
        let d = FakeDevice()
        d.contactList = [contact("a", "Léa")]
        d.requestList = [request("r", "Zoé", lastSeen: 100)]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        m.query = "ZOE"
        XCTAssertEqual(m.items.map(\.id), ["request:r"])
        XCTAssertEqual(m.visibleRequests.map(\.fingerprint), ["r"])
        m.query = "nobody"
        XCTAssertTrue(m.items.isEmpty)
        XCTAssertFalse(m.isEmpty, "no match is not \"No chats yet\"")
    }

    /// A hidden request leaves the list; the Invitations entry counts it.
    func testHiddenRequestOnlyCounted() async {
        let d = FakeDevice()
        d.requestList = [request("r", "Sam", lastSeen: 100, hidden: true, unseen: true),
                         request("s", "Ana", lastSeen: 90, hidden: true)]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertTrue(m.items.isEmpty)
        XCTAssertEqual(m.hiddenCount, 2)
        XCTAssertEqual(m.hiddenUnseen, 1)
    }

    /// Request changes are published as `.contacts`, which reloads the list,
    /// and a reload reads the requests again.
    func testReloadsOnContactsChangeIncludesRequests() async {
        XCTAssertTrue(ChatsModel.reloads(on: .contacts))
        XCTAssertTrue(ChatsModel.reloads(on: .network))
        XCTAssertFalse(ChatsModel.reloads(on: .syncStarted))
        let d = FakeDevice()
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        XCTAssertTrue(m.items.isEmpty)
        d.requestList = [request("r", "Sam", lastSeen: 100)]
        await m.reload()
        XCTAssertEqual(m.items.map(\.id), ["request:r"])
    }

    func testHideCallsCore() async {
        let d = FakeDevice()
        d.requestList = [request("r", "Sam", lastSeen: 100)]
        let m = ChatsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.reload()
        await m.hide("r")
        XCTAssertEqual(d.hidden.map(\.0), ["r"])
        XCTAssertEqual(d.hidden.map(\.1), [true])
        XCTAssertTrue(m.items.isEmpty, "reloaded after hiding")
        XCTAssertEqual(m.hiddenCount, 1)
    }

    /// The Invitations screen: every request, the hidden ones apart; opening
    /// it marks them seen; showing one again unhides it.
    func testInvitationsSplitHiddenAndMarkSeen() async {
        let d = FakeDevice()
        d.requestList = [request("r", "Sam", lastSeen: 100), request("h", "Bob", lastSeen: 200, hidden: true, unseen: true)]
        let m = InvitationsModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.open()
        XCTAssertEqual(d.seenMarks, 1)
        XCTAssertEqual(m.visible.map(\.fingerprint), ["r"])
        XCTAssertEqual(m.hidden.map(\.fingerprint), ["h"])
        await m.setHidden("h", hidden: false)
        XCTAssertEqual(m.visible.map(\.fingerprint), ["h", "r"])
        XCTAssertTrue(m.hidden.isEmpty)
    }

    /// B4 carry: the conversation title stays inside the bar at AX sizes.
    func testChatTitleIsCappedForTheBar() {
        let ax5 = UITraitCollection(preferredContentSizeCategory: .accessibilityExtraExtraExtraLarge)
        XCTAssertEqual(BarkingFont.scaledSize(16, relativeTo: .headline, maximum: ChatTitle.nameMaximum, traits: ax5), 20)
        XCTAssertEqual(BarkingFont.scaledSize(12, relativeTo: .caption, maximum: ChatTitle.lineMaximum, traits: ax5), 14)
        XCTAssertLessThanOrEqual(ChatTitle.nameMaximum + ChatTitle.lineMaximum * 1.3, 44)
    }
}
