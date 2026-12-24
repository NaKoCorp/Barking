import XCTest
@testable import Barking
@testable import BarkingKit

/// The message sheet (spec Lot M §6.4, §7.2, §7.4): its timeline, the
/// contact's devices, my copies, and what deleting it says.
@MainActor
final class MessageSheetModelTests: XCTestCase {
    private let t0: UInt64 = 1_800_000_000
    private let utc = TimeZone(identifier: "UTC")!

    // MARK: Fixtures

    private func delivery(_ state: DeliveryState, deposited: UInt64? = nil, received: UInt64? = nil,
                          expired: UInt64? = nil, devices: UInt32 = 1, devicesReceived: UInt32 = 0,
                          left: UInt32 = 0, pending: UInt32 = 0, awaiting: Bool = false) -> Delivery {
        Delivery(state: state, sealedAt: t0, depositedAt: deposited, receivedAt: received, expiredAt: expired,
                 devices: devices, devicesReceived: devicesReceived, devicesLeft: left, devicesPending: pending,
                 awaitingVerdict: awaiting)
    }

    private func device(_ id: String, _ name: String, _ state: DeliveryState, deposited: UInt64? = nil,
                        received: UInt64? = nil, expired: UInt64? = nil) -> DeviceDelivery {
        DeviceDelivery(device: id, name: name, state: state, sealedAt: t0, depositedAt: deposited,
                       node: deposited == nil ? nil : "K7QX2M4A", receivedAt: received, expiredAt: expired)
    }

    private func sheet(_ d: Delivery, devices: [DeviceDelivery] = [], relays: [RelayHop] = [],
                       own: OwnCopies = OwnCopies(total: 0, left: 0, waiting: 0), rescueSentAt: UInt64? = nil,
                       rescueState: DeliveryState? = nil, awaitingAcceptance: Bool = false,
                       autoResends: UInt8 = 0, autoResentAt: UInt64? = nil) -> MessageDelivery {
        MessageDelivery(messageId: 7, delivery: d, devices: devices, relays: relays, ownCopies: own,
                        rescueSentAt: rescueSentAt, autoResends: autoResends, autoResentAt: autoResentAt,
                        rescueState: rescueState, awaitingAcceptance: awaitingAcceptance)
    }

    private func lang(_ code: String) throws -> (bundle: Bundle, locale: Locale) {
        let path = try XCTUnwrap(Bundle.main.path(forResource: code, ofType: "lproj"))
        return (try XCTUnwrap(Bundle(path: path)), Locale(identifier: code))
    }

    private func lines(_ md: MessageDelivery, size: UInt32? = 1024, now: UInt64? = nil,
                       _ code: String = "en") throws -> [MessageSheetModel.Line] {
        let l = try lang(code)
        return MessageSheetModel.lines(for: md, sealedSize: size, contactName: "Alice",
                                       bundle: l.bundle, locale: l.locale, timeZone: utc)
    }

    private func clock(_ at: UInt64, _ locale: Locale) -> String {
        var style = Date.FormatStyle(locale: locale, timeZone: utc).hour().minute()
        style.timeZone = utc
        return Date(timeIntervalSince1970: TimeInterval(at)).formatted(style)
    }

    private func make(_ d: FakeDevice, outgoing: Bool = true) -> MessageSheetModel {
        d.contactList = [Contact(fingerprint: "a", alias: nil, displayName: "Alice", verified: true, inviteLine: .none)]
        d.messageList = ["a": [Message(id: 7, outgoing: outgoing, body: "On se voit au marché à 18 h", at: t0,
                                       delivery: outgoing ? .state(.pending) : nil)]]
        return MessageSheetModel(core: CoreService(device: d, runner: DirectRunner()), messageId: 7,
                                 contact: "a", contactName: "Alice")
    }

    /// The quote of a media is its kind in the app's language ("Mème" in
    /// French), not the core's English word; text stays as written.
    func testQuoteOfAMediaFollowsTheLanguage() async throws {
        let fr = try lang("fr")
        let d = FakeDevice()
        let m = make(d, outgoing: false)
        d.messageList = ["a": [Message(id: 7, outgoing: false, body: "Meme", at: t0,
                                       media: MediaInfo(kind: 4, provider: 1, id: "m", width: 10, height: 10))]]
        await m.load()
        XCTAssertEqual(m.quoteText(bundle: fr.bundle, locale: fr.locale), "Mème")
        let t = make(FakeDevice(), outgoing: false)
        await t.load()
        XCTAssertEqual(t.quoteText(bundle: fr.bundle, locale: fr.locale), "On se voit au marché à 18 h")
    }

    // MARK: Transfer signature (partie C)

    private func photoInfo(outgoing: Bool) -> AttachmentInfo {
        AttachmentInfo(index: 0, kind: .photo, rawKind: 1, phase: outgoing ? .sent : .ready, size: 2_411_725,
                       doneBytes: 2_411_725, mime: "image/jpeg", width: 400, height: 300, durationMs: nil,
                       waveform: nil, fileName: nil, blurhash: nil, path: nil, holders: 3,
                       expiresAt: 1_797_246_000, erasedAt: nil, originalBytes: outgoing ? 4_299_161 : nil,
                       stripped: outgoing ? 5 : 0, auto: false, asksLeft: 3)
    }

    /// The details of a photo say its signature; mine add what was removed and
    /// the compression; a message without attachment has no such section.
    func testTransferSectionOfAPhoto() async throws {
        let fr = try lang("fr")
        let paris = TimeZone(identifier: "Europe/Paris")!
        let now = Date(timeIntervalSince1970: 1_796_634_000)

        let sent = FakeDevice()
        let m = make(sent)
        sent.messageList["a"] = [Message(id: 7, outgoing: true, body: "", at: t0, delivery: .state(.pending),
                                         attachments: [photoInfo(outgoing: true)])]
        await m.load()
        let mine = try XCTUnwrap(m.transferSection(now: now, bundle: fr.bundle, locale: fr.locale, timeZone: paris))
        XCTAssertEqual(mine.title, "Photo")
        XCTAssertEqual(mine.lines.map(\.text), ["2,3 Mo · 3 nœuds · expire le 14/12", "Retiré : GPS, date",
                                                "4,1 Mo avant compression · 2,3 Mo envoyés"])
        XCTAssertEqual(mine.lines.first?.spoken, "2,3 mégaoctets, 3 nœuds, expire le 14 décembre")

        let got = FakeDevice()
        let r = make(got, outgoing: false)
        got.messageList["a"] = [Message(id: 7, outgoing: false, body: "", at: t0,
                                        attachments: [photoInfo(outgoing: false)])]
        await r.load()
        let theirs = try XCTUnwrap(r.transferSection(now: now, bundle: fr.bundle, locale: fr.locale, timeZone: paris))
        XCTAssertEqual(theirs.lines.map(\.text), ["2,3 Mo · 3 nœuds · expire le 14/12"], "nothing of the sender's work")

        let plain = make(FakeDevice())
        await plain.load()
        XCTAssertNil(plain.transferSection(now: now, bundle: fr.bundle, locale: fr.locale, timeZone: paris))
    }

