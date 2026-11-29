import XCTest
@testable import Barking
@testable import BarkingKit

/// Settings › Contacts backup (spec §11.5): the owner check before every
/// action the user starts, the confirmations, and what the screen says.
@MainActor
final class BackupModelTests: XCTestCase {
    /// An owner check that answers `allow` and counts how often it was asked.
    @MainActor private final class OwnerStub {
        var allow: Bool
        private(set) var asked = 0
        init(allow: Bool) { self.allow = allow }
        func check() async -> Bool {
            asked += 1
            return allow
        }
    }

    private func model(_ d: FakeDevice, _ owner: OwnerStub) -> BackupModel {
        BackupModel(core: CoreService(device: d, runner: DirectRunner()), owner: { await owner.check() })
    }

    private func status(enabled: Bool = false, admin: Bool = true, pending: Bool = false,
                        written: UInt64? = nil, nodes: Int = 0, size: UInt32 = 0,
                        error: BackupError? = nil) -> BackupStatus {
        BackupStatus(enabled: enabled, isAdmin: admin, restorePending: pending, lastWritten: written,
                     nodes: (0..<nodes).map { "node\($0)" }, sizeBucket: size, lastError: error)
    }

    private func french() throws -> Bundle {
        try XCTUnwrap(Bundle.main.path(forResource: "fr", ofType: "lproj").flatMap(Bundle.init(path:)))
    }

    private let fr = Locale(identifier: "fr_FR")
    private let now = Date(timeIntervalSince1970: 1_795_000_000)

    /// Face ID refused: no call reaches the core and nothing is reported;
    /// confirmed: one write within the app's sync budget, its outcome shown.
    func testActivateRequiresOwnerConfirmation() async {
        let d = FakeDevice()
        let owner = OwnerStub(allow: false)
        let m = model(d, owner)
        await m.load()
        XCTAssertEqual(m.phase, .off)

        await m.enable()
        XCTAssertEqual(owner.asked, 1)
        XCTAssertEqual(d.enableDeadlines, [])
        XCTAssertFalse(m.failed)
        XCTAssertEqual(m.phase, .off)

        owner.allow = true
        d.enableResult = status(written: 1_794_990_000, nodes: 5, size: 16_384)
        await m.enable()
        XCTAssertEqual(d.enableDeadlines, [Budget.appSyncMs])
        XCTAssertFalse(m.failed)
        XCTAssertEqual(m.phase, .on(.ok))
    }

    /// Erasing asks the owner, then a confirmation; only the confirmation's
    /// button erases, and the backup then reads as off.
    func testEraseRequiresConfirmation() async {
        let d = FakeDevice()
        d.backup = status(enabled: true, written: 1_794_990_000, nodes: 5, size: 16_384)
        let owner = OwnerStub(allow: false)
        let m = model(d, owner)
        await m.load()

        await m.requestErase()
        XCTAssertFalse(m.confirmingErase)
        XCTAssertFalse(m.failed)
        await m.confirmErase()
        XCTAssertEqual(d.eraseDeadlines, [], "no erase without the confirmation")

        owner.allow = true
        await m.requestErase()
        XCTAssertTrue(m.confirmingErase)
        XCTAssertEqual(d.eraseDeadlines, [], "the owner check alone erases nothing")
        // The dialog clears its binding before the button's task runs.
        m.confirmingErase = false
        await m.confirmErase()
        XCTAssertEqual(d.eraseDeadlines, [Budget.appSyncMs])
        XCTAssertFalse(m.confirmingErase)
        XCTAssertEqual(m.phase, .off)
    }

    /// No node took the deletion: the backup is off anyway, and the screen
    /// says the erase did not go through.
    func testEraseThatReachesNoNodeReadsBackOff() async {
        let d = FakeDevice()
        d.backup = status(enabled: true, written: 1_794_990_000, nodes: 5)
        d.backupError = BarkingError.Network(detail: "no node took the deletion")
        let m = model(d, OwnerStub(allow: true))
        await m.load()
        await m.requestErase()
        await m.confirmErase()
        XCTAssertTrue(m.failed)
        XCTAssertEqual(m.phase, .off)
    }

