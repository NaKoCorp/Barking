import Security
import XCTest
@testable import Barking
@testable import BarkingKit

/// The root's protection (security review M4): the retry after an unlock,
/// the key's provisioning, the unlock and the reseal, on a fake key store
/// and a fake device.
final class RootProtectionTests: XCTestCase {
    /// The keychain items in memory (the key and the legacy key): what is
    /// stored, and how each call went.
    final class FakeRootKeys: RootKeyStoring, @unchecked Sendable {
        private let lock = NSLock()
        private var _stored: Data?
        private var _legacy: Data?
        private var _reads = 0
        private var _legacyReads = 0
        private var _creates = 0
        var canProtect = true
        /// Thrown by `read` when set (a cancelled Face ID).
        var readError: Error?
        /// `read` waits this long, as the prompt would.
        var readDelay: TimeInterval = 0

        init(stored: Data? = nil, legacy: Data? = nil) {
            _stored = stored
            _legacy = legacy
        }

        var stored: Data? { lock.withLock { _stored } }
        var legacy: Data? { lock.withLock { _legacy } }
        var reads: Int { lock.withLock { _reads } }
        var legacyReads: Int { lock.withLock { _legacyReads } }
        var creates: Int { lock.withLock { _creates } }

        func create() throws -> Data {
            guard canProtect else { throw RootKey.Failure(status: errSecNotAvailable) }
            let key = Data((0..<32).map { _ in UInt8.random(in: 0...255) })
            lock.withLock {
                _creates += 1
                _stored = key
            }
            return key
        }
        func exists() throws -> Bool { stored != nil }
        func read(reason: String) throws -> Data? {
            lock.withLock { _reads += 1 }
            if readDelay > 0 { Thread.sleep(forTimeInterval: readDelay) }
            if let readError { throw readError }
            return stored
        }
        func delete() throws { lock.withLock { _stored = nil } }
        func legacyExists() throws -> Bool { legacy != nil }
        func readLegacy(reason: String) throws -> Data? {
            lock.withLock { _legacyReads += 1 }
            if let readError { throw readError }
            return legacy
        }
        func deleteLegacy() throws { lock.withLock { _legacy = nil } }
    }

    private func core(_ d: FakeDevice) -> CoreService { CoreService(device: d, runner: DirectRunner()) }

    // MARK: Retry

    /// Counts the attempts of an operation that fails with the given errors first.
    private actor Attempts {
        private var errors: [Error]
        private(set) var count = 0
        private(set) var unlocks = 0
        init(failing errors: [Error]) { self.errors = errors }
        func run() throws -> Int {
            count += 1
            if !errors.isEmpty { throw errors.removeFirst() }
            return count
        }
        func unlock(_ ok: Bool) -> Bool {
            unlocks += 1
            return ok
        }
    }

    func testRetryRunsOnceWhenNotLocked() async throws {
        let a = Attempts(failing: [])
        let value = try await RootRetry.run(unlock: { await a.unlock(true) }) { try await a.run() }
        XCTAssertEqual(value, 1)
        let unlocks = await a.unlocks
        XCTAssertEqual(unlocks, 0)
    }

    func testRetryUnlocksThenRunsAgainOnce() async throws {
        let a = Attempts(failing: [BarkingError.RootLocked])
        let value = try await RootRetry.run(unlock: { await a.unlock(true) }) { try await a.run() }
        XCTAssertEqual(value, 2)
        let unlocks = await a.unlocks
        XCTAssertEqual(unlocks, 1)
    }

    /// A refused unlock (cancelled) keeps `RootLocked` and runs nothing more.
    func testRetryRefusedUnlockKeepsRootLocked() async {
        let a = Attempts(failing: [BarkingError.RootLocked])
        do {
            _ = try await RootRetry.run(unlock: { await a.unlock(false) }) { try await a.run() }
            XCTFail("expected RootLocked")
        } catch BarkingError.RootLocked {
        } catch {
            XCTFail("unexpected \(error)")
        }
        let count = await a.count
        XCTAssertEqual(count, 1)
    }

