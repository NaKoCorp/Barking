import UserNotifications
import XCTest
@testable import Barking
@testable import BarkingKit

/// Transparency view (spec block 2b §5): the journal by day, its filter and
/// pages, and where the data is.
@MainActor
final class TransparencyModelTests: XCTestCase {
    private var utc: Calendar {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = TimeZone(identifier: "UTC")!
        return c
    }

    /// 2027-01-15 12:00 UTC.
    private let noon: UInt64 = 1_800_000_000 - 1_800_000_000 % 86_400 + 12 * 3_600

    /// The id grows with the time, as the core's does.
    private func entry(_ at: UInt64, security: Bool = false, key: String = "log.node_fetch",
                       args: [String] = ["K7QX2M4A", "3", "1"], id: Int64? = nil) -> LogEntry {
        LogEntry(id: id ?? Int64(at) - Int64(noon) + 1_000_000, at: at, family: security ? "security" : "node", key: key,
                 args: args, security: security)
    }

    private func model(_ d: FakeDevice, protection: String = "secure-enclave", push: PushToken? = nil,
                       now: UInt64? = nil) -> TransparencyModel {
        let token = push ?? Self.push(.authorized)
        return TransparencyModel(core: CoreService(device: d, runner: DirectRunner()), push: token,
                                 protection: { protection }, calendar: utc,
                                 locale: Locale(identifier: "en_US_POSIX"),
                                 now: { now.map { Date(timeIntervalSince1970: TimeInterval($0)) } ?? Date() })
    }

    private static func push(_ status: UNAuthorizationStatus, relay: Bool = true) -> PushToken {
        let push = PushToken()
        push.info = ["BarkingRelayHost": relay ? "relay.local" : ""]
        push.authorization = { status }
        return push
    }