    /// Task 6 (partie F): my file was sent as is, so its details say that in
    /// place of the metadata and compression lines; a received one does not.
    func testFileSentAsIs() async throws {
        let en = try lang("en")
        let paris = TimeZone(identifier: "Europe/Paris")!
        let now = Date(timeIntervalSince1970: 1_796_634_000)
        func file(outgoing: Bool) -> AttachmentInfo {
            AttachmentInfo(index: 0, kind: .file, rawKind: 8, phase: outgoing ? .sent : .ready, size: 2_411_725,
                           doneBytes: 2_411_725, mime: "application/pdf", width: 0, height: 0, durationMs: nil,
                           waveform: nil, fileName: "Rapport.pdf", blurhash: nil, path: nil, holders: 3,
                           expiresAt: 1_797_246_000, erasedAt: nil, originalBytes: outgoing ? 2_411_725 : nil,
                           stripped: 0, auto: false, asksLeft: 3)
        }
        let sent = FakeDevice()
        let m = make(sent)
        sent.messageList["a"] = [Message(id: 7, outgoing: true, body: "", at: t0, delivery: .state(.pending),
                                         attachments: [file(outgoing: true)])]
        await m.load()
        let mine = try XCTUnwrap(m.transferSection(now: now, bundle: en.bundle, locale: en.locale, timeZone: paris))
        XCTAssertEqual(mine.title, "File")
        XCTAssertEqual(mine.lines.map(\.text), ["2.3 MB · 3 nodes · expires 12/14", "Sent as is"])
        XCTAssertEqual(mine.lines.last?.spoken, "Sent as is")

        let got = FakeDevice()
        let r = make(got, outgoing: false)
        got.messageList["a"] = [Message(id: 7, outgoing: false, body: "", at: t0, attachments: [file(outgoing: false)])]
        await r.load()
        let theirs = try XCTUnwrap(r.transferSection(now: now, bundle: en.bundle, locale: en.locale, timeZone: paris))
        XCTAssertFalse(theirs.lines.map(\.text).contains("Sent as is"))
        XCTAssertEqual(theirs.lines.count, 1)
    }

    /// My album still uploading, or whose upload failed with my file here,
    /// has no delivery yet: the sheet does not say it was sent from another
    /// device, and deleting it asks as for a message still here. Once the
    /// core has its delivery, the sheet shows it.
    func testAlbumNotSentYetIsNotSentElsewhere() async throws {
        func photo(_ phase: AttachmentPhase) -> AttachmentInfo {
            AttachmentInfo(index: 0, kind: .photo, rawKind: 1, phase: phase, size: 2_411_725, doneBytes: 1_000,
                           mime: "image/jpeg", width: 400, height: 300, durationMs: nil, waveform: nil,
                           fileName: nil, blurhash: nil, path: "/p/a.jpg", holders: 0, expiresAt: 0,
                           erasedAt: nil, originalBytes: 4_299_161, stripped: 5, auto: false, asksLeft: 3)
        }
        for phase in [AttachmentPhase.uploading, .failed] {
            let d = FakeDevice()
            let m = make(d)
            d.messageList["a"] = [Message(id: 7, outgoing: true, body: "Plage", at: t0, attachments: [photo(phase)])]
            await m.load()
            XCTAssertEqual(m.content, .sending, "\(phase)")
            XCTAssertEqual(m.confirmation, .pending, "\(phase)")
            XCTAssertFalse(m.canRetry, "\(phase)")
            XCTAssertNotNil(m.transferSection(), "\(phase)")
            d.messageDeliveries[7] = sheet(delivery(.pending, pending: 1))
            await m.handle(.transfers)
            XCTAssertEqual(m.content, .sent, "\(phase): sealed, its delivery shows")
        }
    }

    /// My album uploading: ticks that come while the sheet reads do not
    /// queue a full read each (final review M4).
    func testTransferTicksDoNotPileUp() async {
        let d = FakeDevice()
        let m = make(d)
        let info = AttachmentInfo(index: 0, kind: .photo, rawKind: 1, phase: .uploading, size: 2_411_725,
                                  doneBytes: 1_000, mime: "image/jpeg", width: 400, height: 300, durationMs: nil,
                                  waveform: nil, fileName: nil, blurhash: nil, path: "/p/a.jpg", holders: 0,
                                  expiresAt: 0, erasedAt: nil, originalBytes: nil, stripped: 0, auto: false,
                                  asksLeft: 3)
        d.messageList["a"] = [Message(id: 7, outgoing: true, body: "Plage", at: t0, attachments: [info])]
        await m.load()
        XCTAssertEqual(m.content, .sending)
        let before = d.messagesCalls
        await withTaskGroup(of: Void.self) { group in
            for _ in 0..<6 { group.addTask { await m.handle(.transfers) } }
        }
        let reads = d.messagesCalls - before
        XCTAssertGreaterThanOrEqual(reads, 1)
        XCTAssertLessThanOrEqual(reads, 2, "one read for the ticks, and one after them")
    }

    // MARK: Timeline