    /// A linked device shows the state read-only: nothing asks the owner,
    /// nothing reaches the core.
    func testLinkedDeviceIsReadOnly() async {
        let d = FakeDevice()
        d.backup = status(enabled: true, admin: false, written: 1_794_990_000, nodes: 5)
        let owner = OwnerStub(allow: true)
        let m = model(d, owner)
        await m.load()
        XCTAssertEqual(m.phase, .linked)

        await m.enable()
        await m.requestErase()
        await m.confirmErase()
        await m.requestAbandon()
        XCTAssertEqual(owner.asked, 0)
        XCTAssertFalse(m.confirmingErase)
        XCTAssertFalse(m.confirmingAbandon)
        XCTAssertEqual(d.enableDeadlines, [])
        XCTAssertEqual(d.eraseDeadlines, [])
        XCTAssertEqual(d.abandonCalls, 0)
    }

    /// Restore pending: turning on is not offered; "Retry restore" reads
    /// again, and only a found backup or none ends the wait.
    func testRestorePendingBlocksActivationAndOffersRetry() async {
        let d = FakeDevice()
        d.backup = status(pending: true)
        let owner = OwnerStub(allow: true)
        let m = model(d, owner)
        await m.load()
        XCTAssertEqual(m.phase, .restorePending)

        await m.enable()
        XCTAssertEqual(owner.asked, 0)
        XCTAssertEqual(d.enableDeadlines, [])

        d.restoreAnswers = [.unreachable]
        await m.retryRestore()
        XCTAssertEqual(m.restoreOutcome, .unreachable)
        XCTAssertEqual(m.phase, .restorePending)

        d.restoreError = BarkingError.BackupUnreadable
        await m.retryRestore()
        XCTAssertEqual(m.restoreOutcome, .unreadable)
        XCTAssertEqual(m.phase, .restorePending)

        d.restoreError = nil
        d.restoreAnswers = [.found(contacts: 3)]
        await m.retryRestore()
        XCTAssertEqual(m.restoreOutcome, .found(3))
        XCTAssertEqual(m.phase, .off, "found: activation is possible")
        XCTAssertEqual(d.restoreDeadlines.count, 3)
        XCTAssertEqual(d.abandonCalls, 0)
    }

    /// "Go on without your backup" (R46): the owner refuses, nothing is
    /// given up; the owner accepts, a confirmation still comes first; then
    /// the restore is over and a new backup can be turned on.
    func testGoOnWithoutBackupRequiresOwnerAndConfirmation() async {
        let d = FakeDevice()
        d.backup = status(pending: true)
        let owner = OwnerStub(allow: false)
        let m = model(d, owner)
        await m.load()

        await m.requestAbandon()
        XCTAssertEqual(owner.asked, 1)
        XCTAssertFalse(m.confirmingAbandon)
        XCTAssertFalse(m.failed)
        await m.confirmAbandon()
        XCTAssertEqual(d.abandonCalls, 0)

        owner.allow = true
        await m.requestAbandon()
        XCTAssertTrue(m.confirmingAbandon)
        XCTAssertEqual(d.abandonCalls, 0)
        m.confirmingAbandon = false
        await m.confirmAbandon()
        XCTAssertEqual(d.abandonCalls, 1)
        XCTAssertEqual(m.phase, .off)

        await m.enable()
        XCTAssertEqual(d.enableDeadlines, [Budget.appSyncMs])
    }