    /// 20_405 days after the epoch: 2025-11-13.
    func testWakeRowsFromStatus() async {
        let d = FakeDevice()
        d.wakeStatusValue = WakeStatus(configSet: true, nodes: [
            WakeNode(node: "K7QX2M4A", mailboxes: 3, messages: true, acks: true, expiresDay: 20_405),
            WakeNode(node: "B2C3D4E5", mailboxes: 1, messages: false, acks: true, expiresDay: 20_405),
        ])
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.wakeRows.map(\.id), ["K7QX2M4A", "B2C3D4E5"])
        XCTAssertEqual(m.wakeRows.map(\.title), ["K7QX2M4A", "B2C3D4E5"])
        XCTAssertEqual(m.wakeRows[0].detail, "3 mailboxes · messages, receipts · until Nov 13, 2025")
        XCTAssertEqual(m.wakeRows[1].detail, "1 mailbox · receipts · until Nov 13, 2025")
    }

    func testWakeRowsEmpty() async {
        let m = model(FakeDevice())
        await m.load()
        XCTAssertTrue(m.wakeRows.isEmpty)
    }

    func testLastWakeNilIsNever() async {
        let m = model(FakeDevice())
        await m.load()
        XCTAssertNil(m.lastWake)
    }

    func testLastWakeFromPrefs() async {
        let d = FakeDevice()
        d.prefs.lastWake = noon
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.lastWake, Date(timeIntervalSince1970: TimeInterval(noon)))
    }

    func testWakeStateReusesTheNotificationsPriority() async {
        let off = FakeDevice()
        off.prefs.instant = false
        let a = model(off)
        await a.load()
        XCTAssertEqual(a.wakeState, .off)
        let b = model(FakeDevice(), push: Self.push(.denied))
        await b.load()
        XCTAssertEqual(b.wakeState, .denied)
        let c = model(FakeDevice(), push: Self.push(.authorized, relay: false))
        await c.load()
        XCTAssertEqual(c.wakeState, .noRelay)
    }

    /// Nothing is said on or off before it is read, and an iPhone not asked
    /// yet has refused nothing.
    func testWakeStateSaysOnlyWhatIsKnown() async {
        let m = model(FakeDevice(), push: Self.push(.notDetermined))
        XCTAssertNil(m.wakeState)
        XCTAssertEqual(m.wakeText, "Unavailable")
        await m.load()
        XCTAssertEqual(m.wakeState, .notAsked)
        XCTAssertEqual(m.wakeText, "Off: Barking has not asked to send notifications yet")
        let denied = model(FakeDevice(), push: Self.push(.denied))
        await denied.load()
        XCTAssertEqual(denied.wakeText, "Off: notifications are not allowed on this iPhone")
    }

    func testWaitingForTokenWhenOnWithoutToken() async {
        let push = Self.push(.authorized)
        let m = model(FakeDevice(), push: push)
        await m.load()
        XCTAssertEqual(m.wakeState, .on)
        XCTAssertTrue(m.waitingForToken)
        push.token = Data([1, 2, 3])
        await m.load()
        XCTAssertFalse(m.waitingForToken)
    }

    private struct Boom: Error {}

    func testFailedPrefsReadIsNotACleanState() async {
        let d = FakeDevice()
        d.prefsError = Boom()
        let m = model(d)
        await m.load()
        XCTAssertTrue(m.prefsFailed)
        XCTAssertNil(m.lastWake)
        XCTAssertFalse(m.waitingForToken)
        XCTAssertFalse(m.nodesFailed)
    }

    func testFailedWakeStatusReadIsNotNone() async {
        let d = FakeDevice()
        d.wakeStatusError = Boom()
        let m = model(d)
        await m.load()
        XCTAssertTrue(m.nodesFailed)
        XCTAssertFalse(m.prefsFailed)
        XCTAssertTrue(m.wakeRows.isEmpty)
        d.wakeStatusError = nil
        await m.load()
        XCTAssertFalse(m.nodesFailed)
    }

    func testOpeningTheViewWritesNothing() async {
        let push = Self.push(.denied)
        push.token = Data([1, 2, 3])
        let d = FakeDevice()
        let m = model(d, push: push)
        await m.load()
        XCTAssertEqual(m.wakeState, .denied)
        XCTAssertTrue(d.pushSettings.isEmpty, "the transparency view never calls setPush")
    }

    func testNotWaitingForTokenWhenOff() async {
        let d = FakeDevice()
        d.prefs.instant = false
        let m = model(d)
        await m.load()
        XCTAssertFalse(m.waitingForToken)
    }

    func testGroupsByDayNewestFirst() async {
        let d = FakeDevice()
        // Newest first, as the core gives them: two today, one yesterday, one three days ago.
        d.logEntries = [entry(noon + 600), entry(noon), entry(noon - 86_400), entry(noon - 3 * 86_400)]
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.days.count, 3)
        XCTAssertEqual(m.days.map { $0.rows.count }, [2, 1, 1])
        let dates = m.days.map(\.date)
        XCTAssertEqual(dates, dates.sorted(by: >))
        XCTAssertEqual(m.days[0].rows.map(\.at), [noon + 600, noon].map { Date(timeIntervalSince1970: TimeInterval($0)) })
        XCTAssertEqual(utc.startOfDay(for: m.days[0].rows[0].at), m.days[0].date)
    }

    func testTheJournalShowsEverythingByDefault() {
        XCTAssertEqual(model(FakeDevice()).filter, .everything)
    }

    func testSecurityFilter() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon + 3), entry(noon + 2, security: true, key: "log.contact_key_changed",
                                                args: ["Bob", "a", "b"]),
                        entry(noon + 1), entry(noon, security: true, key: "log.session_established",
                                               args: ["Bob", "02020202", "@initiator", "@post_quantum"])]
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.days.flatMap(\.rows).count, 4)
        await m.setFilter(.keysAndDevices)
        let rows = m.days.flatMap(\.rows)
        XCTAssertEqual(rows.count, 2)
        XCTAssertTrue(rows.allSatisfy(\.security))
        await m.setFilter(.everything)
        XCTAssertEqual(m.days.flatMap(\.rows).count, 4)
    }

    func testPagesOfOneHundred() async {
        let d = FakeDevice()
        d.logEntries = (0..<250).map { entry(noon + UInt64(250 - $0)) }
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.days.flatMap(\.rows).count, 100)
        XCTAssertTrue(m.canLoadMore)
        await m.loadMore()
        XCTAssertEqual(m.days.flatMap(\.rows).count, 200)
        await m.loadMore()
        XCTAssertEqual(m.days.flatMap(\.rows).count, 250)
        XCTAssertFalse(m.canLoadMore)
        // No row twice.
        let ids = m.days.flatMap(\.rows).map(\.id)
        XCTAssertEqual(Set(ids).count, 250)
    }

    /// Events logged while the user scrolls do not shift the next page.
    func testNextPageFollowsTheEventIdNotThePosition() async {
        let d = FakeDevice()
        d.logEntries = (0..<150).map { entry(noon + UInt64(150 - $0)) }
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.days.flatMap(\.rows).count, 100)
        // Five events arrive at the top, then the user scrolls.
        d.logEntries.insert(contentsOf: (0..<5).map { entry(noon + 200 + UInt64($0)) }.reversed(), at: 0)
        await m.loadMore()
        let ids = m.days.flatMap(\.rows).map(\.id)
        XCTAssertEqual(ids.count, 150)
        XCTAssertEqual(Set(ids).count, 150, "a row twice")
        XCTAssertEqual(ids, ids.sorted(by: >), "a gap or a reordering")
    }

    /// A clock that went back and forth must not make two groups of one day.
    func testSameDayIsOneGroupWhateverTheOrder() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon, id: 9), entry(noon - 86_400, id: 8), entry(noon + 60, id: 7)]
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.days.count, 2)
        XCTAssertEqual(Set(m.days.map(\.id)).count, 2)
        XCTAssertEqual(m.days[0].rows.map(\.id), [9, 7])
    }

    func testKeyProtectionCopyDoesNotOverclaim() {
        let enclave = TransparencyModel.dataRows(protection: "secure-enclave").first { $0.id == "key" }
        XCTAssertEqual(enclave?.detail, "Wrapped by a key that never leaves this iPhone's chip.")
        let keychain = TransparencyModel.dataRows(protection: "keychain").first { $0.id == "key" }
        XCTAssertEqual(keychain?.detail, "Kept in the keychain, without the Secure Enclave.")
        XCTAssertTrue(TransparencyModel.dataRows(protection: "keychain")[0].detail.contains("SQLCipher"))
    }

    /// §5.3: the nodes row gives the core's lifetime.
    func testNodesRowGivesTheRealLifetime() {
        let nodes = TransparencyModel.dataRows(protection: "keychain").first { $0.id == "nodes" }
        XCTAssertEqual(nodes?.detail, "Packets stay there at most 7 days.")
    }

    func testCountsArePlural() {
        let one = LogText.render(LogEntry(id: 1, at: 0, family: "device", key: "log.history_imported",
                                          args: ["1"], security: false), locale: Locale(identifier: "en"))
        let many = LogText.render(LogEntry(id: 1, at: 0, family: "device", key: "log.history_imported",
                                           args: ["7"], security: false), locale: Locale(identifier: "en"))
        XCTAssertTrue(one.hasPrefix("1 history message copied"), one)
        XCTAssertTrue(many.hasPrefix("7 history messages copied"), many)
    }

    /// Spec partie B: an attachment stored shows its sizes, its expiry and
    /// the metadata removed, translated; no raw token or byte count.
    func testAttachmentStoredIsReadable() {
        let entry = LogEntry(id: 1, at: 0, family: "node", key: "log.attachment_stored",
                             args: ["@attachment_stored_first", "3", "1800000000", "4194304", "1572864",
                                    "@stripped_location,@stripped_date"], security: false)
        let text = LogText.render(entry, locale: Locale(identifier: "en"))
        XCTAssertFalse(text.contains("@") || text.contains("1800000000") || text.contains("4194304"), text)
        XCTAssertTrue(text.hasPrefix("Attachment encrypted on 3 nodes until "), text)
        XCTAssertTrue(text.contains("removed: GPS, date)."), text)
        XCTAssertEqual(LogText.title(entry), "Attachment stored on nodes")
        XCTAssertEqual(LogGlyph.of(key: "log.attachment_stored"), .sent)
        XCTAssertEqual(LogGlyph.of(key: "log.attachment_erased"), .sent)
    }

    func testReasonsAndTransportAreTranslated() {
        let text = LogText.render(LogEntry(id: 1, at: 0, family: "packet", key: "log.packet_opened",
                                           args: ["Sam", "@transport_node", ""], security: false))
        XCTAssertFalse(text.contains("@"), text)
        XCTAssertTrue(text.contains("via a node") || text.contains("a node"), text)
    }

    func testDataLocationReflectsProtection() async {
        let enclave = model(FakeDevice(), protection: "secure-enclave")
        await enclave.load()
        XCTAssertTrue(enclave.dataRows.contains { $0.title == "Database key protected by the Secure Enclave" })
        let keychain = model(FakeDevice(), protection: "keychain")
        await keychain.load()
        XCTAssertTrue(keychain.dataRows.contains { $0.title == "Database key protected by the keychain only" })
        XCTAssertEqual(keychain.dataRows.count, 4)
    }

    func testRowTextComesFromKeyAndArgs() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon, key: "log.node_fetch", args: ["K7QX2M4A", "3", "1"])]
        let m = model(d)
        await m.load()
        let text = m.days[0].rows[0].text
        XCTAssertTrue(text.contains("K7QX2M4A"), text)
        XCTAssertFalse(text.hasPrefix("log."), text)
    }

    func testEveryCoreKeyRenders() {
        for key in logKeys() {
            // As many args as the longest text has placeholders (attachment stored: 6).
            let text = LogText.render(LogEntry(id: 1, at: 0, family: "node", key: key,
                                               args: ["a", "b", "c", "d", "e", "f"], security: false))
            XCTAssertFalse(text.isEmpty, key)
            XCTAssertNotEqual(text, key)
            XCTAssertFalse(text.contains("%"), "\(key): \(text)")
        }
    }

    func testContactDevicesLoad() async {
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: "zab2", alias: nil, displayName: "Maya", verified: false, inviteLine: .none)]
        d.contactDeviceList = ["zab2": [MyDeviceInfo(id: "aa", name: "Maya's iPhone", issuedAt: noon,
                                                     thisDevice: false, admin: false)]]
        let m = ContactModel(contact: "zab2", core: CoreService(device: d, runner: DirectRunner()))
        await m.load()
        XCTAssertEqual(m.devices.map(\.name), ["Maya's iPhone"])
    }

    /// UI review U-30: a short title, a meta line with the size in KB (no
    /// decimals, no raw bytes), and the explanation without the numbers.
    func testPacketRowIsStructured() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon, key: "log.packet_sealed",
                              args: ["16384", "@tier_large", "\(noon + 7 * 86_400)", "@intro_mailbox"])]
        let m = model(d)
        await m.load()
        let row = try? XCTUnwrap(m.days.first?.rows.first)
        XCTAssertEqual(row?.title, "Sent: first message of a session")
        XCTAssertEqual(row?.glyph, .sent)
        let meta = row?.meta ?? ""
        XCTAssertTrue(meta.contains("16 KB"), meta)
        XCTAssertTrue(meta.contains("large"), meta)
        XCTAssertTrue(meta.contains("expires"), meta)
        XCTAssertFalse(meta.contains("16384"), meta)
        let text = row?.text ?? ""
        XCTAssertFalse(text.contains("16384"), text)
        XCTAssertTrue(text.hasPrefix("First message of a session"), text)
        XCTAssertTrue(text.contains("Relays see the size"), text)
    }

    func testDailyPacketTitle() {
        let e = LogEntry(id: 1, at: 0, family: "packet", key: "log.packet_sealed",
                         args: ["2048", "@tier_small", "0", "@daily_mailbox"], security: false)
        XCTAssertEqual(LogText.title(e), "Sent: encrypted packet")
    }

    func testKilobytesHaveNoDecimals() {
        XCTAssertEqual(ByteSize.kilobytes(16_384), "16 KB")
        XCTAssertEqual(ByteSize.kilobytes(2_048), "2 KB")
        XCTAssertEqual(ByteSize.kilobytes(1_536), "2 KB")
        XCTAssertEqual(ByteSize.kilobytes(100), "1 KB")
    }

    /// Every key the core can log has a short title, in both languages.
    func testEveryCoreKeyHasATitle() {
        for key in logKeys() {
            let e = LogEntry(id: 1, at: 0, family: "node", key: key, args: ["a", "b", "c", "d"], security: false)
            let title = LogText.title(e)
            XCTAssertFalse(title.isEmpty, key)
            XCTAssertFalse(title.hasPrefix("log."), "\(key): \(title)")
            XCTAssertFalse(title.contains("%"), "\(key): \(title)")
            XCTAssertLessThan(title.count, 48, "\(key): \(title)")
        }
    }

    func testDirectionGlyphs() {
        XCTAssertEqual(LogGlyph.of(key: "log.packet_opened"), .received)
        XCTAssertEqual(LogGlyph.of(key: "log.ack_verified"), .verified)
        XCTAssertEqual(LogGlyph.of(key: "log.contact_key_changed"), .warning)
        XCTAssertEqual(LogGlyph.of(key: "log.device_linked"), .devices)
        XCTAssertEqual(LogGlyph.sent.symbol, "↑")
        XCTAssertEqual(LogGlyph.received.symbol, "↓")
        XCTAssertEqual(LogGlyph.warning.token, "danger")
        // Review B4 #5: a key this app does not know claims nothing.
        XCTAssertEqual(LogGlyph.of(key: "log.something_new"), .other)
        for key in ["log.link_finished", "log.sync_applied", "log.sync_skipped", "log.contact_card_updated",
                    "log.history_imported", "log.own_devices_updated", "log.seal_skipped", "log.admin_transfer_started",
                    "log.admin_transferred", "log.admin_received", "log.this_device_removed", "log.device_removed",
                    "log.remove_requested"] {
            XCTAssertEqual(LogGlyph.of(key: key), .devices, key)
        }
    }

    /// Rescue copies and the backup (spec §11.6): which way each went, and
    /// the journal titles the spec gives.
    func testRescueAndBackupJournal() throws {
        XCTAssertEqual(LogGlyph.of(key: "log.rescue_sent"), .sent)
        XCTAssertEqual(LogGlyph.of(key: "log.rescue_received"), .received)
        XCTAssertEqual(LogGlyph.of(key: "log.rescue_key_refused"), .warning)
        XCTAssertEqual(LogGlyph.of(key: "log.backup_written"), .sent)
        XCTAssertEqual(LogGlyph.of(key: "log.backup_deleted"), .sent)
        let path = try XCTUnwrap(Bundle.main.path(forResource: "Log", ofType: "strings", inDirectory: nil,
                                                  forLocalization: "fr"))
        let log = try XCTUnwrap(NSDictionary(contentsOfFile: path))
        XCTAssertEqual(log["log.title.rescue_sent"] as? String, "Copie de secours préparée pour %1$@")
        XCTAssertEqual(log["log.title.rescue_received"] as? String, "Copie de secours reçue")
    }

    /// Review B4 #6: the disclosure shows only when two lines cut the text.
    func testDisclosureFollowsTheCut() {
        XCTAssertTrue(JournalText.isCut(full: 60, clamped: 40))
        XCTAssertFalse(JournalText.isCut(full: 40, clamped: 40))
        XCTAssertFalse(JournalText.isCut(full: 40.4, clamped: 40), "rounding is not a cut")
    }

    // MARK: Media (spec GIF §6.7, spec §6.3)

    private var noonDay: UInt32 { UInt32(noon / 86_400) }

    private func usage(_ day: UInt32, searches: UInt32 = 0, previews: UInt32 = 0, shown: UInt32 = 0,
                       sent: UInt32 = 0) -> MediaUsageDayInfo {
        MediaUsageDayInfo(day: day, provider: 1, searches: searches, shown: shown, sent: sent, previews: previews)
    }

    /// Every call to Klipy counts: searches (trending too), previews and
    /// items shown, of every kind. An item sent asks Klipy nothing.
    func testKlipyLineCountsEveryCall() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon)]
        d.gifUsageDays = [usage(noonDay, searches: 2, shown: 1, sent: 4)]
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.days.count, 1)
        XCTAssertEqual(m.days[0].media, ["Klipy contacted 3 times · 2 searches, 0 previews, 1 item shown"])
        XCTAssertEqual(m.days[0].rows.count, 1)
    }

    /// Usage comes per day and provider (spec §6.3): one line per
    /// provider, each with its own counts, in the order of the providers.
    func testOneLinePerProvider() async {
        let d = FakeDevice()
        d.kindProviders[.clip] = MediaProviderInfo(id: 9, name: "Other", warningVersion: 1,
                                                    privacyUrl: "https://other.invalid/privacy", kinds: [.clip])
        d.logEntries = [entry(noon)]
        d.gifUsageDays = [
            MediaUsageDayInfo(day: noonDay, provider: 9, searches: 5, shown: 7, sent: 0, previews: 3),
            usage(noonDay, searches: 2, shown: 1),
        ]
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.days.count, 1)
        XCTAssertEqual(m.days[0].media, ["Klipy contacted 3 times · 2 searches, 0 previews, 1 item shown",
                                         "Other contacted 15 times · 5 searches, 3 previews, 7 items shown"])
    }

    /// A provider no longer in use still shows its past calls, without a name.
    func testUsageOfAnUnknownProviderStillShows() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon)]
        d.gifUsageDays = [MediaUsageDayInfo(day: noonDay, provider: 9, searches: 1, shown: 0, sent: 0, previews: 0)]
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.days[0].media.count, 1)
    }

    func testKlipyLinePlurals() {
        let en = Locale(identifier: "en")
        let fr = Locale(identifier: "fr")
        func line(_ s: UInt32, _ p: UInt32, _ g: UInt32, _ locale: Locale) -> String {
            TransparencyModel.usageLine(name: "Klipy", searches: s, previews: p, shown: g,
                                        bundle: .strings(for: locale), locale: locale)
        }
        XCTAssertEqual(line(1, 0, 0, en), "Klipy contacted 1 time · 1 search, 0 previews, 0 items shown")
        XCTAssertEqual(line(9, 2, 5, en), "Klipy contacted 16 times · 9 searches, 2 previews, 5 items shown")
        XCTAssertEqual(line(0, 1, 1, en), "Klipy contacted 2 times · 0 searches, 1 preview, 1 item shown")
        XCTAssertEqual(line(1, 0, 0, fr), "Klipy a été contacté 1 fois · 1 recherche, 0 aperçu, 0 élément affiché")
        XCTAssertEqual(line(9, 2, 5, fr), "Klipy a été contacté 16 fois · 9 recherches, 2 aperçus, 5 éléments affichés")
    }

    /// A day with media calls and no journal entry still shows, in its place.
    func testKlipyLineOnADayWithoutEntries() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon), entry(noon - 3 * 86_400)]
        d.gifUsageDays = [usage(noonDay - 1, searches: 1)]
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.days.count, 3)
        XCTAssertEqual(m.days[1].date, utc.startOfDay(for: Date(timeIntervalSince1970: TimeInterval(noon - 86_400))))
        XCTAssertTrue(m.days[1].rows.isEmpty)
        XCTAssertFalse(m.days[1].media.isEmpty)
        XCTAssertEqual(m.days.map(\.date), m.days.map(\.date).sorted(by: >))
        // The usage line never drives the journal's pages.
        XCTAssertEqual(m.oldestID, m.days[2].rows.last?.id)
    }

    /// The core counts on the phone's own date: a search at 19:00 in
    /// California (03:00 UTC the next day) shows on that evening's day, with
    /// its journal entries, not on tomorrow's.
    func testKlipyLineOnTheLocalDayWestOfUTC() async {
        let la = TimeZone(identifier: "America/Los_Angeles")!
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = la
        // 2026-11-27 19:00 PST (UTC-8) = 2026-11-28 03:00 UTC.
        let evening: UInt64 = 1_795_834_800
        let at = Date(timeIntervalSince1970: TimeInterval(evening))
        XCTAssertEqual(GifDay.utcOffset(at: at, in: la), -8 * 3_600)
        let day = GifDay.number(of: at, in: la)
        XCTAssertEqual(day, UInt32(evening / 86_400) - 1, "the UTC day is already the next one")
        let d = FakeDevice()
        d.logEntries = [entry(evening)]
        d.gifUsageDays = [usage(day, searches: 1)]
        let m = TransparencyModel(core: CoreService(device: d, runner: DirectRunner()), push: Self.push(.authorized),
                                  protection: { "secure-enclave" }, calendar: calendar,
                                  locale: Locale(identifier: "en_US_POSIX"))
        await m.load()
        XCTAssertEqual(m.days.count, 1)
        XCTAssertEqual(m.days[0].date, calendar.startOfDay(for: at))
        XCTAssertEqual(m.days[0].rows.count, 1)
        XCTAssertFalse(m.days[0].media.isEmpty)
        XCTAssertEqual(GifDay.date(of: day, in: calendar), calendar.startOfDay(for: at))
    }

    /// Only sends, or nothing: no line.
    func testNoKlipyLineWithoutACall() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon)]
        d.gifUsageDays = [usage(noonDay, sent: 3)]
        let m = model(d)
        await m.load()
        XCTAssertTrue(m.days[0].media.isEmpty)
    }

    /// "Keys and devices" lists the security events only.
    func testNoKlipyLineUnderKeysAndDevices() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon, security: true, key: "log.contact_key_changed", args: ["Bob", "a", "b"])]
        d.gifUsageDays = [usage(noonDay, searches: 1)]
        let m = model(d)
        await m.load()
        XCTAssertFalse(m.days[0].media.isEmpty)
        await m.setFilter(.keysAndDevices)
        XCTAssertTrue(m.days.allSatisfy { $0.media.isEmpty })
    }

    // MARK: Relay list site

    /// One line per day with a contact, in its place among the journal's
    /// days, and not among the events of "Keys and devices".
    func testTransparencyCountsSiteContactsPerDay() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon), entry(noon - 3 * 86_400)]
        d.listUsage = [RelayListUsage(day: noonDay, contacts: 3), RelayListUsage(day: noonDay - 1, contacts: 1)]
        let m = model(d, now: noon)
        await m.load()
        XCTAssertEqual(m.days.map(\.relayList), ["Relay list: site contacted 3 times",
                                                 "Relay list: site contacted 1 time", nil])
        XCTAssertEqual(m.days.map(\.rows.count), [1, 0, 1])
        XCTAssertEqual(m.days[1].date, utc.startOfDay(for: Date(timeIntervalSince1970: TimeInterval(noon - 86_400))))
        await m.setFilter(.keysAndDevices)
        XCTAssertTrue(m.days.allSatisfy { $0.relayList == nil })
    }

    /// "Nothing yet" is never above a line.
    func testAListLineAloneIsNotNothing() async {
        let d = FakeDevice()
        let m = model(d, now: noon)
        await m.load()
        XCTAssertTrue(m.isEmpty)
        d.listUsage = [RelayListUsage(day: noonDay, contacts: 1)]
        await m.load()
        XCTAssertEqual(m.days.map(\.relayList), ["Relay list: site contacted 1 time"])
        XCTAssertFalse(m.isEmpty)
        await m.setFilter(.keysAndDevices)
        XCTAssertTrue(m.isEmpty)
    }

    func testNoLineWithoutContact() async {
        let d = FakeDevice()
        d.logEntries = [entry(noon)]
        let m = model(d, now: noon)
        await m.load()
        XCTAssertEqual(m.days.map(\.relayList), [nil])
        d.listUsage = [RelayListUsage(day: noonDay, contacts: 0), RelayListUsage(day: noonDay - 1, contacts: 0)]
        await m.load()
        XCTAssertEqual(m.days.map(\.relayList), [nil], "neither a line nor a day")
    }

    /// The core counts by UTC day: in the evening west of Greenwich, that
    /// day is tomorrow's, which the journal never shows.
    func testSiteContactsAreNeverUnderTomorrow() async {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "America/Los_Angeles")!
        // 2026-11-27 19:00 PST = 2026-11-28 03:00 UTC.
        let evening: UInt64 = 1_795_834_800
        let day = UInt32(evening / 86_400)
        let d = FakeDevice()
        d.logEntries = [entry(evening)]
        d.listUsage = [RelayListUsage(day: day, contacts: 2), RelayListUsage(day: day - 1, contacts: 1)]
        let m = TransparencyModel(core: CoreService(device: d, runner: DirectRunner()), push: Self.push(.authorized),
                                  protection: { "secure-enclave" }, calendar: calendar,
                                  locale: Locale(identifier: "en_US_POSIX"),
                                  now: { Date(timeIntervalSince1970: TimeInterval(evening)) })
        await m.load()
        XCTAssertEqual(m.days.map(\.relayList), ["Relay list: site contacted 3 times"])
        XCTAssertEqual(m.days[0].rows.count, 1)
    }

    func testRelayListLineInFrench() {
        let fr = Locale(identifier: "fr")
        XCTAssertEqual(TransparencyModel.relayListLine(1, bundle: .strings(for: fr), locale: fr),
                       "Liste de relais\u{00A0}: site contacté 1 fois")
        XCTAssertEqual(TransparencyModel.relayListLine(4, bundle: .strings(for: fr), locale: fr),
                       "Liste de relais\u{00A0}: site contacté 4 fois")
    }

    // MARK: Who sees what

    /// The map follows the settings; what is not read is "unavailable".
    func testTheMapFollowsTheSettings() async {
        let d = FakeDevice()
        let m = model(d)
        XCTAssertNil(m.map, "nothing is said before the settings are read")
        await m.load()
        XCTAssertEqual(m.map, .make(wake: .on, subscribed: false, media: false, provider: "Klipy", backup: .notHeld))
        d.gifSettingsInfo.enabled = true
        d.prefs.instant = false
        d.backup.enabled = true
        await m.load()
        XCTAssertEqual(m.map, .make(wake: .off, subscribed: false, media: true, provider: "Klipy", backup: .held))
    }

    /// Off, a node not reached since may still hold the token: the map says
    /// it as "Subscribed nodes" does.
    func testANodeThatKeepsTheSubscriptionIsOnTheMap() async {
        let d = FakeDevice()
        d.prefs.instant = false
        d.wakeStatusValue = WakeStatus(configSet: false, nodes: [
            WakeNode(node: "K7QX2M4A", mailboxes: 1, messages: true, acks: false, expiresDay: 20_405)])
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.wakeRows.count, 1)
        XCTAssertEqual(m.map, .make(wake: .off, subscribed: true, media: false, provider: "Klipy", backup: .notHeld))
        d.wakeStatusError = Boom()
        await m.load()
        XCTAssertEqual(m.map, .make(wake: .off, subscribed: nil, media: false, provider: "Klipy", backup: .notHeld))
    }

    /// Back in the app, the settings are read again and the journal stays:
    /// what failed, or changed in the iPhone's Settings, is not shown as
    /// before.
    func testTheSettingsAreReadAgain() async {
        let d = FakeDevice()
        d.logEntries = (0..<150).map { entry(noon + UInt64(150 - $0)) }
        let push = Self.push(.authorized)
        d.prefsError = BarkingError.Storage(detail: "locked")
        let m = model(d, push: push)
        await m.load()
        await m.loadMore()
        XCTAssertEqual(m.map?.state(.apple), .unavailable)
        d.prefsError = nil
        await m.readSettings()
        XCTAssertEqual(m.map?.state(.apple), .on)
        XCTAssertFalse(m.prefsFailed)
        push.authorization = { .denied }
        await m.readSettings()
        XCTAssertEqual(m.wakeState, .denied)
        XCTAssertNotEqual(m.map?.state(.apple), .on)
        XCTAssertEqual(m.days.flatMap(\.rows).count, 150, "the journal keeps its pages")
    }

    /// Holds the first call until `release`, then fails every other call, as
    /// a read that waited for the core's lock and did not get it.
    private final class LateRunner: CallRunner, @unchecked Sendable {
        private let lock = NSLock()
        private var waiting: CheckedContinuation<Void, Never>?
        private var calls = 0
        private var failing = false
        var isHolding: Bool { lock.withLock { waiting != nil } }

        func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
            if lock.withLock({ calls += 1; return calls == 1 }) {
                await withCheckedContinuation { c in lock.withLock { waiting = c } }
            }
            if lock.withLock({ failing }) { throw BarkingError.Locked }
            return try body()
        }

        func release() {
            let c = lock.withLock { failing = true; defer { waiting = nil }; return waiting }
            c?.resume()
        }
    }

    /// The person left while the first read waited for the lock, and came
    /// back: it ends last, and does not undo what the second one read.
    func testALateReadDoesNotReplaceANewerOne() async throws {
        let d = FakeDevice(), runner = LateRunner()
        d.gifSettingsInfo.enabled = true
        d.prefs.lastWake = noon
        d.wakeStatusValue = WakeStatus(configSet: true, nodes: [
            WakeNode(node: "K7QX2M4A", mailboxes: 1, messages: true, acks: false, expiresDay: 20_405)])
        let m = TransparencyModel(core: CoreService(device: d, runner: runner), push: Self.push(.authorized),
                                  protection: { "keychain" }, calendar: utc, locale: Locale(identifier: "en_US_POSIX"))
        let first = Task { await m.readSettings() }
        for _ in 0..<500 where !runner.isHolding { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(runner.isHolding)
        await m.readSettings()
        let read = DataMap.make(wake: .on, subscribed: true, media: true, provider: "Klipy", backup: .notHeld)
        XCTAssertEqual(m.map, read)
        runner.release()
        await first.value
        XCTAssertEqual(m.map, read)
        XCTAssertFalse(m.prefsFailed)
        XCTAssertFalse(m.nodesFailed)
        XCTAssertEqual(m.wakeRows.count, 1)
        XCTAssertNotNil(m.lastWake)
    }

    func testASettingNotReadIsUnavailable() async {
        let d = FakeDevice()
        let error = BarkingError.Storage(detail: "locked")
        d.prefsError = error
        d.gifSettingsError = error
        d.backupStatusError = error
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.map, .make(wake: nil, subscribed: false, media: nil, provider: "Klipy", backup: nil))
    }

    /// Turned off, the copy stays on the nodes that the erase did not reach;
    /// while a backup is looked for, nobody knows.
    func testABackupNotErasedStillCounts() {
        var status = FakeDevice().backup
        XCTAssertEqual(TransparencyModel.backup(status), .notHeld)
        for admin in [true, false] {
            status.isAdmin = admin
            status.erase = EraseSummary(left: 2, until: 1_800_000_000)
            XCTAssertEqual(TransparencyModel.backup(status), .erasing, "on every device")
        }
        status.erase = nil
        status.restorePending = true
        XCTAssertNil(TransparencyModel.backup(status))
        XCTAssertNil(TransparencyModel.backup(nil))
    }

    /// A linked device whose admin runs an earlier version is not told that a
    /// node still holds a copy: it does not say the backup is gone.
    func testALinkedDeviceDoesNotSayTheBackupIsGone() async {
        let d = FakeDevice()
        d.backup.isAdmin = false
        XCTAssertEqual(TransparencyModel.backup(d.backup), .managedElsewhere)
        let m = model(d)
        await m.load()
        let sees = m.map?.card(.relays, locale: Locale(identifier: "en_US")).sees ?? []
        XCTAssertTrue(sees.contains { $0.hasPrefix("Contacts backup: managed from the device that holds your phrase.") }, "\(sees)")
        d.backup.enabled = true
        XCTAssertEqual(TransparencyModel.backup(d.backup), .held)
    }
}