    /// §6.4 point 3: one timeline per state, the §7.2 texts.
    func testStepsForEachState() throws {
        // Pending: sealed, then the deposit and the receipt ahead.
        let pending = try lines(sheet(delivery(.pending, pending: 1)))
        XCTAssertEqual(pending.map(\.title), ["Sealed and saved on this iPhone", "Deposited on a relay", "Received"])
        XCTAssertEqual(pending.map(\.phase), [.done, .ahead, .ahead])
        XCTAssertEqual(pending[0].detail, "1 device · 1 KB")
        XCTAssertNil(pending[0].glyph, "sealed is a neutral dot")
        XCTAssertNil(pending[1].at)

        // On the network: one line per distinct relay, in the order of the
        // first deposit, with what it could see (purple rule).
        let relays = [RelayHop(node: "K7QX2M4A", at: t0 + 34, size: 1024),
                      RelayHop(node: "B2C3D4E5", at: t0 + 40, size: 1024),
                      RelayHop(node: "K7QX2M4A", at: t0 + 50, size: 1024)]
        let onNetwork = try lines(sheet(delivery(.onNetwork, deposited: t0 + 34, devices: 2, left: 2),
                                        relays: relays))
        XCTAssertEqual(onNetwork.map(\.title), ["Sealed and saved on this iPhone", "Deposited on relay K7QX2M4A",
                                                "Deposited on relay B2C3D4E5", "Received on all their devices"])
        XCTAssertEqual(onNetwork.map(\.phase), [.done, .done, .done, .ahead])
        XCTAssertEqual(onNetwork[0].detail, "2 devices · 1 KB")
        XCTAssertEqual(onNetwork[1].glyph, .onNetwork)
        XCTAssertEqual(onNetwork[1].at, Date(timeIntervalSince1970: TimeInterval(t0 + 34)))
        XCTAssertEqual(onNetwork[1].spelled, "K7QX2M4A", "relay ids are spelled out")
        XCTAssertTrue(onNetwork[1].privacy)
        XCTAssertEqual(onNetwork[1].detail,
                       "Could see: a sealed packet of 1 KB for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever deposited it.")
        let fr = try lines(sheet(delivery(.onNetwork, deposited: t0 + 34, devices: 2, left: 2), relays: relays),
                           size: 1024, "fr")
        XCTAssertEqual(fr[1].title, "Déposé sur le relais K7QX2M4A")
        XCTAssertEqual(fr[1].detail,
                       "A pu voir\u{00A0}: un paquet scellé de 1 Ko pour une boîte aux lettres qui change chaque jour. Ni l’expéditeur, ni le texte. L’adresse IP de qui l’a déposé.")
        XCTAssertEqual(fr.last?.title, "Reçu sur tous ses appareils")

        // Received on 1 of 2: the first receipt, then "all" ahead.
        let some = try lines(sheet(delivery(.received, deposited: t0 + 34, received: t0 + 185, devices: 2,
                                            devicesReceived: 1, left: 2),
                                   devices: [device("aa", "iPhone", .received, deposited: t0 + 34, received: t0 + 185),
                                             device("bb", "iPad", .onNetwork, deposited: t0 + 34)],
                                   relays: [relays[0]]))
        XCTAssertEqual(some.map(\.title), ["Sealed and saved on this iPhone", "Deposited on relay K7QX2M4A",
                                           "Received on 1 of 2 devices", "Received on all their devices"])
        XCTAssertEqual(some.map(\.phase), [.done, .done, .done, .ahead])
        XCTAssertEqual(some[2].glyph, .received)
        XCTAssertEqual(some[2].at, Date(timeIntervalSince1970: TimeInterval(t0 + 185)))
        let someFr = try lines(sheet(delivery(.received, deposited: t0 + 34, received: t0 + 185, devices: 2,
                                              devicesReceived: 1, left: 2), relays: [relays[0]]), size: 1024, "fr")
        XCTAssertEqual(someFr[2].title, "Reçu sur 1 de ses 2 appareils")

        // Received on its only device.
        let one = try lines(sheet(delivery(.received, deposited: t0 + 34, received: t0 + 60, devicesReceived: 1,
                                           left: 1), relays: [relays[0]]))
        XCTAssertEqual(one.map(\.title).last, "Received")
        XCTAssertEqual(one.last?.phase, .done)

        // Not delivered, never deposited: stops on the triangle, nothing after.
        let expiry = t0 + messageLifetimeSecs()
        let never = try lines(sheet(delivery(.notDelivered, expired: expiry)))
        XCTAssertEqual(never.map(\.phase), [.done, .stopped])
        XCTAssertEqual(never.last?.glyph, .notDelivered)
        XCTAssertEqual(never.last?.title, "Not delivered")
        let on = MessageSheetModel.dayAndTime(Date(timeIntervalSince1970: TimeInterval(expiry)),
                                              bundle: try lang("en").bundle, locale: Locale(identifier: "en"),
                                              timeZone: utc)
        XCTAssertEqual(on, "Jan 22 at \(clock(expiry, Locale(identifier: "en")))")
        XCTAssertEqual(never.last?.detail, "Expired on \(on) before a relay accepted it. It never left this iPhone.")
        let neverFr = try lines(sheet(delivery(.notDelivered, expired: expiry)), size: 1024, "fr")
        XCTAssertEqual(neverFr.last?.detail,
                       "Expiré le 22 janv. à \(clock(expiry, Locale(identifier: "fr"))) avant qu’un relais l’accepte. Il n’a jamais quitté cet iPhone.")

        // Not delivered after a deposit: the relay stays, then the stop.
        let lost = try lines(sheet(delivery(.notDelivered, deposited: t0 + 34, expired: expiry), relays: [relays[0]]))
        XCTAssertEqual(lost.map(\.title), ["Sealed and saved on this iPhone", "Deposited on relay K7QX2M4A", "Not delivered"])
        XCTAssertEqual(lost.map(\.phase), [.done, .done, .stopped])
        XCTAssertEqual(lost.last?.detail,
                       "None of Alice’s devices picked it up within 7 days. The relay erased it on \(on).")
        let lostFr = try lines(sheet(delivery(.notDelivered, deposited: t0 + 34, expired: expiry), relays: [relays[0]]),
                               size: 1024, "fr")
        XCTAssertEqual(lostFr.last?.detail,
                       "Aucun appareil de Alice ne l’a relevé en 7 jours. Le relais l’a effacé le 22 janv. à \(clock(expiry, Locale(identifier: "fr"))).")

        // Expired, verdict pending: still on the network, one line says so.
        let en = try lang("en")
        let d = delivery(.onNetwork, deposited: t0 + 34, left: 1, awaiting: true)
        XCTAssertNil(MessageSheetModel.verdictPending(d, now: Date(timeIntervalSince1970: TimeInterval(t0 + 3600)),
                                                      bundle: en.bundle, locale: en.locale, timeZone: utc))
        XCTAssertEqual(MessageSheetModel.verdictPending(d, now: Date(timeIntervalSince1970: TimeInterval(expiry + 60)),
                                                        bundle: en.bundle, locale: en.locale, timeZone: utc),
                       "Expired at \(clock(expiry, en.locale)). Checking with the relays at the next sync.")
        XCTAssertNil(MessageSheetModel.verdictPending(delivery(.received, deposited: t0 + 34, received: t0 + 50),
                                                      now: Date(timeIntervalSince1970: TimeInterval(expiry + 60)),
                                                      bundle: en.bundle, locale: en.locale, timeZone: utc),
                     "only a message still on the network waits for a verdict")
    }

    /// The relays erase at the ten minutes before the end of the lifetime, as
    /// the core rounds it: the sheet gives that time, not one up to ten
    /// minutes later.
    func testTheTimeItWaitsUntilIsTheRelays() throws {
        let l = try lang("en")
        var d = delivery(.onNetwork, deposited: t0 + 700, left: 1, awaiting: true)
        d.sealedAt = t0 + 599
        let erased = t0 + messageLifetimeSecs(), relays = [RelayHop(node: "K7QX2M4A", at: t0 + 700, size: 1024)]
        XCTAssertEqual(erased % 600, 0)
        let on = MessageSheetModel.dayAndTime(Date(timeIntervalSince1970: TimeInterval(erased)), bundle: l.bundle,
                                              locale: l.locale, timeZone: utc)
        let last = MessageSheetModel.lines(for: sheet(d, relays: relays), sealedSize: 1024, contactName: "Alice", bundle: l.bundle,
                                           locale: l.locale, timeZone: utc, now: Date(timeIntervalSince1970: TimeInterval(t0 + 800))).last
        XCTAssertEqual(last?.detail, "It waits on the relays until \(on).")
        XCTAssertEqual(MessageSheetModel.verdictPending(d, now: Date(timeIntervalSince1970: TimeInterval(erased + 60)),
                                                        bundle: l.bundle, locale: l.locale, timeZone: utc),
                       "Expired at \(clock(erased, l.locale)). Checking with the relays at the next sync.")
    }

    /// Important 1: past its expiry, a delivery no sync checks any more
    /// (let go past the nodes' ack grace, or migrated without a queue row)
    /// never promises a check at the next sync. It stays on the network.
    func testUnconfirmedDeliveryDoesNotPromiseACheck() throws {
        let expiry = t0 + messageLifetimeSecs()
        let after = Date(timeIntervalSince1970: TimeInterval(expiry + 60))
        let unconfirmed = delivery(.onNetwork, deposited: t0 + 34, left: 1, awaiting: false)
        let en = try lang("en")
        XCTAssertEqual(MessageSheetModel.verdictPending(unconfirmed, now: after, bundle: en.bundle,
                                                        locale: en.locale, timeZone: utc),
                       "Expired at \(clock(expiry, en.locale)). Couldn’t be confirmed with the relays.")
        let fr = try lang("fr")
        XCTAssertEqual(MessageSheetModel.verdictPending(unconfirmed, now: after, bundle: fr.bundle,
                                                        locale: fr.locale, timeZone: utc),
                       "Expiré à \(clock(expiry, fr.locale)). Les relais n’ont pas pu le confirmer.")
        let awaiting = delivery(.onNetwork, deposited: t0 + 34, left: 1, awaiting: true)
        XCTAssertEqual(MessageSheetModel.verdictPending(awaiting, now: after, bundle: fr.bundle,
                                                        locale: fr.locale, timeZone: utc),
                       "Expiré à \(clock(expiry, fr.locale)). Vérification auprès des relais à la prochaine synchro.")
        // Before its expiry, neither sentence.
        XCTAssertNil(MessageSheetModel.verdictPending(unconfirmed, now: Date(timeIntervalSince1970: TimeInterval(t0 + 60)),
                                                      bundle: en.bundle, locale: en.locale, timeZone: utc))
    }