    /// Fewer than 5 nodes: a warn line with the count, singular in French
    /// too. No node: "not backed up yet", and "Try again" syncs.
    func testPartialAndUnreachableStatus() async throws {
        let d = FakeDevice()
        d.backup = status(enabled: true, written: 1_794_990_000, nodes: 3, error: .partial)
        let m = model(d, OwnerStub(allow: true))
        await m.load()
        XCTAssertEqual(m.phase, .on(.partial(nodes: 3)))
        let bundle = try french()
        XCTAssertEqual(BackupModel.partialLine(nodes: 3, bundle: bundle, locale: fr), "Sauvegardée sur 3 nœuds sur 5")
        XCTAssertEqual(BackupModel.partialLine(nodes: 1, bundle: bundle, locale: fr), "Sauvegardée sur 1 nœud sur 5")

        d.backup = status(enabled: true, error: .unreachable)
        await m.load()
        XCTAssertEqual(m.phase, .on(.notYet))
        XCTAssertEqual(BackupModel.subtitle(d.backup, now: now, bundle: bundle, locale: fr),
                       "Pas encore sauvegardée · aucun nœud joignable")
        let syncs = d.syncCalls
        await m.retryWrite()
        XCTAssertEqual(d.syncCalls, syncs + 1)

        d.backup = status(enabled: true, written: 1_794_990_000, nodes: 5, error: .unreachable)
        await m.load()
        XCTAssertEqual(m.phase, .on(.unreachable))
    }

    /// "Last backup · 3 h ago · 5 nodes · 64 KB": nodes counted with their
    /// plural, the size in whole kilobytes; the row says off or on.
    func testStatusLineUsesPluralNodesAndKB() throws {
        let bundle = try french()
        let written = UInt64(now.timeIntervalSince1970) - 3 * 3_600
        let five = status(enabled: true, written: written, nodes: 5, size: 65_536)
        let line = try XCTUnwrap(BackupModel.statusLine(five, now: now, bundle: bundle, locale: fr))
        XCTAssertTrue(line.hasPrefix("Dernière sauvegarde · "), line)
        XCTAssertTrue(line.hasSuffix(" · 5 nœuds · 64 Ko"), line)
        XCTAssertTrue(line.contains("3"), line)

        let one = status(enabled: true, written: written, nodes: 1, size: 16_384)
        let single = try XCTUnwrap(BackupModel.statusLine(one, now: now, bundle: bundle, locale: fr))
        XCTAssertTrue(single.hasSuffix(" · 1 nœud · 16 Ko"), single)

        let en = try XCTUnwrap(BackupModel.statusLine(five, now: now, locale: Locale(identifier: "en_US")))
        XCTAssertTrue(en.hasPrefix("Last backup · "), en)
        XCTAssertTrue(en.hasSuffix(" · 5 nodes · 64 KB"), en)

        XCTAssertNil(BackupModel.statusLine(status(enabled: true), now: now, bundle: bundle, locale: fr))
        XCTAssertEqual(BackupModel.subtitle(status(), now: now, bundle: bundle, locale: fr), "Désactivée")
        let on = try XCTUnwrap(BackupModel.subtitle(five, now: now, bundle: bundle, locale: fr))
        XCTAssertTrue(on.hasPrefix("Activée · "), on)
    }

    /// The French questions keep a narrow no-break space before « ? », and
    /// the texts before « : » a no-break space.
    func testFrenchTypography() throws {
        let path = try XCTUnwrap(Bundle.main.path(forResource: "Localizable", ofType: "strings", inDirectory: nil,
                                                  forLocalization: "fr"))
        let strings = try XCTUnwrap(NSDictionary(contentsOfFile: path) as? [String: String])
        XCTAssertEqual(strings["Erase your backup from the network?"], "Effacer ta sauvegarde du réseau\u{202F}?")
        XCTAssertEqual(strings["Go on without your backup?"], "Continuer sans ta sauvegarde\u{202F}?")
        let colon = try XCTUnwrap(strings["Never backed up: messages, photos, invitations."])
        XCTAssertEqual(colon, "Jamais sauvegardés\u{00A0}: les messages, les photos, les invitations.")
    }
}
