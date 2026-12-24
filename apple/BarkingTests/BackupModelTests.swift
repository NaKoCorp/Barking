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

    /// R48: `erase_backup` returned 0 nodes. The backup is off here, the
    /// screen says it stays on the network, and no failure banner shows.
    func testEraseReachingZeroNodesSaysItStaysOnTheNetwork() async {
        let d = FakeDevice()
        d.backup = status(enabled: true, written: 1_794_990_000, nodes: 5)
        d.eraseNodes = 0
        let m = model(d, OwnerStub(allow: true))
        await m.load()
        await m.requestErase()
        await m.confirmErase()
        XCTAssertEqual(m.phase, .off)
        XCTAssertTrue(m.eraseUndelivered)
        XCTAssertFalse(m.failed)
    }

    /// R48: `erase_backup` threw `Network` after turning the backup off:
    /// the same state, not the failure banner.
    func testEraseThrowingNetworkSaysItStaysOnTheNetwork() async {
        let d = FakeDevice()
        d.backup = status(enabled: true, written: 1_794_990_000, nodes: 5)
        d.backupError = BarkingError.Network(detail: "no node took the deletion")
        let m = model(d, OwnerStub(allow: true))
        await m.load()
        await m.requestErase()
        await m.confirmErase()
        XCTAssertEqual(m.phase, .off)
        XCTAssertTrue(m.eraseUndelivered)
        XCTAssertFalse(m.failed)
    }

    /// R48: "Retry erasing" asks the owner (refused: nothing sent), then
    /// sends a new deletion with no second confirmation; reaching nodes
    /// clears the state.
    func testRetryErasingAsksOwnerThenErasesAgain() async {
        let d = FakeDevice()
        d.backup = status(enabled: true, written: 1_794_990_000, nodes: 5)
        d.eraseNodes = 0
        let owner = OwnerStub(allow: true)
        let m = model(d, owner)
        await m.load()
        await m.requestErase()
        await m.confirmErase()
        XCTAssertTrue(m.eraseUndelivered)
        XCTAssertEqual(d.eraseDeadlines.count, 1)

        owner.allow = false
        await m.retryErase()
        XCTAssertEqual(d.eraseDeadlines.count, 1, "refused: no new deletion")
        XCTAssertTrue(m.eraseUndelivered)

        owner.allow = true
        d.eraseNodes = 5
        await m.retryErase()
        XCTAssertEqual(d.eraseDeadlines, [Budget.appSyncMs, Budget.appSyncMs])
        XCTAssertFalse(m.confirmingErase, "no second confirmation")
        XCTAssertFalse(m.eraseUndelivered)
        XCTAssertNil(m.pendingErase)
        XCTAssertFalse(m.failed)

        // Nothing left to retry: the action does nothing.
        await m.retryErase()
        XCTAssertEqual(d.eraseDeadlines.count, 2)
    }

    /// R57: an erase that reached 3 of the last write's 5 nodes is not
    /// done: "Erased on 3 of 5 nodes" with "Retry erasing", kept by the core
    /// (a reload still shows it); the retry adds the nodes it reaches.
    func testPartialEraseSaysHowManyNodesAndRetries() async throws {
        let d = FakeDevice()
        d.backup = status(enabled: true, written: 1_794_990_000, nodes: 5)
        d.eraseNodes = 3
        let m = model(d, OwnerStub(allow: true))
        await m.load()
        await m.requestErase()
        await m.confirmErase()
        XCTAssertEqual(m.phase, .off)
        XCTAssertFalse(m.eraseUndelivered)
        XCTAssertEqual(m.erasePartial, EraseSummary(reached: 3, expected: 5, done: false))
        XCTAssertFalse(m.failed)
        // Another launch: the core still tells.
        let again = model(d, OwnerStub(allow: true))
        await again.load()
        XCTAssertEqual(again.erasePartial?.reached, 3)
        let bundle = try french()
        let partial = EraseSummary(reached: 3, expected: 5, done: false)
        XCTAssertEqual(BackupModel.erasePartialLine(partial, bundle: bundle, locale: fr), "Effacée sur 3 nœuds sur 5")
        XCTAssertEqual(BackupModel.erasePartialLine(EraseSummary(reached: 1, expected: 5, done: false),
                                                    bundle: bundle, locale: fr), "Effacée sur 1 nœud sur 5")
        XCTAssertEqual(BackupModel.erasePartialLine(partial, locale: Locale(identifier: "en_US")),
                       "Erased on 3 of 5 nodes")
        d.eraseNodes = 2
        await m.retryErase()
        XCTAssertNil(m.pendingErase, "the 2 left took it: done")
        XCTAssertEqual(d.eraseDeadlines.count, 2)
    }

    /// R49: too large to write. The row says so in the warn tint, never
    /// "no node reachable", and the screen gets its own state.
    func testTooLargeNeverClaimsNoNodeReachable() async throws {
        let bundle = try french()
        let d = FakeDevice()
        d.backup = status(enabled: true, error: .tooLarge)
        let m = model(d, OwnerStub(allow: true))
        await m.load()
        XCTAssertEqual(m.phase, .on(.tooLarge))
        XCTAssertEqual(BackupModel.subtitle(d.backup, now: now, bundle: bundle, locale: fr), "Trop volumineuse")
        XCTAssertTrue(BackupModel.subtitleWarns(d.backup))
        let written = status(enabled: true, written: 1_794_990_000, nodes: 5, error: .tooLarge)
        XCTAssertEqual(BackupModel.subtitle(written, now: now, bundle: bundle, locale: fr), "Trop volumineuse")
        XCTAssertFalse(BackupModel.subtitleWarns(status(enabled: true, error: .unreachable)))
        let path = try XCTUnwrap(Bundle.main.path(forResource: "Localizable", ofType: "strings", inDirectory: nil,
                                                  forLocalization: "fr"))
        let strings = try XCTUnwrap(NSDictionary(contentsOfFile: path) as? [String: String])
        XCTAssertEqual(strings["Your contact list is over 1 MB and can’t be backed up."],
                       "Ta liste de contacts dépasse 1 Mo et ne peut pas être sauvegardée.")
        XCTAssertEqual(strings["Retry erasing"], "Réessayer l’effacement")
        XCTAssertEqual(strings["Turned off. No node could be reached, so your backup stays on the network until it expires, 90 days after the last write."],
                       "Désactivée. Aucun nœud n’a pu être joint\u{00A0}: ta sauvegarde reste sur le réseau jusqu’à son expiration, 90 jours après la dernière écriture.")
    }

    /// A status read that fails before any is known: the screen offers a retry.
    func testFailedFirstReadOffersRetry() async {
        let d = FakeDevice()
        d.backupStatusError = BarkingError.Network(detail: "locked")
        let m = model(d, OwnerStub(allow: true))
        await m.load()
        XCTAssertEqual(m.phase, .loading)
        XCTAssertTrue(m.loadFailed)
        d.backupStatusError = nil
        await m.load()
        XCTAssertEqual(m.phase, .off)
        XCTAssertFalse(m.loadFailed)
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

        d.restoreAnswers = [.unreachable(answered: false)]
        await m.retryRestore { _ in true }
        XCTAssertEqual(m.restoreOutcome, .unreachable)
        XCTAssertEqual(m.phase, .restorePending)

        d.restoreError = BarkingError.BackupUnreadable
        await m.retryRestore { _ in true }
        XCTAssertEqual(m.restoreOutcome, .unreadable)
        XCTAssertEqual(m.phase, .restorePending)

        d.restoreError = nil
        d.restoreAnswers = [.found(contacts: 3)]
        await m.retryRestore { _ in true }
        XCTAssertEqual(m.restoreOutcome, .found(3))
        XCTAssertEqual(m.phase, .on(.notYet), "found: the backup is on again")
        XCTAssertEqual(d.restoreDeadlines.count, 3)
        XCTAssertEqual(d.abandonCalls, 0)
    }

    /// "Retry restore" skips the delay between two rescues.
    func testRetryRestoreIsManual() async {
        let d = FakeDevice()
        d.backup = status(pending: true)
        d.restoreAnswers = [.unreachable(answered: false)]
        let core = CoreService(device: d, runner: DirectRunner(), isForeground: { true })
        let m = BackupModel(core: core, owner: { true })
        await m.load()
        await m.retryRestore { _ in true }
        XCTAssertEqual(d.rescues.map(\.manual), [true])
    }

    func testRetryRestoreSaysItLooksForOtherRelays() async throws {
        let d = FakeDevice()
        d.backup = status(pending: true)
        d.restoreAnswers = [.unreachable(answered: false)]
        d.rescueDelay = 1
        let m = BackupModel(core: CoreService(device: d, runner: DirectRunner(), isForeground: { true }), owner: { true })
        await m.load()
        let retry = Task { await m.retryRestore { _ in true } }
        var said = false
        for _ in 0..<300 where !said {
            said = m.rescuing
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(said)
        await retry.value
        XCTAssertFalse(m.rescuing)
        XCTAssertEqual(m.restoreOutcome, .unreachable)
    }

    /// Reading the backup needs the identity open, and the core does not ask
    /// for it (`NotAdmin`): "Retry restore" opens it first. Refused, nothing
    /// is read and the screen keeps its buttons.
    func testRetryRestoreOpensTheIdentityFirst() async {
        let d = FakeDevice()
        d.backup = status(pending: true)
        let key = Data(repeating: 1, count: 32)
        d.rootKey = key
        d.root = .locked
        d.restoreError = BarkingError.NotAdmin
        d.restoreAnswers = [.found(contacts: 3)]
        let keys = RootProtectionTests.FakeRootKeys(stored: key)
        keys.readError = RootKey.Cancelled()
        let root = RootController(keys: keys)
        root.mayPrompt = { true }
        let open: (CoreService) async -> Bool = { core in
            let isOpen = await root.unlockOnDemand(core)
            if isOpen { d.restoreError = nil }
            return isOpen
        }
        let m = model(d, OwnerStub(allow: true))
        await m.load()

        await m.retryRestore(open: open)
        XCTAssertEqual(keys.reads, 1)
        XCTAssertEqual(d.restoreDeadlines, [], "nothing is read with the identity closed")
        XCTAssertNil(m.restoreOutcome)
        XCTAssertFalse(m.failed)
        XCTAssertFalse(m.busy)
        XCTAssertEqual(m.phase, .restorePending)

        keys.readError = nil
        await m.retryRestore(open: open)
        XCTAssertEqual(keys.reads, 2)
        XCTAssertEqual(m.restoreOutcome, .found(3))
        XCTAssertEqual(m.phase, .on(.notYet))
    }

    /// "Try again" after a failed write: a sync writes the backup only with
    /// the identity open, and does not ask for it. Refused, nothing is sent.
    func testRetryWriteOpensTheIdentityFirst() async {
        let d = FakeDevice()
        d.backup = status(enabled: true, error: .unreachable)
        let key = Data(repeating: 1, count: 32)
        d.rootKey = key
        d.root = .locked
        let keys = RootProtectionTests.FakeRootKeys(stored: key)
        keys.readError = RootKey.Cancelled()
        let root = RootController(keys: keys)
        root.mayPrompt = { true }
        let m = model(d, OwnerStub(allow: true))
        await m.load()
        let syncs = d.syncCalls

        await m.retryWrite { await root.unlockOnDemand($0) }
        XCTAssertEqual(keys.reads, 1)
        XCTAssertEqual(d.syncCalls, syncs, "nothing can be written with the identity closed")
        XCTAssertFalse(m.failed)
        XCTAssertFalse(m.busy)
        XCTAssertEqual(m.phase, .on(.notYet))

        keys.readError = nil
        await m.retryWrite { await root.unlockOnDemand($0) }
        XCTAssertEqual(keys.reads, 2)
        XCTAssertEqual(d.root, .unlocked)
        XCTAssertEqual(d.syncCalls, syncs + 1)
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
        await m.retryWrite { _ in true }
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

    /// M9: right after turning it on or a restore, before any write was
    /// tried, the row says "not backed up yet" alone; "no node reachable"
    /// only once a write found none.
    func testNotBackedUpYetSaysNoNodeOnlyAfterAnUnreachableWrite() throws {
        let bundle = try french()
        XCTAssertEqual(BackupModel.subtitle(status(enabled: true), now: now, bundle: bundle, locale: fr),
                       "Pas encore sauvegardée")
        XCTAssertEqual(BackupModel.subtitle(status(enabled: true, error: .unreachable), now: now,
                                            bundle: bundle, locale: fr),
                       "Pas encore sauvegardée · aucun nœud joignable")
        XCTAssertEqual(BackupModel.notYetLine(status(enabled: true), bundle: bundle, locale: fr),
                       "Pas encore sauvegardée")
        XCTAssertEqual(BackupModel.notYetLine(status(enabled: true, error: .unreachable), bundle: bundle, locale: fr),
                       "Pas encore sauvegardée · aucun nœud joignable")
    }

    /// The French questions keep a narrow no-break space before « ? », and
    /// the texts before « : » a no-break space.
    func testFrenchTypography() throws {
        let path = try XCTUnwrap(Bundle.main.path(forResource: "Localizable", ofType: "strings", inDirectory: nil,
                                                  forLocalization: "fr"))
        let strings = try XCTUnwrap(NSDictionary(contentsOfFile: path) as? [String: String])
        XCTAssertEqual(strings["Erase your backup from the network?"], "Effacer ta sauvegarde du réseau\u{202F}?")
        XCTAssertEqual(strings["Go on without your backup?"], "Continuer sans ta sauvegarde\u{202F}?")
        XCTAssertEqual(strings["Nothing is erased from the nodes: they may keep the old encrypted copy up to 90 days."],
                       "Rien n’est effacé des nœuds\u{00A0}: ils peuvent garder l’ancienne copie chiffrée jusqu’à 90 jours.")
        let colon = try XCTUnwrap(strings["Never backed up: messages, photos, invitations."])
        XCTAssertEqual(colon, "Jamais sauvegardés\u{00A0}: les messages, les photos, les invitations.")
    }
}