    /// Locked again after the unlock: thrown, never a loop of prompts.
    func testRetryRunsAgainOnlyOnce() async {
        let a = Attempts(failing: [BarkingError.RootLocked, BarkingError.RootLocked])
        do {
            _ = try await RootRetry.run(unlock: { await a.unlock(true) }) { try await a.run() }
            XCTFail("expected RootLocked")
        } catch BarkingError.RootLocked {
        } catch {
            XCTFail("unexpected \(error)")
        }
        let (count, unlocks) = (await a.count, await a.unlocks)
        XCTAssertEqual(count, 2)
        XCTAssertEqual(unlocks, 1)
    }

    /// Any other error goes through without asking for Face ID.
    func testRetryLeavesOtherErrors() async {
        let a = Attempts(failing: [BarkingError.NotAdmin])
        do {
            _ = try await RootRetry.run(unlock: { await a.unlock(true) }) { try await a.run() }
            XCTFail("expected NotAdmin")
        } catch BarkingError.NotAdmin {
        } catch {
            XCTFail("unexpected \(error)")
        }
        let unlocks = await a.unlocks
        XCTAssertEqual(unlocks, 0)
    }

    /// Through `CoreService`: an operation that needs the root asks the
    /// app's unlocker once, then succeeds; without an unlocker (the
    /// extension) the error comes through as it was.
    func testCoreServiceRetriesAfterUnlock() async throws {
        let d = FakeDevice()
        d.backupError = BarkingError.RootLocked
        let c = core(d)
        do {
            _ = try await c.enableBackup()
            XCTFail("expected RootLocked without an unlocker")
        } catch BarkingError.RootLocked {}
        let calls = Attempts(failing: [])
        await c.setRootUnlocker {
            d.backupError = nil
            return await calls.unlock(true)
        }
        let status = try await c.enableBackup()
        XCTAssertTrue(status.enabled)
        let unlocks = await calls.unlocks
        XCTAssertEqual(unlocks, 1)
        XCTAssertEqual(d.enableDeadlines.count, 3)
    }

    // MARK: Provisioning

    /// No key yet and a passcode: the key is stored, then the seed sealed to it.
    func testProvisionCreatesKeyAndProtects() async throws {
        let d = FakeDevice()
        let keys = FakeRootKeys()
        let state = await RootGuard(keys: keys).provision(core(d))
        XCTAssertEqual(state, .unlocked)
        XCTAssertEqual(keys.creates, 1)
        XCTAssertNotNil(keys.stored)
        XCTAssertEqual(d.rootKey, keys.stored)
        XCTAssertEqual(d.rootCalls, ["protect"])
    }

    /// A linked device is protected too: a seed it receives later is sealed.
    func testProvisionProtectsLinkedDevice() async {
        let d = FakeDevice()
        d.root = RootState.none
        let keys = FakeRootKeys()
        let state = await RootGuard(keys: keys).provision(core(d))
        XCTAssertEqual(state, RootState.none)
        XCTAssertEqual(d.rootCalls, ["protect"])
        XCTAssertNotNil(d.rootKey)
    }

    /// Already protected: nothing is created again (the stored key stays).
    func testProvisionSkipsWhenProtected() async {
        let d = FakeDevice()
        let old = Data(repeating: 7, count: 32)
        d.rootKey = old
        d.root = .locked
        let keys = FakeRootKeys(stored: old)
        let state = await RootGuard(keys: keys).provision(core(d))
        XCTAssertEqual(state, .locked)
        XCTAssertEqual(keys.creates, 0)
        XCTAssertEqual(keys.stored, old)
        XCTAssertEqual(d.rootCalls, [])
    }

    /// No passcode on the phone: unprotected as before, nothing created.
    func testProvisionWithoutPasscodeStaysUnprotected() async {
        let d = FakeDevice()
        let keys = FakeRootKeys()
        keys.canProtect = false
        let state = await RootGuard(keys: keys).provision(core(d))
        XCTAssertEqual(state, .unprotected)
        XCTAssertEqual(keys.creates, 0)
        XCTAssertEqual(d.rootCalls, [])
    }

    /// The core refused to seal: the key it never used is deleted, and the
    /// next launch starts again.
    func testProvisionFailureDeletesKey() async {
        let d = FakeDevice()
        d.protectRootError = BarkingError.Storage(detail: "busy")
        let keys = FakeRootKeys()
        let state = await RootGuard(keys: keys).provision(core(d))
        XCTAssertEqual(state, .unprotected)
        XCTAssertNil(keys.stored)
    }