    /// §6.4: a receipt that came before the deposit was traced, or a
    /// migrated message: "Deposited on a relay", time "not recorded".
    func testDepositWithoutTimeSaysNotRecorded() throws {
        let l = try lines(sheet(delivery(.received, received: t0 + 60, devicesReceived: 1, left: 1)))
        XCTAssertEqual(l.map(\.title), ["Sealed and saved on this iPhone", "Deposited on a relay", "Received"])
        XCTAssertEqual(l[1].phase, .done, "done without a time reads \"not recorded\"")
        XCTAssertNil(l[1].at)
        XCTAssertNil(l[1].spelled)
        let fr = try lines(sheet(delivery(.received, received: t0 + 60, devicesReceived: 1, left: 1)), size: nil, "fr")
        XCTAssertEqual(fr[1].title, "Déposé sur un relais")
        XCTAssertEqual(fr[0].detail, "1 appareil", "no size known: the device count alone")
        let (bundle, locale) = try lang("fr")
        XCTAssertEqual(String(localized: "not recorded", bundle: bundle, locale: locale), "non notée")
    }

    /// §14.1: a message that left (a deposit step is drawn, even without a
    /// time: migrated, or the receipt came before the trace) never reads
    /// "It never left this iPhone".
    func testNotDeliveredReasonAgreesWithTheDeposit() throws {
        let expiry = t0 + 86_400
        for d in [delivery(.notDelivered, expired: expiry, left: 1),
                  delivery(.notDelivered, deposited: t0 + 34, expired: expiry)] {
            let l = try lines(sheet(d))
            XCTAssertEqual(l.map(\.title), ["Sealed and saved on this iPhone", "Deposited on a relay", "Not delivered"])
            XCTAssertEqual(l[1].phase, .done)
            XCTAssertNil(l[1].at)
            XCTAssertTrue(l[2].detail?.hasPrefix("None of Alice’s devices picked it up within 7 days.") == true,
                          l[2].detail ?? "")
            XCTAssertFalse(l[2].detail?.contains("never left") == true)
        }
    }

    /// §6.4: without an expiry time, the reason is said without a date.
    func testNotDeliveredWithoutExpiryHasNoDate() throws {
        let never = try lines(sheet(delivery(.notDelivered)))
        XCTAssertEqual(never.last?.detail, "Expired before a relay accepted it. It never left this iPhone.")
        let lost = try lines(sheet(delivery(.notDelivered, deposited: t0 + 34),
                                   relays: [RelayHop(node: "K7QX2M4A", at: t0 + 34, size: 0)]))
        XCTAssertEqual(lost.last?.detail, "None of Alice’s devices picked it up within 7 days. The relay erased it.")
        let fr = try lines(sheet(delivery(.notDelivered)), size: 1024, "fr")
        XCTAssertEqual(fr.last?.detail, "Expiré avant qu’un relais l’accepte. Il n’a jamais quitté cet iPhone.")
        let lostFr = try lines(sheet(delivery(.notDelivered, deposited: t0 + 34)), size: 1024, "fr")
        XCTAssertEqual(lostFr.last?.detail,
                       "Aucun appareil de Alice ne l’a relevé en 7 jours. Le relais l’a effacé.")
    }

    /// §5.3: the stop line gives the lifetime the core exposes, never a
    /// number written in Swift.
    func testStopLineGivesTheRealLifetime() throws {
        let days = messageLifetimeSecs() / 86_400
        XCTAssertEqual(days, 7)
        let lost = delivery(.notDelivered, deposited: t0 + 34, expired: t0 + messageLifetimeSecs())
        let en = try XCTUnwrap(lines(sheet(lost)).last?.detail)
        XCTAssertTrue(en.contains("7 days"), en)
        XCTAssertFalse(en.contains("24 hours"), en)
        let fr = try XCTUnwrap(lines(sheet(lost), size: 1024, "fr").last?.detail)
        XCTAssertTrue(fr.contains("7 jours"), fr)
        XCTAssertFalse(fr.contains("24"), fr)
    }

    /// §5.3: a message on the network says until when it waits: its seal
    /// time plus the lifetime, formatted like the "erased on" date.
    func testOnNetworkMessageSaysUntilWhenItWaits() throws {
        let until = Date(timeIntervalSince1970: TimeInterval(t0 + messageLifetimeSecs()))
        let relays = [RelayHop(node: "K7QX2M4A", at: t0 + 34, size: 1024)]
        let md = sheet(delivery(.onNetwork, deposited: t0 + 34, devices: 2, left: 2), relays: relays)
        for (code, prefix) in [("en", "It waits on the relays until "), ("fr", "Il attend sur les relais jusqu’au ")] {
            let l = try lang(code)
            let on = MessageSheetModel.dayAndTime(until, bundle: l.bundle, locale: l.locale, timeZone: utc)
            let last = try XCTUnwrap(lines(md, size: 1024, code).last)
            XCTAssertEqual(last.phase, .ahead)
            XCTAssertEqual(last.detail, "\(prefix)\(on).", code)
        }
        // Past the expiry, the verdict line speaks: no "waits until" a past date.
        let l = try lang("en")
        let late = MessageSheetModel.lines(for: md, sealedSize: 1024, contactName: "Alice", bundle: l.bundle,
                                           locale: l.locale, timeZone: utc,
                                           now: until.addingTimeInterval(60))
        XCTAssertNil(late.last?.detail)
        // Not on the network: nothing waits yet, or it is over.
        XCTAssertNil(try lines(sheet(delivery(.pending, pending: 1))).last?.detail)
        let got = delivery(.received, deposited: t0 + 34, received: t0 + 60, devicesReceived: 1, left: 1)
        XCTAssertNil(try lines(sheet(got, relays: relays)).last?.detail)
    }

    /// §6.4: a sheet left open past the expiry shows the verdict line.
    func testVerdictFollowsTheClock() async {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = sheet(delivery(.onNetwork, deposited: t0 + 34, left: 1))
        await m.load()
        XCTAssertNil(m.verdict(at: Date(timeIntervalSince1970: TimeInterval(t0 + 3600))))
        XCTAssertNil(m.verdict(at: Date(timeIntervalSince1970: TimeInterval(t0 + 86_400 + 60))),
                     "a day later the message still waits on the relays")
        XCTAssertNotNil(m.verdict(at: Date(timeIntervalSince1970: TimeInterval(t0 + messageLifetimeSecs() + 60))))
    }

    // MARK: Delete confirmation

