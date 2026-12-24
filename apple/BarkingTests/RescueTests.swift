import UIKit
import XCTest
@testable import Barking
@testable import BarkingKit

/// The rescue entry after a sync or a restore that reached no relay.
final class RescueTests: XCTestCase {
    /// Whether the app is in front, as a test decides.
    private final class Front: @unchecked Sendable {
        private let lock = NSLock()
        private var _on: Bool
        var on: Bool { get { lock.withLock { _on } } set { lock.withLock { _on = newValue } } }
        init(_ on: Bool = true) { _on = on }
    }

    private static func summary(up: Bool, error: String? = nil) -> SyncSummary {
        SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: up, error: error)
    }

    /// A device whose syncs reach nobody, until a rescue if `reached`.
    private func silentDevice(rescue result: RescueResult, reached: Bool = false) -> FakeDevice {
        let d = FakeDevice()
        d.summary = Self.summary(up: false)
        d.rescueResult = result
        if reached { d.onRescue = { [unowned d] in d.summary = Self.summary(up: true) } }
        return d
    }

    private func service(_ d: FakeDevice, _ front: Front = Front(), network: FakeNetwork? = nil) -> CoreService {
        CoreService(device: d, runner: DirectRunner(), network: network, isForeground: { front.on })
    }

    private func eventually(_ condition: () async -> Bool) async -> Bool {
        for _ in 0..<300 {
            if await condition() { return true }
            try? await Task.sleep(for: .milliseconds(10))
        }
        return false
    }

    func testAReachedSyncNeverStartsARescue() async {
        let d = FakeDevice()
        let core = service(d)
        for reason in [SyncReason.launch, .foreground, .afterSend, .timer, .pull] { _ = await core.sync(reason: reason) }
        XCTAssertEqual(d.syncCalls, 5)
        XCTAssertEqual(d.rescues.count, 0)
    }

    func testUnreachableSyncRescuesThenSyncsOnce() async {
        let d = silentDevice(rescue: .reached(relays: 2), reached: true)
        let core = service(d)
        let outcome = await core.sync(reason: .timer)
        XCTAssertTrue(outcome.networkUp)
        XCTAssertEqual(d.syncCalls, 2)
        XCTAssertEqual(d.rescues.map(\.manual), [false])
        XCTAssertEqual(d.rescues.map(\.deadlineMs), [20_000])
        let last = await core.lastSync
        XCTAssertEqual(last?.networkUp, true)
    }

    /// The sync after the rescue reaches nobody either: no second rescue.
    func testTheRetryNeverStartsAnotherRescue() async {
        let d = silentDevice(rescue: .reached(relays: 2))
        let core = service(d)
        let outcome = await core.sync(reason: .timer)
        XCTAssertFalse(outcome.networkUp)
        XCTAssertEqual(d.syncCalls, 2)
        XCTAssertEqual(d.rescues.count, 1)
        let syncing = await core.isSyncing
        XCTAssertFalse(syncing)
    }

    func testNoRetryWhenTheRescueFoundNoRelay() async {
        for result in [RescueResult.reached(relays: 0), .relaysSilent, .siteUnreachable, .offline, .notTested] {
            let d = silentDevice(rescue: result)
            let core = service(d)
            let outcome = await core.sync(reason: .timer)
            XCTAssertFalse(outcome.networkUp)
            XCTAssertEqual(d.syncCalls, 1, "\(result)")
            XCTAssertEqual(d.rescues.count, 1, "\(result)")
            let last = await core.lastRescue
            XCTAssertEqual(last?.result, result)
            let said = await core.lastSync
            XCTAssertEqual(said?.networkUp, false, "\(result)")
        }
    }

    /// Only a sync that ran and found nobody: not the database, a locked
    /// keychain, or a local error in the middle of a sync.
    func testAFailedSyncStartsNoRescue() async {
        let d = silentDevice(rescue: .reached(relays: 2))
        let core = service(d)
        d.syncError = BarkingError.Locked
        _ = await core.sync(reason: .pull)
        d.syncError = nil
        d.summary = Self.summary(up: false, error: "state")
        _ = await core.sync(reason: .pull)
        XCTAssertEqual(d.syncCalls, 2)
        XCTAssertEqual(d.rescues.count, 0)
        let last = await core.lastSync
        XCTAssertEqual(last?.networkUp, false)
    }

    func testARescueThatFailsLeavesTheSyncsOutcome() async {
        let d = silentDevice(rescue: .reached(relays: 2))
        d.rescueError = BarkingError.Locked
        let core = service(d)
        let outcome = await core.sync(reason: .timer)
        XCTAssertFalse(outcome.networkUp)
        XCTAssertEqual(d.syncCalls, 1)
        let (last, rescuing, syncing) = await (core.lastRescue, core.rescuing, core.isSyncing)
        XCTAssertNil(last)
        XCTAssertFalse(rescuing || syncing)
    }

    /// "Sync now" skips the delay between two rescues, also when it joins
    /// the timer's sync; the others do not.
    func testOnlyAPullIsManual() async {
        for reason in [SyncReason.launch, .foreground, .afterSend, .timer, .pull] {
            let d = silentDevice(rescue: .notTested)
            _ = await service(d).sync(reason: reason)
            XCTAssertEqual(d.rescues.map(\.manual), [reason == .pull], "\(reason)")
        }
        let d = silentDevice(rescue: .notTested)
        d.syncDelay = 0.3
        let core = service(d)
        let timer = Task { await core.sync(reason: .timer) }
        _ = await eventually { d.syncCalls == 1 }
        _ = await core.sync(reason: .pull)
        _ = await timer.value
        XCTAssertEqual(d.syncCalls, 1)
        XCTAssertEqual(d.rescues.map(\.manual), [true])
    }

    func testNoRescueInBackgroundOrQuickOrRefresh() async {
        let d = silentDevice(rescue: .reached(relays: 2))
        let core = service(d)
        _ = await core.quickSync()
        _ = await core.refreshSync()
        _ = await core.sync(reason: .background)
        XCTAssertEqual(d.rescues.count, 0, "in front, but not theirs to start")
        let away = service(d, Front(false))
        _ = await away.sync(reason: .pull)
        let unset = CoreService(device: d, runner: DirectRunner())
        _ = await unset.sync(reason: .pull)
        XCTAssertEqual(d.rescues.count, 0, "not in front")
        let last = await away.lastSync
        XCTAssertEqual(last?.networkUp, false)
    }

    func testLeavingTheForegroundSkipsTheRetry() async {
        let d = silentDevice(rescue: .reached(relays: 2))
        let front = Front()
        d.onRescue = { front.on = false }
        let core = service(d, front)
        let outcome = await core.sync(reason: .timer)
        XCTAssertFalse(outcome.networkUp)
        XCTAssertEqual(d.rescues.count, 1)
        XCTAssertEqual(d.syncCalls, 1)
        let syncing = await core.isSyncing
        XCTAssertFalse(syncing)
    }

    /// The app leaves mid-rescue: its last sync runs at once, and is not
    /// taken for the one that follows the rescue.
    func testTheLastSyncDoesNotWaitForTheRescue() async {
        let d = silentDevice(rescue: .reached(relays: 2))
        d.rescueDelay = 0.4
        let core = service(d)
        let round = Task { await core.sync(reason: .timer) }
        _ = await eventually { d.rescues.count == 1 }
        _ = await core.sync(reason: .background)
        XCTAssertEqual(d.syncCalls, 2)
        let rescuing = await core.rescuing
        XCTAssertTrue(rescuing)
        _ = await round.value
        XCTAssertEqual(d.syncCalls, 3)
        XCTAssertEqual(d.rescues.count, 1)
    }

    func testRestoreUnreachableRescuesThenRetriesOnce() async throws {
        let d = silentDevice(rescue: .reached(relays: 1))
        d.restoreAnswers = [.unreachable(answered: false), .found(contacts: 3)]
        let found = try await service(d).restoreContacts(manual: false)
        XCTAssertEqual(found, .found(contacts: 3))
        XCTAssertEqual(d.restoreDeadlines, [Budget.restoreMs, Budget.restoreMs])
        XCTAssertEqual(d.rescues.map(\.manual), [false])

        let still = silentDevice(rescue: .reached(relays: 1))
        still.restoreAnswers = [.unreachable(answered: false)]
        let nobody = try await service(still).restoreContacts(manual: false)
        XCTAssertEqual(nobody, .unreachable(answered: false))
        XCTAssertEqual(still.restoreDeadlines.count, 2)
        XCTAssertEqual(still.rescues.count, 1)
    }

    /// Four relays of the five answered, one failed: the backup could not be
    /// read, but relays work. No rescue, so the site is not asked, even when
    /// the user tries again.
    func testARestoreThatRelaysAnsweredStartsNoRescue() async throws {
        let d = silentDevice(rescue: .reached(relays: 1))
        d.restoreAnswers = [.unreachable(answered: true)]
        let core = service(d)
        for manual in [false, true] {
            let summary = try await core.restoreContacts(manual: manual)
            XCTAssertEqual(summary, .unreachable(answered: true))
        }
        XCTAssertEqual(d.rescues.count, 0)
        XCTAssertEqual(d.restoreDeadlines.count, 2)
    }

    /// "Try again" skips the delay between two rescues; the first read of a
    /// recovery does not.
    func testOnlyARestoreAskedAgainIsManual() async throws {
        for manual in [false, true] {
            let d = silentDevice(rescue: .notTested)
            d.restoreAnswers = [.unreachable(answered: false)]
            _ = try await service(d).restoreContacts(manual: manual)
            XCTAssertEqual(d.rescues.map(\.manual), [manual])
        }
    }

    func testRestoreRescuesInFrontOnlyAndOnlyWhenUnreachable() async throws {
        let d = silentDevice(rescue: .reached(relays: 1))
        d.restoreAnswers = [.unreachable(answered: false)]
        let front = Front(false)
        let core = service(d, front)
        _ = try await core.restoreContacts(manual: false)
        XCTAssertEqual(d.rescues.count, 0)
        front.on = true
        d.onRescue = { front.on = false }
        _ = try await core.restoreContacts(manual: false)
        XCTAssertEqual(d.rescues.count, 1)
        XCTAssertEqual(d.restoreDeadlines.count, 2, "left during the rescue: no second read")

        let none = silentDevice(rescue: .reached(relays: 1))
        none.restoreAnswers = [.noBackup]
        _ = try await service(none).restoreContacts(manual: false)
        XCTAssertEqual(none.rescues.count, 0)
    }

    func testTwoSyncsShareOneRescue() async {
        let d = silentDevice(rescue: .reached(relays: 2), reached: true)
        d.rescueDelay = 0.3
        let core = service(d)
        let first = Task { await core.sync(reason: .timer) }
        _ = await eventually { d.rescues.count == 1 }
        let second = await core.sync(reason: .afterSend)
        let up = await first.value.networkUp
        XCTAssertTrue(up && second.networkUp)
        XCTAssertEqual(d.rescues.count, 1)
        XCTAssertEqual(d.syncCalls, 2)
    }

    /// A restore during a sync's rescue waits for that one.
    func testASyncAndARestoreShareOneRescue() async throws {
        let d = silentDevice(rescue: .reached(relays: 2), reached: true)
        d.rescueDelay = 0.3
        d.restoreAnswers = [.unreachable(answered: false), .noBackup]
        let core = service(d)
        let sync = Task { await core.sync(reason: .timer) }
        _ = await eventually { d.rescues.count == 1 }
        let summary = try await core.restoreContacts(manual: false)
        XCTAssertEqual(summary, .noBackup)
        _ = await sync.value
        XCTAssertEqual(d.rescues.count, 1)
        XCTAssertEqual(d.syncCalls, 2)
    }

    func testAReachedSyncClearsTheLastRescue() async throws {
        let d = silentDevice(rescue: .relaysSilent)
        let core = service(d)
        _ = await core.sync(reason: .timer)
        let tested = await core.lastRescue
        XCTAssertEqual(tested?.result, .relaysSilent)
        // Too soon for another test: the last one still stands, at its date.
        d.rescueResult = .notTested
        _ = await core.sync(reason: .timer)
        XCTAssertEqual(d.rescues.count, 2)
        let kept = await core.lastRescue
        XCTAssertEqual(kept?.result, .relaysSilent)
        XCTAssertEqual(kept?.at, tested?.at)
        d.summary = Self.summary(up: true)
        _ = await core.sync(reason: .timer)
        let cleared = await core.lastRescue
        XCTAssertNil(cleared)
    }

    /// During the rescue the screens go on reading a sync, not "unreachable",
    /// and a message is sent at once.
    func testScreensAndSendsDuringTheRescue() async throws {
        let d = silentDevice(rescue: .reached(relays: 2), reached: true)
        d.rescueDelay = 0.5
        let core = service(d)
        let seen = Seen(await core.changes)
        let sync = Task { await core.sync(reason: .timer) }
        let started = await eventually { await core.rescuing }
        XCTAssertTrue(started)
        let told = await seen.eventually { $0.contains(.network) }
        XCTAssertTrue(told, "the start of the rescue publishes")
        // A receipt's wake meanwhile finds nobody either: not said.
        _ = await core.quickSync()
        let (syncing, last) = await (core.isSyncing, core.lastSync)
        XCTAssertTrue(syncing)
        XCTAssertNil(last)
        try await core.send("hello", to: "C1")
        let rescuing = await core.rescuing
        XCTAssertTrue(rescuing, "the send did not wait for the rescue")
        XCTAssertEqual(d.sent.map(\.text), ["hello"])
        _ = await sync.value
        let (over, after, stillRescuing) = await (core.isSyncing, core.lastSync, core.rescuing)
        XCTAssertFalse(over || stillRescuing)
        XCTAssertEqual(after?.networkUp, true)
    }

    /// A receipt's wake reaches a relay during the rescue: what the rescue
    /// saw is outdated, and "reachable" stays.
    func testAQuickSyncThatReachesARelayMeanwhileWins() async {
        let d = silentDevice(rescue: .relaysSilent)
        d.rescueDelay = 0.3
        let core = service(d)
        let round = Task { await core.sync(reason: .timer) }
        _ = await eventually { d.rescues.count == 1 }
        d.summary = Self.summary(up: true)
        _ = await core.quickSync()
        _ = await round.value
        let (last, rescue, syncing) = await (core.lastSync, core.lastRescue, core.isSyncing)
        XCTAssertEqual(last?.networkUp, true)
        XCTAssertNil(rescue)
        XCTAssertFalse(syncing)
    }

    /// Settings changed during a rescue: their sync is a new one.
    func testSyncAfterSettingsStartsAfterTheRound() async {
        let d = silentDevice(rescue: .reached(relays: 2), reached: true)
        d.rescueDelay = 0.2
        let core = service(d)
        let round = Task { await core.sync(reason: .timer) }
        _ = await eventually { d.rescues.count == 1 }
        _ = await core.syncAfterSettings()
        _ = await round.value
        XCTAssertEqual(d.syncCalls, 3)
        XCTAssertEqual(d.rescues.count, 1)
    }

    /// The emergency wipe closes the service before it erases the keys: a
    /// rescue does not make it wait, nor does anything follow the rescue.
    func testCloseStopsTheRescue() async throws {
        let d = silentDevice(rescue: .reached(relays: 2), reached: true)
        d.holdRescue = true
        d.restoreAnswers = [.unreachable(answered: false)]
        let core = service(d)
        let sync = Task { await core.sync(reason: .timer) }
        let restore = Task { try await core.restoreContacts(manual: true) }
        let started = await eventually { d.rescues.count == 1 && d.restoreDeadlines.count == 1 }
        XCTAssertTrue(started)
        let before = Date()
        await core.close()
        XCTAssertLessThan(Date().timeIntervalSince(before), 1)
        _ = await sync.value
        let summary = try await restore.value
        XCTAssertEqual(summary, .unreachable(answered: false))
        XCTAssertEqual(d.rescues.count, 1)
        XCTAssertEqual(d.syncCalls, 1)
        XCTAssertEqual(d.restoreDeadlines.count, 1)
    }

    /// The app leaves mid-rescue: it ends at once, with no sync after it. A
    /// rescue after the return runs as usual.
    func testLeavingTheForegroundEndsTheRescueOnly() async {
        let d = silentDevice(rescue: .reached(relays: 2), reached: true)
        d.holdRescue = true
        let front = Front()
        let core = service(d, front)
        let round = Task { await core.sync(reason: .timer) }
        let started = await eventually { d.rescues.count == 1 }
        XCTAssertTrue(started)
        let before = Date()
        front.on = false
        await core.leftForeground()
        let outcome = await round.value
        XCTAssertLessThan(Date().timeIntervalSince(before), 1)
        XCTAssertFalse(outcome.networkUp)
        XCTAssertEqual(d.syncCalls, 1)

        front.on = true
        d.holdRescue = false
        let again = await core.sync(reason: .pull)
        XCTAssertTrue(again.networkUp)
        XCTAssertEqual(d.rescues.count, 2)
    }

    /// Left as the rescue is about to begin in the core, which has nothing
    /// to end yet.
    func testARescueAboutToBeginIsEndedToo() async {
        let d = silentDevice(rescue: .relaysSilent)
        d.rescueDelay = 0.2
        d.holdRescue = true
        let core = service(d)
        let round = Task { await core.sync(reason: .timer) }
        _ = await eventually { d.rescues.count == 1 }
        let before = Date()
        await core.leftForeground()
        _ = await round.value
        XCTAssertLessThan(Date().timeIntervalSince(before), 1)
    }

    /// The tabs and the onboarding both say it this way.
    @MainActor
    func testTheAppGoingToTheBackgroundEndsTheRescue() async {
        let d = silentDevice(rescue: .relaysSilent)
        d.holdRescue = true
        d.restoreAnswers = [.unreachable(answered: false)]
        let core = service(d)
        let restore = Task { try await core.restoreContacts(manual: false) }
        for _ in 0..<300 where d.rescues.isEmpty { try? await Task.sleep(for: .milliseconds(10)) }
        let before = Date()
        await RootController(keys: RootProtectionTests.FakeRootKeys()).backgrounded(core)
        _ = try? await restore.value
        XCTAssertLessThan(Date().timeIntervalSince(before), 1)
    }

    // MARK: Back online

    private func offlineNetwork() -> FakeNetwork {
        let network = FakeNetwork(.wifi)
        network.isOffline = true
        return network
    }

    /// The phone was offline: a sync at once, whose rescue does not wait for
    /// the delay since the last one.
    func testBackOnlineSyncsAtOnceAfterAnOfflineRescue() async {
        let d = silentDevice(rescue: .offline)
        let network = offlineNetwork()
        let core = service(d, network: network)
        _ = await core.sync(reason: .timer)
        d.rescueResult = .relaysSilent
        network.comeBack()
        let tested = await eventually { await core.lastRescue?.result == .relaysSilent }
        XCTAssertTrue(tested)
        XCTAssertEqual(d.syncCalls, 2)
        XCTAssertEqual(d.rescues.map(\.manual), [false, true])
    }

    /// Something else was observed: a sync too, but the delay stands.
    func testBackOnlineAfterAnotherResultIsNotManual() async {
        for result in [RescueResult.siteUnreachable, .relaysSilent, .notTested] {
            let d = silentDevice(rescue: result)
            let network = offlineNetwork()
            let core = service(d, network: network)
            _ = await core.sync(reason: .timer)
            network.comeBack()
            let ran = await eventually { d.rescues.count == 2 }
            XCTAssertTrue(ran, "\(result)")
            XCTAssertEqual(d.syncCalls, 2, "\(result)")
            XCTAssertEqual(d.rescues.map(\.manual), [false, false], "\(result)")
            let kept = await core.lastRescue?.result
            XCTAssertEqual(kept, result)
        }
    }

    /// A path that comes and goes: one round, and what it saw of a cut is
    /// not said once the phone is online.
    func testAFlappingPathStartsOneRound() async {
        let d = silentDevice(rescue: .offline)
        let network = offlineNetwork()
        let core = service(d, network: network)
        _ = await core.sync(reason: .timer)
        d.rescueDelay = 0.3
        for _ in 0..<5 {
            network.isOffline = true
            network.comeBack()
            try? await Task.sleep(for: .milliseconds(20))
        }
        let over = await eventually {
            let (syncing, last) = await (core.isSyncing, core.lastRescue)
            return d.rescues.count == 2 && !syncing && last == nil
        }
        XCTAssertTrue(over)
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(d.syncCalls, 2)
        XCTAssertEqual(d.rescues.count, 2)
    }

    /// The network returns during a round begun without it: another follows.
    func testBackOnlineDuringARoundSyncsAfterIt() async {
        let d = silentDevice(rescue: .offline)
        d.rescueDelay = 0.2
        let network = offlineNetwork()
        let core = service(d, network: network)
        let round = Task { await core.sync(reason: .timer) }
        _ = await eventually { d.rescues.count == 1 }
        network.comeBack()
        _ = await round.value
        let again = await eventually { d.rescues.count == 2 }
        XCTAssertTrue(again)
        XCTAssertEqual(d.syncCalls, 2)
        XCTAssertEqual(d.rescues.map(\.manual), [false, true])
    }

    /// In the background nothing starts; the outdated result still goes.
    func testBackOnlineInTheBackgroundStartsNothing() async {
        let d = silentDevice(rescue: .offline)
        let front = Front()
        let network = offlineNetwork()
        let core = service(d, front, network: network)
        _ = await core.sync(reason: .timer)
        front.on = false
        let seen = Seen(await core.changes)
        network.comeBack()
        let dropped = await eventually { await core.lastRescue == nil }
        XCTAssertTrue(dropped)
        let told = await seen.eventually { $0.contains(.network) }
        XCTAssertTrue(told)
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(d.syncCalls, 1)
        XCTAssertEqual(d.rescues.count, 1)
    }

    /// The last sync reached a relay, or failed on this iPhone: the return
    /// changes nothing. Nor does a new kind of network without a cut.
    func testBackOnlineStartsNothingWithoutATrouble() async {
        for error in [nil, BarkingError.Locked] {
            let d = silentDevice(rescue: .relaysSilent)
            d.summary = Self.summary(up: true)
            d.syncError = error
            let network = offlineNetwork()
            let core = service(d, network: network)
            _ = await core.sync(reason: .timer)
            network.comeBack()
            try? await Task.sleep(for: .milliseconds(100))
            XCTAssertEqual(d.syncCalls, 1)
        }
        let d = silentDevice(rescue: .siteUnreachable)
        let network = FakeNetwork(.wifi)
        let core = service(d, network: network)
        _ = await core.sync(reason: .timer)
        network.change()
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(d.syncCalls, 1)
    }

    /// The app's own service rescues while the app is active.
    @MainActor
    func testTheAppsServiceFollowsTheForeground() async {
        let core = CoreService.app(FakeDevice(), runner: DirectRunner())
        XCTAssertEqual(UIApplication.shared.applicationState, .active)
        let front = await core.isForeground()
        XCTAssertTrue(front)
        await core.close()
    }
}