    // MARK: Unlock

    func testUnlockOpensLockedRoot() async {
        let d = FakeDevice()
        let key = Data(repeating: 1, count: 32)
        d.rootKey = key
        d.root = .locked
        let outcome = await RootGuard(keys: FakeRootKeys(stored: key)).unlock(core(d), reason: "r")
        XCTAssertEqual(outcome, .unlocked)
        XCTAssertEqual(d.root, .unlocked)
    }

    /// Not locked: no prompt at all.
    func testUnlockNotNeededAsksNothing() async {
        let d = FakeDevice()
        let keys = FakeRootKeys()
        let outcome = await RootGuard(keys: keys).unlock(core(d), reason: "r")
        XCTAssertEqual(outcome, .notNeeded)
        XCTAssertEqual(keys.reads, 0)
    }

    func testUnlockCancelledStaysLocked() async {
        let d = FakeDevice()
        d.rootKey = Data(repeating: 1, count: 32)
        d.root = .locked
        let keys = FakeRootKeys(stored: d.rootKey)
        keys.readError = RootKey.Cancelled()
        let outcome = await RootGuard(keys: keys).unlock(core(d), reason: "r")
        XCTAssertEqual(outcome, .cancelled)
        XCTAssertEqual(d.root, .locked)
    }

    /// The item is gone (passcode removed), or holds a key that no longer
    /// opens the seed: only the phrase can help.
    func testUnlockKeyMissingOrWrong() async {
        let d = FakeDevice()
        d.rootKey = Data(repeating: 1, count: 32)
        d.root = .locked
        let gone = await RootGuard(keys: FakeRootKeys()).unlock(core(d), reason: "r")
        XCTAssertEqual(gone, .keyMissing)
        let wrong = await RootGuard(keys: FakeRootKeys(stored: Data(repeating: 2, count: 32)))
            .unlock(core(d), reason: "r")
        XCTAssertEqual(wrong, .keyMissing)
        let missing = await RootGuard(keys: FakeRootKeys()).keyMissing(core(d))
        XCTAssertTrue(missing)
    }

    /// Another `Internal` (not the wrong key) never says the key is gone:
    /// a good key is not offered for a reseal.
    func testUnlockOtherInternalErrorIsAFailure() async {
        let d = FakeDevice()
        let key = Data(repeating: 1, count: 32)
        d.rootKey = key
        d.root = .locked
        d.unlockRootError = BarkingError.Internal(detail: "something else")
        let outcome = await RootGuard(keys: FakeRootKeys(stored: key)).unlock(core(d), reason: "r")
        XCTAssertEqual(outcome, .failed)
    }

    /// Face ID for the identity cancelled while turning the backup on: no
    /// failure banner, as with a refused owner check.
    @MainActor
    func testBackupCancelledUnlockShowsNothing() async {
        let d = FakeDevice()
        d.backupError = BarkingError.RootLocked
        let model = BackupModel(core: core(d), owner: { true })
        await model.load()
        await model.enable()
        XCTAssertFalse(model.failed)
        XCTAssertEqual(model.phase, .off)
    }

    /// Two operations find the root locked together: one prompt.
    func testConcurrentUnlocksShareOnePrompt() async {
        let d = FakeDevice()
        let key = Data(repeating: 1, count: 32)
        d.rootKey = key
        d.root = .locked
        let keys = FakeRootKeys(stored: key)
        keys.readDelay = 0.2
        let guardian = RootGuard(keys: keys)
        let c = core(d)
        async let a = guardian.unlock(c, reason: "r")
        async let b = guardian.unlock(c, reason: "r")
        let (x, y) = await (a, b)
        XCTAssertEqual(x, .unlocked)
        XCTAssertEqual(y, .unlocked)
        XCTAssertEqual(keys.reads, 1)
    }

    // MARK: Migration to the hybrid seal (spec PQ §4)