    /// §7.4 "Choix du cas", from the delivery the sheet shows.
    func testConfirmationCaseChoice() async throws {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = sheet(delivery(.pending, devices: 2, pending: 2))
        await m.load()
        XCTAssertEqual(m.confirmation, .pending)
        d.messageDeliveries[7] = sheet(delivery(.onNetwork, deposited: t0 + 1, devices: 2, left: 1, pending: 1))
        await m.load()
        XCTAssertEqual(m.confirmation, .mixed(left: 1, total: 2))
        let fr = try lang("fr")
        XCTAssertEqual(m.confirmationMessage(bundle: fr.bundle, locale: fr.locale),
                       "Il est déjà parti vers 1 de ses 2 appareils\u{00A0}: Alice le garde sur celui-ci. Le reste est annulé.")
        d.messageDeliveries[7] = sheet(delivery(.received, deposited: t0 + 1, received: t0 + 2, devices: 2,
                                                devicesReceived: 1, left: 2))
        await m.load()
        XCTAssertEqual(m.confirmation, .received)
        d.messageDeliveries[7] = sheet(delivery(.notDelivered, expired: t0 + 86_400))
        await m.load()
        XCTAssertEqual(m.confirmation, .notDelivered)
        XCTAssertTrue(m.canRetry)
        d.messageDeliveries[7] = nil
        await m.load()
        XCTAssertEqual(m.content, .sentElsewhere)
        XCTAssertEqual(m.confirmation, .sentElsewhere)

        let received = make(FakeDevice(), outgoing: false)
        await received.load()
        XCTAssertEqual(received.content, .received)
        XCTAssertEqual(received.confirmation, .receivedMessage)
        XCTAssertEqual(received.confirmation.title(otherDevices: 0, bundle: try lang("en").bundle, locale: Locale(identifier: "en")),
                       "Delete this message from this iPhone?")
    }

    /// The copies line follows §5.1; the confirmation counts my linked
    /// devices (the deletion goes to all of them) and never says they keep a copy.
    func testOwnCopiesLineAndLinkedDevicesTitle() async throws {
        let none = OwnCopies(total: 0, left: 0, waiting: 0)
        let waiting = OwnCopies(total: 1, left: 0, waiting: 1)
        let gone = OwnCopies(total: 1, left: 1, waiting: 0)
        let pending = delivery(.pending, pending: 1)
        let onNetwork = delivery(.onNetwork, deposited: t0 + 1, left: 1)
        let en = try lang("en")

        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = sheet(pending, own: waiting)
        await m.load()
        XCTAssertEqual(m.ownCopies, "Copy for your other devices: pending.")
        d.messageDeliveries[7] = sheet(onNetwork, own: gone)
        d.routes[7] = [RouteStepInfo(at: t0 + 5, step: "deposited", node: "K7QX2M4A", size: nil, deviceName: nil, own: true)]
        await m.load()
        let left = Date(timeIntervalSince1970: TimeInterval(t0 + 5)).formatted(.dateTime.hour().minute())
        XCTAssertEqual(m.ownCopies, "Copy for your other devices: left at \(left).")
        d.messageDeliveries[7] = sheet(onNetwork, own: none)
        await m.load()
        XCTAssertNil(m.ownCopies, "absent without a linked device")
        XCTAssertEqual(m.otherDevices, 0)
        XCTAssertEqual(m.confirmationTitle(bundle: en.bundle, locale: en.locale), "Delete from this iPhone?")
        XCTAssertEqual(m.confirmationMessage(bundle: en.bundle, locale: en.locale),
                       "It’s already on the network: Alice will still receive it.")

        // A linked device, even for a message sent before the link (no own copy).
        d.devicesList = [MyDeviceInfo(id: "aa", name: "iPhone", issuedAt: 1, thisDevice: true, admin: true),
                         MyDeviceInfo(id: "bb", name: "iPad", issuedAt: 1, thisDevice: false, admin: false)]
        await m.load()
        XCTAssertEqual(m.otherDevices, 1)
        XCTAssertEqual(m.confirmationTitle(bundle: en.bundle, locale: en.locale), "Delete from all your devices?")

        // A received message.
        let r = FakeDevice()
        let received = make(r, outgoing: false)
        r.devicesList = [MyDeviceInfo(id: "aa", name: "iPhone", issuedAt: 1, thisDevice: true, admin: true)]
        await received.load()
        XCTAssertEqual(received.otherDevices, 0)
        r.devicesList.append(MyDeviceInfo(id: "bb", name: "iPad", issuedAt: 1, thisDevice: false, admin: false))
        await received.load()
        XCTAssertEqual(received.otherDevices, 1)
        XCTAssertEqual(received.confirmationTitle(bundle: en.bundle, locale: en.locale),
                       "Delete this message from all your devices?")
        XCTAssertEqual(received.confirmationMessage(bundle: en.bundle, locale: en.locale), "Alice keeps their copy.")
    }

    // MARK: Devices

    /// §6.4 point 4: the card's names; two alike get the first 4
    /// characters of their id; a device off the card is "Removed device".
    func testDuplicateDeviceNamesGetIdPrefix() throws {
        let en = try lang("en")
        let rows = MessageSheetModel.deviceRows([
            device("a1b2c3d4", "Pixel", .received, deposited: t0 + 1, received: t0 + 60),
            device("e5f6a7b8", "Pixel", .onNetwork, deposited: t0 + 2),
            device("0a0b0c0d", "", .pending),
            device("1a1b1c1d", "iPad", .notDelivered, expired: t0 + 86_400),
        ], bundle: en.bundle, locale: en.locale, timeZone: utc)
        XCTAssertEqual(rows.map(\.name), ["Pixel · a1b2", "Pixel · e5f6", "Removed device", "iPad"])
        XCTAssertEqual(rows.map(\.status), ["received \(clock(t0 + 60, en.locale))",
                                            "on the network \(clock(t0 + 2, en.locale))", "pending", "not delivered"])
        XCTAssertEqual(rows.map(\.state), [.received, .onNetwork, .pending, .notDelivered])
        let fr = try lang("fr")
        let frRows = MessageSheetModel.deviceRows([device("0a0b0c0d", "", .pending)],
                                                  bundle: fr.bundle, locale: fr.locale, timeZone: utc)
        XCTAssertEqual(frRows.map(\.name), ["Appareil retiré"])
        XCTAssertEqual(frRows.map(\.status), ["en attente"])
        XCTAssertEqual(MessageSheetModel.devicesSentence(delivery(.received, devices: 2, devicesReceived: 1, left: 2),
                                                         bundle: fr.bundle, locale: fr.locale),
                       "Reçu sur 1 de ses 2 appareils.")
        XCTAssertNil(MessageSheetModel.devicesSentence(delivery(.onNetwork, devices: 2, left: 2),
                                                       bundle: fr.bundle, locale: fr.locale))
    }

    // MARK: Changes while open