    /// A device protected before the update: the legacy key opens the seed,
    /// the core asks for a new key, the seed moves to it, then the legacy
    /// key is deleted.
    func testMigrationCreatesNewKeyAndDeletesOldOne() async {
        let d = FakeDevice()
        let old = Data(repeating: 1, count: 32)
        d.rootKey = old
        d.rootLegacy = true
        d.root = .locked
        let keys = FakeRootKeys(legacy: old)
        let outcome = await RootGuard(keys: keys).unlock(core(d), reason: "r")
        XCTAssertEqual(outcome, .unlocked)
        XCTAssertEqual(d.rootCalls, ["unlock", "migrate"])
        XCTAssertEqual(keys.creates, 1)
        XCTAssertNotNil(keys.stored)
        XCTAssertNotEqual(keys.stored, old)
        XCTAssertEqual(d.rootKey, keys.stored)
        XCTAssertFalse(d.rootLegacy)
        XCTAssertNil(keys.legacy)
        XCTAssertEqual(d.root, .unlocked)
        // The next unlock reads the new key only.
        d.root = .locked
        let again = await RootGuard(keys: keys).unlock(core(d), reason: "r")
        XCTAssertEqual(again, .unlocked)
        XCTAssertEqual(keys.legacyReads, 1)
        XCTAssertEqual(keys.reads, 1)
    }

    /// The migration fails: the legacy key stays (it still opens the seed)
    /// and the next unlock finishes it.
    func testMigrationCutShortKeepsOldKey() async {
        let d = FakeDevice()
        let old = Data(repeating: 1, count: 32)
        d.rootKey = old
        d.rootLegacy = true
        d.root = .locked
        d.migrateRootError = BarkingError.Storage(detail: "busy")
        let keys = FakeRootKeys(legacy: old)
        let failed = await RootGuard(keys: keys).unlock(core(d), reason: "r")
        XCTAssertEqual(failed, .failed)
        XCTAssertEqual(keys.legacy, old)
        XCTAssertEqual(d.rootKey, old)
        XCTAssertEqual(d.root, .locked)
        let missing = await RootGuard(keys: keys).keyMissing(core(d))
        XCTAssertFalse(missing)
        d.migrateRootError = nil
        let outcome = await RootGuard(keys: keys).unlock(core(d), reason: "r")
        XCTAssertEqual(outcome, .unlocked)
        XCTAssertEqual(keys.creates, 2)
        XCTAssertEqual(d.rootKey, keys.stored)
        XCTAssertNil(keys.legacy)
    }

    /// Cut short after the move, before the legacy key was deleted: the
    /// legacy key opens nothing, the new one does; the legacy key goes.
    func testLegacyKeyLeftAfterMigrationIsDeleted() async {
        let d = FakeDevice()
        let new = Data(repeating: 2, count: 32)
        d.rootKey = new
        d.root = .locked
        let keys = FakeRootKeys(stored: new, legacy: Data(repeating: 1, count: 32))
        let outcome = await RootGuard(keys: keys).unlock(core(d), reason: "r")
        XCTAssertEqual(outcome, .unlocked)
        XCTAssertNil(keys.legacy)
        XCTAssertEqual(keys.stored, new)
        XCTAssertEqual(keys.creates, 0)
    }

    /// A legacy key that seals nothing (a linked device, not counted as
    /// protected): a new key protects it and the legacy one goes.
    func testProvisionReplacesLegacyKey() async {
        let d = FakeDevice()
        d.root = RootState.none
        let keys = FakeRootKeys(legacy: Data(repeating: 1, count: 32))
        await RootGuard(keys: keys).provision(core(d))
        XCTAssertEqual(d.rootCalls, ["protect"])
        XCTAssertEqual(d.rootKey, keys.stored)
        XCTAssertNil(keys.legacy)
    }

    // MARK: Reseal

    func testResealWithPhrase() async throws {
        let d = FakeDevice()
        d.rootKey = Data(repeating: 1, count: 32)
        d.root = .locked
        let keys = FakeRootKeys()
        let state = try await RootGuard(keys: keys).reseal(core(d), phrase: d.rootPhrase)
        XCTAssertEqual(state, .unlocked)
        XCTAssertEqual(d.rootKey, keys.stored)
    }

    /// Another identity's phrase: refused, and the new key is not kept.
    func testResealWrongPhraseDeletesNewKey() async {
        let d = FakeDevice()
        d.root = .locked
        let keys = FakeRootKeys()
        do {
            try await RootGuard(keys: keys).reseal(core(d), phrase: "wrong")
            XCTFail("expected InvalidInput")
        } catch BarkingError.InvalidInput {
        } catch {
            XCTFail("unexpected \(error)")
        }
        XCTAssertNil(keys.stored)
        XCTAssertEqual(d.root, .locked)
    }