    /// §9: the sheet follows its message, and closes when it is deleted
    /// elsewhere (a `.delivery` naming it removed, or the full reload).
    func testSheetClosesWhenTheMessageIsDeletedElsewhere() async {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = sheet(delivery(.pending, pending: 1))
        await m.load()
        XCTAssertEqual(m.confirmation, .pending)

        // A state change of this message refreshes the sheet.
        d.messageDeliveries[7] = sheet(delivery(.onNetwork, deposited: t0 + 1, left: 1),
                                       relays: [RelayHop(node: "K7QX2M4A", at: t0 + 1, size: 0)])
        d.deliveryUpdates[7] = DeliveryUpdate(messageId: 7, delivery: .state(.onNetwork), removed: false)
        await m.handle(.delivery(contact: "b", ids: [7]))
        XCTAssertEqual(m.confirmation, .pending, "another contact's change")
        await m.handle(.delivery(contact: "a", ids: [8]))
        XCTAssertEqual(m.confirmation, .pending, "another message")
        await m.handle(.delivery(contact: "a", ids: [6, 7]))
        XCTAssertEqual(m.confirmation, .onNetwork)
        XCTAssertEqual(m.lines.map(\.title).dropFirst().first, "Deposited on relay K7QX2M4A")

        // The full reload of the conversation refreshes it too, without
        // reading the whole conversation again.
        d.messageDeliveries[7] = sheet(delivery(.received, deposited: t0 + 1, received: t0 + 9, devicesReceived: 1, left: 1))
        let calls = d.messagesCalls
        await m.handle(.messages(contact: "a"))
        XCTAssertEqual(m.confirmation, .received)
        XCTAssertEqual(d.messagesCalls, calls, "a sent message refreshes its own row only")
        XCTAssertNil(m.exit)

        // Deleted elsewhere: a `.delivery` that names it removed closes it.
        d.deliveryUpdates[7] = nil
        await m.handle(.delivery(contact: "a", ids: [7]))
        XCTAssertEqual(m.exit, .removedElsewhere)

        // Or the reload no longer finds it.
        let d2 = FakeDevice()
        let m2 = make(d2)
        d2.messageDeliveries[7] = sheet(delivery(.pending, pending: 1))
        await m2.load()
        d2.messageList = ["a": []]
        await m2.handle(.messages(contact: "a"))
        XCTAssertEqual(m2.exit, .removedElsewhere)
    }

    // MARK: Actions

    /// §6.7: after a deletion from the sheet, the banner compares the
    /// state shown with the outcome; the sheet closes.
    func testDeleteFromTheSheetReportsTheBanner() async {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = sheet(delivery(.pending, devices: 2, pending: 2))
        await m.load()
        // One device's packet left while the dialog was open: the pending
        // text shown is corrected with the counts of the core's deletion.
        d.deleteResult = DeleteOutcome(deleted: 1, cancelled: 0, partlyCancelled: 1, alreadyLeft: 0,
                                       stillReceiving: ["Alice"], ownCopiesKept: false, devicesLeft: 1, devicesTotal: 2,
                                       changes: [])
        let shown = m.delivery
        await m.delete(shown: shown)
        XCTAssertEqual(d.deleted, [[7]])
        XCTAssertEqual(m.exit, .deleted(.partlyLeft(name: "Alice", left: 1, total: 2)))

        // A shown Pending has no device left: never "0 of 2".
        XCTAssertEqual(DeleteBanner.message(shown: .pending, outcome: d.deleteResult, contactName: "Alice",
                                            devices: (left: 0, total: 2)),
                       .alreadyLeft(name: "Alice"))

        let d2 = FakeDevice()
        let m2 = make(d2)
        d2.messageDeliveries[7] = sheet(delivery(.onNetwork, deposited: t0 + 1, devices: 2, left: 1, pending: 1))
        await m2.load()
        XCTAssertEqual(m2.confirmation, .mixed(left: 1, total: 2))
        d2.deleteResult = DeleteOutcome(deleted: 1, cancelled: 1, partlyCancelled: 0, alreadyLeft: 0,
                                        stillReceiving: [], ownCopiesKept: false, devicesLeft: 0, devicesTotal: 0, changes: [])
        await m2.delete(shown: m2.delivery)
        XCTAssertEqual(m2.exit, .deleted(nil))

        let d3 = FakeDevice()
        let m3 = make(d3)
        d3.messageDeliveries[7] = sheet(delivery(.pending, devices: 2, pending: 2))
        await m3.load()
        d3.deleteResult = DeleteOutcome(deleted: 1, cancelled: 0, partlyCancelled: 0, alreadyLeft: 1,
                                        stillReceiving: ["Alice"], ownCopiesKept: false, devicesLeft: 0, devicesTotal: 0, changes: [])
        await m3.delete(shown: m3.delivery)
        XCTAssertEqual(m3.exit, .deleted(.alreadyLeft(name: "Alice")))

        let d4 = FakeDevice()
        let m4 = make(d4)
        d4.messageDeliveries[7] = sheet(delivery(.pending, devices: 2, pending: 2))
        await m4.load()
        d4.deliveryError = BarkingError.Storage(detail: "full")
        await m4.delete(shown: m4.delivery)
        XCTAssertNil(m4.exit, "nothing changed: the sheet stays")
        XCTAssertEqual(m4.notice, .deleteFailed)
    }

    /// §6.4: Retry on a not delivered message; no reachable device says so.
    func testRetry() async {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = sheet(delivery(.notDelivered, expired: t0 + 86_400))
        await m.load()
        XCTAssertTrue(m.canRetry)
        d.messageDeliveries[7] = sheet(delivery(.pending, pending: 1))
        d.deliveryUpdates[7] = DeliveryUpdate(messageId: 7, delivery: .state(.pending), removed: false)
        await m.retry()
        XCTAssertEqual(d.retried, [7])
        XCTAssertEqual(m.confirmation, .pending, "refreshed at once")
        XCTAssertFalse(m.canRetry)

        // It moved meanwhile: no message, the sheet shows where it is.
        d.messageDeliveries[7] = sheet(delivery(.notDelivered, expired: t0 + 86_400))
        await m.load()
        d.retryError = BarkingError.NothingToRetry
        d.messageDeliveries[7] = sheet(delivery(.onNetwork, deposited: t0 + 1, left: 1))
        await m.retry()
        XCTAssertNil(m.notice)
        XCTAssertEqual(m.confirmation, .onNetwork)

        d.messageDeliveries[7] = sheet(delivery(.notDelivered, expired: t0 + 86_400))
        await m.load()
        d.retryError = BarkingError.NoSession
        await m.retry()
        XCTAssertEqual(m.notice, .noReachableDevice(name: "Alice"))
    }

    func testLoadsTheReactionDelivery() async {
        let d = FakeDevice()
        let m = make(d, outgoing: false)
        d.deliveryUpdates[7] = DeliveryUpdate(messageId: 7, delivery: nil, removed: false)
        d.reactionDeliveries[7] = ReactionDelivery(messageId: 7, emojis: ["❤️"], delivery: delivery(.notDelivered),
                                                   devices: [], relays: [],
                                                   ownCopies: OwnCopies(total: 0, left: 0, waiting: 0))
        await m.load()
        XCTAssertEqual(m.reaction?.emojis, ["❤️"])
        d.reactionDeliveries[7] = ReactionDelivery(messageId: 7, emojis: ["❤️"], delivery: delivery(.pending, pending: 1),
                                                   devices: [], relays: [],
                                                   ownCopies: OwnCopies(total: 0, left: 0, waiting: 0))
        await m.retryReaction()
        XCTAssertEqual(d.retryReactionsCalls, [7])
        XCTAssertEqual(m.reaction?.delivery.state, .pending)
    }

    private func reactionSheet(_ state: DeliveryState) -> ReactionDelivery {
        ReactionDelivery(messageId: 7, emojis: [], delivery: delivery(state), devices: [], relays: [],
                         ownCopies: OwnCopies(total: 0, left: 0, waiting: 0))
    }

    func testRetryReactionFailureKeepsTheReactionAndShowsNotice() async {
        let d = FakeDevice()
        let m = make(d, outgoing: false)
        d.deliveryUpdates[7] = DeliveryUpdate(messageId: 7, delivery: nil, removed: false)
        d.reactionDeliveries[7] = reactionSheet(.notDelivered)
        await m.load()
        d.retryReactionsError = BarkingError.NoSession
        d.reactionDeliveryError = BarkingError.Locked
        await m.retryReaction()
        XCTAssertEqual(m.notice, .reactionResendFailed)
        XCTAssertEqual(m.reaction?.delivery.state, .notDelivered, "the Resend button stays")
    }

    func testReactionReadErrorKeepsThePreviousReaction() async {
        let d = FakeDevice()
        let m = make(d, outgoing: false)
        d.deliveryUpdates[7] = DeliveryUpdate(messageId: 7, delivery: nil, removed: false)
        d.reactionDeliveries[7] = reactionSheet(.notDelivered)
        await m.load()
        d.reactionDeliveryError = BarkingError.Locked
        await m.refresh()
        await m.load()
        XCTAssertNotNil(m.reaction)
        // A successful nil still clears it.
        d.reactionDeliveryError = nil
        d.reactionDeliveries[7] = nil
        await m.refresh()
        XCTAssertNil(m.reaction)
    }

    // MARK: Rescue (spec invitations/rescue §10)

    /// 2026-11-27 14:02:00 UTC: 48 h and more after `t0`'s deposit would be
    /// later, but only the day shown matters here.
    private let rescueAt: UInt64 = 1_795_788_120
    /// A minute later: the copy may still be read.
    private var rescueSeen: Date { Date(timeIntervalSince1970: TimeInterval(rescueAt + 60)) }

    /// A one-device contact, on the network since `t0 + 34`, whose rescue
    /// copy was prepared at `rescueAt` (`rescueState`) and was not answered.
    private func rescued(rescueState: DeliveryState? = .onNetwork, devices: [DeviceDelivery]? = nil) -> MessageDelivery {
        sheet(delivery(.rescued, deposited: t0 + 34, left: 1),
              devices: devices ?? [device("a1b2", "Alice’s iPhone", .onNetwork, deposited: t0 + 34)],
              relays: [RelayHop(node: "K7QX2M4A", at: t0 + 34, size: 1024)],
              rescueSentAt: rescueAt, rescueState: rescueState)
    }

    /// The verdict line under the timeline: no device confirmed, a rescue
    /// copy, prepared on that day, has left; and the timeline's "dropped off" step says
    /// what a node could see.
    func testMessageSheetShowsRescueVerdictWithDate() async throws {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = rescued()
        await m.load()
        let fr = try lang("fr"), en = try lang("en")
        XCTAssertEqual(m.rescueVerdict(at: rescueSeen, bundle: fr.bundle, locale: fr.locale, timeZone: utc),
                       "Aucun appareil de Alice n’a confirmé la réception. Une copie de secours préparée le 27 nov. à 14:02 est partie\u{00A0}: Alice pourra la lire même sur un nouveau téléphone.")
        let verdictEn = try XCTUnwrap(m.rescueVerdict(at: rescueSeen, bundle: en.bundle, locale: en.locale, timeZone: utc))
        XCTAssertTrue(verdictEn.hasPrefix("No device of Alice confirmed receipt. A rescue copy prepared on Nov 27"), verdictEn)
        XCTAssertTrue(verdictEn.hasSuffix(": Alice can read it even on a new phone."), verdictEn)
        XCTAssertEqual(m.steps.map(\.id).last, "received", "the receipt is still ahead")

        let lines = try lines(rescued())
        let rescue = try XCTUnwrap(lines.first { $0.id == "rescue" })
        XCTAssertEqual(rescue.title, "Rescue copy dropped off")
        XCTAssertEqual(rescue.glyph, .rescued)
        XCTAssertEqual(rescue.phase, .done)
        XCTAssertNil(rescue.at, "its time is that of its sealing")
        XCTAssertTrue(rescue.privacy)
        XCTAssertEqual(rescue.detail, "Could see: a sealed packet, like an invitation, for a mailbox that changes every day. Not the sender, not the text. The IP address of whoever dropped it off.")
        XCTAssertEqual(lines.map(\.id), ["sealed", "relay-K7QX2M4A", "rescue", "received"])
        XCTAssertEqual(lines.last?.phase, .ahead)
    }

    /// The rescue copy still waits on this iPhone: nothing says it left.
    func testRescueStillPendingSaysNothingLeft() throws {
        let lines = try lines(rescued(rescueState: .pending))
        let rescue = try XCTUnwrap(lines.first { $0.id == "rescue" })
        XCTAssertEqual(rescue.phase, .ahead)
        XCTAssertNil(rescue.at)
        XCTAssertNil(rescue.detail, "no node saw it yet")
        XCTAssertNil(MessageSheetModel.rescueVerdict(rescued(rescueState: .pending), contactName: "Alice", now: rescueSeen))
    }

    /// A copy no relay answers for stays on the network for good. Once it has
    /// expired no relay holds it: nobody can read it on a new phone any more.
    /// The core rounds its expiry down to ten minutes: here, two early.
    func testAnExpiredRescueCopyIsNotSaidToBeReadable() async throws {
        let end = TimeInterval(rescueAt) + MessageSheetModel.lifetime - 120
        XCTAssertEqual(end.truncatingRemainder(dividingBy: 600), 0)
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = rescued()
        await m.load()
        XCTAssertNotNil(m.rescueVerdict(at: Date(timeIntervalSince1970: end - 1)))
        XCTAssertNil(m.rescueVerdict(at: Date(timeIntervalSince1970: end)))
        XCTAssertNil(m.rescueVerdict(at: Date(timeIntervalSince1970: end + 86_400)))
    }

    /// The phone's clock set back before the copy was prepared: its age is
    /// unknown, and nothing says that it can still be read.
    func testARescueCopyFromTheFutureIsNotSaidToBeReadable() async throws {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = rescued()
        await m.load()
        let at = TimeInterval(rescueAt)
        XCTAssertNil(m.rescueVerdict(at: Date(timeIntervalSince1970: at - 86_400)))
        XCTAssertNil(m.rescueVerdict(at: Date(timeIntervalSince1970: at - 1)))
        XCTAssertNotNil(m.rescueVerdict(at: Date(timeIntervalSince1970: at)))
    }

    /// The sheet asks once a minute, for the minute to come, so that the line
    /// never outlives the copy: one prepared in that minute is already told,
    /// one prepared after it is not.
    func testTheSheetAsksForTheMinuteToCome() async throws {
        for (ahead, told) in [(40.0, true), (300.0, false)] {
            let d = FakeDevice()
            let m = make(d)
            let sent = Date.now.timeIntervalSince1970 + ahead
            d.messageDeliveries[7] = sheet(
                delivery(.rescued, deposited: t0 + 34, left: 1),
                devices: [device("a1b2", "Alice’s iPhone", .onNetwork, deposited: t0 + 34)],
                rescueSentAt: UInt64(sent), rescueState: .onNetwork)
            await m.load()
            let line = try XCTUnwrap(m.rescueVerdict(at: Date(timeIntervalSince1970: sent)))
            let core = CoreService(device: d, runner: DirectRunner())
            let view = AccessibilityProbe.host(MessageSheet(core: core, messageId: 7, contact: "a", contactName: "Alice"))
            defer { view.window?.isHidden = true }
            var loaded = false
            for _ in 0..<50 where !loaded {
                try await Task.sleep(for: .milliseconds(100))
                loaded = AccessibilityProbe.find("Delivery", in: view) != nil
            }
            XCTAssertTrue(loaded, "the sheet did not load")
            XCTAssertEqual(AccessibilityProbe.find(line, in: view) != nil, told, "\(ahead) s ahead")
        }
    }