    // MARK: Controller

    /// Coming back: provisioned, then opened once; a cancel does not ask
    /// again on the next activation (the prompt itself toggles the scene),
    /// only after the app was left.
    @MainActor
    func testControllerPromptsOncePerReturn() async {
        let d = FakeDevice()
        let key = Data(repeating: 1, count: 32)
        d.rootKey = key
        d.root = .locked
        let keys = FakeRootKeys(stored: key)
        keys.readError = RootKey.Cancelled()
        let root = RootController(keys: keys)
        root.mayPrompt = { true }
        let c = core(d)
        await root.activated(c)
        await root.activated(c)
        XCTAssertEqual(keys.reads, 1)
        XCTAssertEqual(root.status, .locked)
        await root.backgrounded(c)
        keys.readError = nil
        await root.activated(c)
        XCTAssertEqual(keys.reads, 2)
        XCTAssertEqual(root.status, .unlocked)
        XCTAssertEqual(d.rootCalls.filter { $0 == "lock" }.count, 1)
    }

    /// Not in front: nothing is asked, even on demand.
    @MainActor
    func testControllerNeverPromptsInBackground() async {
        let d = FakeDevice()
        d.rootKey = Data(repeating: 1, count: 32)
        d.root = .locked
        let keys = FakeRootKeys(stored: d.rootKey)
        let root = RootController(keys: keys)
        root.mayPrompt = { false }
        let ok = await root.unlockOnDemand(core(d))
        XCTAssertFalse(ok)
        await root.activated(core(d))
        XCTAssertEqual(keys.reads, 0)
    }

    @MainActor
    func testControllerShowsMissingKeyAndReseals() async {
        let d = FakeDevice()
        d.rootKey = Data(repeating: 1, count: 32)
        d.root = .locked
        let keys = FakeRootKeys()
        let root = RootController(keys: keys)
        root.mayPrompt = { true }
        let c = core(d)
        await root.activated(c)
        XCTAssertEqual(root.status, .keyMissing)
        let wrong = await root.reseal(c, phrase: "wrong")
        XCTAssertEqual(wrong, .wrongPhrase)
        let done = await root.reseal(c, phrase: d.rootPhrase)
        XCTAssertEqual(done, .done)
        XCTAssertEqual(root.status, .unlocked)
    }

    // MARK: Keychain statuses

    func testKeychainStatusMapping() throws {
        XCTAssertTrue(try RootKeyStore.exists(status: errSecSuccess))
        XCTAssertTrue(try RootKeyStore.exists(status: errSecInteractionNotAllowed))
        XCTAssertFalse(try RootKeyStore.exists(status: errSecItemNotFound))
        XCTAssertNil(try RootKeyStore.read(status: errSecItemNotFound, item: nil))
        XCTAssertThrowsError(try RootKeyStore.read(status: errSecUserCanceled, item: nil)) {
            XCTAssertTrue($0 is RootKey.Cancelled)
        }
        XCTAssertThrowsError(try RootKeyStore.read(status: errSecAuthFailed, item: nil)) {
            XCTAssertTrue($0 is RootKey.Cancelled)
        }
        let key = Data(repeating: 3, count: 32)
        XCTAssertEqual(try RootKeyStore.read(status: errSecSuccess, item: key as CFData), key)
    }

    /// The unit tests' host never touches the real item.
    func testLiveKeyIsOffInTests() {
        XCTAssertFalse(RootKeyStore.live.canProtect)
    }

    /// Security settings, rescue key line: each state says where it stands.
    @MainActor
    func testRootLines() {
        XCTAssertNil(SecuritySettingsView.rootLine(.unknown, canProtect: true))
        XCTAssertEqual(SecuritySettingsView.rootLine(.unlocked, canProtect: true), "Protected by Face ID")
        XCTAssertEqual(SecuritySettingsView.rootLine(.unprotected, canProtect: false),
                       "Not protected: no passcode on the iPhone")
        XCTAssertEqual(SecuritySettingsView.rootLine(.keyMissing, canProtect: true), "Locked: its key is gone")
    }
}