    /// A copy that failed may have expired before any relay took it: it was
    /// prepared, and no more is said. So too of one received: the receipt of
    /// the message itself marks its copy, were it still waiting here. And
    /// without a state: a message is Rescued before its copy has left.
    func testOnlyACopyOnTheNetworkIsSaidToHaveLeft() throws {
        let cases: [(DeliveryState, DeliveryState?)] = [(.notDelivered, .notDelivered), (.received, .received),
                                                        (.notDelivered, nil), (.rescued, nil)]
        for (message, state) in cases {
            let md = sheet(delivery(message, deposited: t0 + 34, left: 1), rescueSentAt: rescueAt, rescueState: state)
            XCTAssertNil(MessageSheetModel.rescueVerdict(md, contactName: "Alice", now: rescueSeen), "\(message)")
            for (code, title) in [("en", "Rescue copy prepared"), ("fr", "Copie de secours préparée")] {
                let l = try lang(code)
                let lines = MessageSheetModel.lines(for: md, sealedSize: nil, contactName: "Alice", bundle: l.bundle, locale: l.locale)
                let rescue = try XCTUnwrap(lines.first { $0.id == "rescue" })
                XCTAssertEqual(rescue.title, title)
                XCTAssertEqual(rescue.phase, .done)
                XCTAssertEqual(rescue.at, Date(timeIntervalSince1970: TimeInterval(rescueAt)))
                XCTAssertNil(rescue.detail)
                XCTAssertFalse(rescue.privacy)
            }
        }
    }

    /// Answered after the rescue: the step stays as history, no verdict.
    func testReceivedAfterRescueHasNoVerdict() throws {
        let md = sheet(delivery(.received, deposited: t0 + 34, received: rescueAt + 60, devicesReceived: 1, left: 1),
                       relays: [RelayHop(node: "K7QX2M4A", at: t0 + 34, size: 1024)],
                       rescueSentAt: rescueAt, rescueState: .received)
        XCTAssertNil(MessageSheetModel.rescueVerdict(md, contactName: "Alice", now: rescueSeen))
        let lines = try lines(md)
        XCTAssertEqual(lines.map(\.id), ["sealed", "relay-K7QX2M4A", "rescue", "received"])
        XCTAssertEqual(lines.map(\.phase), [.done, .done, .done, .done])
        XCTAssertEqual(lines[2].title, "Rescue copy prepared")
    }

    /// The rescue copy is not one of the contact's devices: a one-device
    /// contact lists none, and no "Removed device" appears for it.
    func testRescueLineNotCountedAsDevice() async throws {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = rescued()
        await m.load()
        XCTAssertFalse(m.showsDevices)
        XCTAssertEqual(m.devices.count, 1)
        XCTAssertFalse(m.devices.contains { $0.name == "Removed device" })
        XCTAssertFalse(m.lines.contains { $0.title.contains("Removed device") })
        XCTAssertNil(m.devicesSentence)
    }

    // MARK: Automatic resend (spec renvoi automatique)

    /// Never resent automatically: no line, nothing changes in the timeline.
    func testAutoResendLineHiddenAtZero() throws {
        let md = sheet(delivery(.onNetwork, deposited: t0 + 34, left: 1), autoResends: 0, autoResentAt: rescueAt)
        XCTAssertFalse(try lines(md).contains { $0.id == "auto-resend" })
    }

    /// "Sent again automatically (2/3)", dated by `at`, after the rescue line.
    func testAutoResendLineShowsCountAndTime() throws {
        let md = sheet(delivery(.rescued, deposited: t0 + 34, left: 1),
                       devices: [device("a1b2", "Alice’s iPhone", .onNetwork, deposited: t0 + 34)],
                       relays: [RelayHop(node: "K7QX2M4A", at: t0 + 34, size: 1024)],
                       rescueSentAt: rescueAt, rescueState: .onNetwork, autoResends: 2, autoResentAt: rescueAt)
        let en = try lines(md)
        XCTAssertEqual(en.map(\.id), ["sealed", "relay-K7QX2M4A", "rescue", "auto-resend", "received"])
        let line = try XCTUnwrap(en.first { $0.id == "auto-resend" })
        XCTAssertEqual(line.title, "Sent again automatically (2/3)")
        XCTAssertEqual(line.at, Date(timeIntervalSince1970: TimeInterval(rescueAt)))
        XCTAssertEqual(line.phase, .done)
        let fr = try XCTUnwrap(try lines(md, "fr").first { $0.id == "auto-resend" })
        XCTAssertEqual(fr.title, "Renvoyé automatiquement (2/3)")
    }

    /// Unanswered invitation: the legend's "On the network" reads "Awaiting acceptance".
    func testSheetAwaitingAcceptanceOnNetwork() async throws {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = sheet(delivery(.onNetwork, deposited: t0 + 34, left: 1), awaitingAcceptance: true)
        await m.load()
        XCTAssertTrue(m.awaitingAcceptance)
        let en = try lang("en")
        XCTAssertEqual(m.stateWord(bundle: en.bundle, locale: en.locale), "Awaiting acceptance")
        d.messageDeliveries[7] = sheet(delivery(.rescued, deposited: t0 + 34, left: 1), rescueSentAt: rescueAt,
                                       rescueState: .onNetwork, awaitingAcceptance: true)
        await m.load()
        XCTAssertFalse(m.awaitingAcceptance, "only On the network is replaced")
        XCTAssertEqual(m.stateWord(bundle: en.bundle, locale: en.locale), "Rescue prepared")
    }

    /// Not delivered keeps its word and its Retry, invitation or not.
    func testAwaitingAcceptanceKeepsNotDeliveredAndRetry() async throws {
        let d = FakeDevice()
        let m = make(d)
        d.messageDeliveries[7] = sheet(delivery(.notDelivered, expired: t0 + 86_400), awaitingAcceptance: true)
        await m.load()
        XCTAssertFalse(m.awaitingAcceptance)
        let fr = try lang("fr")
        XCTAssertEqual(m.stateWord(bundle: fr.bundle, locale: fr.locale), "Non distribué")
        XCTAssertTrue(m.canRetry)
        XCTAssertEqual(m.lines.last?.title, "Not delivered")
    }

    /// §6.4 "Erreur de lecture": a warning, the message unchanged.
    func testReadErrorSaysDetailsUnavailable() async throws {
        let d = FakeDevice()
        let m = make(d)
        d.deliveryError = BarkingError.Storage(detail: "x")
        await m.load()
        XCTAssertEqual(m.content, .unavailable)
        let fr = try lang("fr")
        XCTAssertEqual(String(localized: "Details unavailable. The message itself is unchanged.",
                              bundle: fr.bundle, locale: fr.locale),
                       "Détails indisponibles. Le message lui-même n’a pas changé.")
    }
}
