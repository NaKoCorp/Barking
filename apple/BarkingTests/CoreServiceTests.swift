import XCTest
@testable import BarkingKit

final class SyncSchedulerTests: XCTestCase {
    func testCadence() {
        XCTAssertEqual(SyncScheduler(conversationOpen: true).nextDelay(), .seconds(15))
        XCTAssertEqual(SyncScheduler(conversationOpen: false).nextDelay(), .seconds(60))
    }
}

final class CoreServiceTests: XCTestCase {
    func testBlockNodeGoesThroughCoreQueue() async throws {
        let device = FakeDevice()
        let runner = RecordingRunner()
        let core = CoreService(device: device, runner: runner)
        try await core.blockNode(id: "N1")
        try await core.unblockNode(id: "N1")
        try await core.removeNode(id: "N2")
        XCTAssertEqual(device.nodeCalls, ["block:N1", "unblock:N1", "remove:N2"])
        XCTAssertEqual(runner.names.count, 3)
        let n = try await core.usableNodesIfBlocked(id: "N1")
        XCTAssertEqual(n, 4)
        let d = try await core.dismissedDefaultsCount()
        XCTAssertEqual(d, 1)
    }

    // MARK: Attachment transfers (plan, "network kind")

    /// Waits until `condition` holds, for 2 s at most.
    private func eventually(_ condition: () -> Bool) async {
        for _ in 0..<200 where !condition() { try? await Task.sleep(for: .milliseconds(10)) }
    }

    /// The app's core: the device has the network before the first sync,
    /// and a transfer run follows the sync within the time left.
    func testNetworkBeforeFirstSyncThenTransfers() async throws {
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner(), network: FakeNetwork(.wifi))
        _ = await core.sync(reason: .pull)
        await eventually { d.events.contains("transfers") }
        XCTAssertEqual(d.events, ["network", "sync", "transfers"])
        XCTAssertEqual(d.networkCalls, [.wifi])
        let deadline = try XCTUnwrap(d.transferDeadlines.first)
        XCTAssertLessThanOrEqual(deadline, Budget.appWorkMs)
        XCTAssertGreaterThanOrEqual(deadline, Budget.minTransferMs)
        _ = await core.sync(reason: .pull)
        await eventually { d.transferDeadlines.count == 2 }
        XCTAssertEqual(d.networkCalls, [.wifi], "the monitor starts once")
    }

    /// A core without a network monitor (tests, never the extension's,
    /// which has none) runs no transfer.
    func testNoTransfersWithoutNetwork() async {
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner())
        _ = await core.sync(reason: .pull)
        try? await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(d.events, ["sync"])
    }

    /// A network change starts a run; one during a run starts another once
    /// it ends (a run reads the network as it starts).
    func testNetworkChangeRunsTransfers() async {
        let d = FakeDevice()
        d.transferDelay = 0.2
        let network = FakeNetwork(.cellular)
        let core = CoreService(device: d, runner: DirectRunner(), network: network)
        _ = await core.sync(reason: .pull)
        await eventually { d.transferDeadlines.count == 1 }
        network.change()
        network.change()
        await eventually { d.transferDeadlines.count == 2 }
        try? await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(d.transferDeadlines.count, 2, "changes during a run give one more run")
    }

    /// Messages sealed by a run leave with a sync at once.
    func testSealedMessagesSyncAtOnce() async {
        let d = FakeDevice()
        d.transferSummary = TransferSummary(sealed: 1, uploaded: 1, downloaded: 0, erased: 0, failed: 0)
        let core = CoreService(device: d, runner: DirectRunner(), network: FakeNetwork(.wifi))
        _ = await core.sync(reason: .pull)
        await eventually { d.syncCalls >= 2 }
        XCTAssertGreaterThanOrEqual(d.syncCalls, 2)
    }

    /// The stamp's search runs slice after slice until found, then a sync
    /// sends the invitations that waited for it (anti-abuse spec F3 §7.3).
    func testPrepareStampRunsUntilFoundThenSyncs() async {
        let d = FakeDevice()
        let pending = StampProgress(ready: false, found: false, evaluated: 10, expected: 100)
        d.stampSlices = [pending, pending, StampProgress(ready: true, found: true, evaluated: 0, expected: 0)]
        let core = CoreService(device: d, runner: DirectRunner())
        await core.prepareStamp()
        XCTAssertEqual(d.stampCalls, 3)
        XCTAssertEqual(d.syncCalls, 1)
        let last = await core.stampProgress
        XCTAssertEqual(last?.ready, true)
    }

    /// A stamp found earlier: one call, no sync of its own.
    func testPrepareStampAlreadyReadyDoesNotSync() async {
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner())
        await core.prepareStamp()
        XCTAssertEqual(d.stampCalls, 1)
        XCTAssertEqual(d.syncCalls, 0)
    }

    /// The app gone to the background: the search stops between slices.
    func testPrepareStampStopsWhenToldTo() async {
        let d = FakeDevice()
        let pending = StampProgress(ready: false, found: false, evaluated: 10, expected: 100)
        d.stampSlices = [pending, pending, pending]
        let core = CoreService(device: d, runner: DirectRunner())
        let allowed = Allowance(2)
        await core.prepareStamp(while: { await allowed.take() })
        XCTAssertEqual(d.stampCalls, 2)
        XCTAssertEqual(d.syncCalls, 0)
    }

    /// Reset of a removed device: `close` waits for the sync in flight, then
    /// no call reaches the device any more.
    func testCloseWaitsForSyncThenRefusesCalls() async {
        let d = FakeDevice()
        d.syncDelay = 0.3
        let core = CoreService(device: d, runner: DirectRunner())
        let started = Date()
        let sync = Task { await core.sync(reason: .pull) }
        try? await Task.sleep(for: .milliseconds(50))
        await core.close()
        XCTAssertGreaterThanOrEqual(Date().timeIntervalSince(started), 0.25)
        _ = await sync.value
        let again = await core.sync(reason: .pull)
        XCTAssertFalse(again.networkUp)
        XCTAssertEqual(d.syncCalls, 1)
        do {
            _ = try await core.myDevices()
            XCTFail("call after close")
        } catch {}
    }

    /// A sync that only brought a contact request (nothing received, sent or
    /// changed otherwise): the chat list, which shows requests, reloads.
    func testRequestOnlySyncPublishesContacts() async {
        let device = FakeDevice()
        device.summary = SyncSummary(itemsReceived: 1, sent: 0, newMessages: [], networkUp: true, error: nil,
                                     requestContacts: ["fp"])
        let core = CoreService(device: device, runner: DirectRunner())
        let seen = Seen(await core.changes)
        let outcome = await core.sync(reason: .pull)
        XCTAssertEqual(outcome.requestContacts, ["fp"])
        let ok = await seen.eventually { $0.contains(.contacts) }
        XCTAssertTrue(ok, "\(seen.all)")
    }

    /// Each request action publishes `.contacts`; accepting also reloads the
    /// new contact's conversation (its held messages).
    func testRequestActionsPublish() async throws {
        let device = FakeDevice()
        device.requestList = [ContactRequestInfo(fingerprint: "FPR", displayName: "Alice", firstSeen: 1, lastSeen: 2,
                                                 inviteCount: 1, pendingMessages: 0, hidden: false, unseen: true,
                                                 nameClash: false)]
        let core = CoreService(device: device, runner: DirectRunner())
        let seen = Seen(await core.changes)
        try await core.setRequestHidden("FPR", hidden: true)
        try await core.markRequestsSeen()
        let fp = try await core.acceptRequest("FPR", alias: "Ali")
        XCTAssertEqual(fp, "FPR")
        try await core.refuseRequest("X")
        try await core.blockRequest("Y")
        try await core.invite("C1")
        try await core.setInviteNotifications(false)
        XCTAssertEqual(device.hidden.map(\.0), ["FPR"])
        XCTAssertEqual(device.seenMarks, 1)
        XCTAssertEqual(device.accepted.map(\.alias), ["Ali"])
        XCTAssertTrue(device.requestList.isEmpty)
        XCTAssertEqual([device.refused, device.blockedRequests, device.invited], [["X"], ["Y"], ["C1"]])
        XCTAssertEqual(device.inviteNotifications, [false])
        let ok = await seen.eventually { $0.filter { $0 == .contacts }.count >= 6 && $0.contains(.messages(contact: "FPR")) }
        XCTAssertTrue(ok, "\(seen.all)")
        let status = try await core.inviteStatus("C1")
        XCTAssertEqual(status, InviteStatus.none)
    }

    /// A card too old fails only the acceptance's sealing: the contact is
    /// added all the same, so the change is published and a sync starts
    /// before the error reaches the caller.
    func testAcceptStaleCardStillPublishesAndSyncs() async throws {
        let d = FakeDevice()
        d.acceptError = .StaleCard
        let core = CoreService(device: d, runner: DirectRunner())
        let seen = Seen(await core.changes)
        do {
            _ = try await core.acceptRequest("FPR", alias: nil)
            XCTFail("expected StaleCard")
        } catch BarkingError.StaleCard {}
        let ok = await seen.eventually { $0.contains(.contacts) && $0.contains(.messages(contact: "FPR")) }
        XCTAssertTrue(ok, "\(seen.all)")
        for _ in 0..<100 where d.syncCalls == 0 { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(d.syncCalls, 1)
    }

    /// Accepting, refusing, blocking a request and inviting all queue packets
    /// (REQUEST_ACCEPTED, the invite): each starts a sync so they leave now.
    func testRequestActionsSync() async throws {
        for action in ["accept", "refuse", "block", "invite"] {
            let d = FakeDevice()
            d.requestList = [ContactRequestInfo(fingerprint: "FPR", displayName: "Alice", firstSeen: 1, lastSeen: 2,
                                                inviteCount: 1, pendingMessages: 0, hidden: false, unseen: false,
                                                nameClash: false)]
            let core = CoreService(device: d, runner: DirectRunner())
            switch action {
            case "accept": _ = try await core.acceptRequest("FPR", alias: nil)
            case "refuse": try await core.refuseRequest("FPR")
            case "block": try await core.blockRequest("FPR")
            default: try await core.invite("C1")
            }
            for _ in 0..<100 where d.syncCalls == 0 { try await Task.sleep(for: .milliseconds(10)) }
            XCTAssertEqual(d.syncCalls, 1, action)
        }
    }

    func testConcurrentSyncsShareOne() async {
        let device = FakeDevice()
        device.syncDelay = 0.2
        let core = CoreService(device: device, runner: DirectRunner())
        async let a = core.sync(reason: .pull)
        async let b = core.sync(reason: .timer)
        _ = await (a, b)
        XCTAssertEqual(device.syncCalls, 1)
    }

    /// A send during a receipt wake's quick sync: the quick one does not
    /// deposit messages, so the full sync runs after it instead of joining it.
    func testFullSyncDuringAQuickOneRunsAfterIt() async {
        let device = FakeDevice()
        device.syncDelay = 0.2
        let core = CoreService(device: device, runner: DirectRunner())
        let quick = Task { await core.quickSync() }
        try? await Task.sleep(for: .milliseconds(50))
        _ = await core.sync(reason: .afterSend)
        _ = await quick.value
        XCTAssertEqual(device.syncEvents, ["quick", "quick-done", "sync", "sync-done"])
    }

    /// A quick sync asked during a full one gets the full one's outcome.
    func testQuickSyncDuringAFullOneJoinsIt() async {
        let device = FakeDevice()
        device.syncDelay = 0.2
        let core = CoreService(device: device, runner: DirectRunner())
        let full = Task { await core.sync(reason: .timer) }
        try? await Task.sleep(for: .milliseconds(50))
        _ = await core.quickSync()
        _ = await full.value
        XCTAssertEqual(device.syncEvents, ["sync", "sync-done"])
    }

    /// A reaction (a contact's, or mine from another device, a removal
    /// included) changes a conversation without a new message: it reloads.
    func testReactionContactsReloadConversations() async {
        let d = FakeDevice()
        d.summary = SyncSummary(itemsReceived: 1, sent: 0, newMessages: [], networkUp: true, error: nil,
                                newReactions: [NewReaction(contact: "FP1", name: "Bob", emojis: ["👍"], excerpt: nil)],
                                reactionContacts: ["FP1"])
        let core = CoreService(device: d, runner: DirectRunner())
        let seen = Seen(await core.changes)
        let outcome = await core.sync(reason: .timer)
        XCTAssertEqual(outcome.reactionContacts, ["FP1"])
        XCTAssertEqual(outcome.newReactions.map(\.emojis), [["👍"]])
        let ok = await seen.eventually { $0.contains(.messages(contact: "FP1")) }
        XCTAssertTrue(ok, "\(seen.all)")
    }

    func testSendCarriesTheReplyAndReactionsAreSet() async throws {
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner())
        let seen = Seen(await core.changes)
        try await core.send("re", to: "FP1", replyTo: 7)
        try await core.send("plain", to: "FP1")
        XCTAssertEqual(d.sent.map(\.replyTo), [7, nil])
        try await core.setReactions(7, emojis: ["👍", "🎉"], contact: "FP1")
        XCTAssertEqual(d.reactions, [7: ["👍", "🎉"]])
        let ok = await seen.eventually { $0.filter { $0 == .messages(contact: "FP1") }.count >= 3 }
        XCTAssertTrue(ok, "\(seen.all)")
    }

    func testMutationPublishesChange() async throws {
        let core = CoreService(device: FakeDevice(), runner: DirectRunner())
        let stream = await core.changes
        let first = Task { () -> CoreChange? in
            for await change in stream { return change }
            return nil
        }
        try await core.markVerified("fp-bob")
        let change = await first.value
        XCTAssertEqual(change, .contacts)
    }

    func testTerminalLines() async {
        let device = FakeDevice()
        device.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        let core = CoreService(device: device, runner: DirectRunner())
        let down = await core.sync(reason: .pull)
        XCTAssertEqual(down.lines, ["$ barking sync", "internet: network unreachable"])
        XCTAssertFalse(down.networkUp)
        let newMessages = (0..<3).map { NewMessage(contact: "c", name: "n", text: "t\($0)") }
        device.summary = SyncSummary(itemsReceived: 3, sent: 1, newMessages: newMessages, networkUp: true, error: nil)
        let up = await core.sync(reason: .pull)
        XCTAssertEqual(up.lines, ["$ barking sync", "internet: 3 messages received, 1 sent"])
    }

    /// An error of this iPhone is never the network's: the core that throws or
    /// is closed, and the error it reports in its summary.
    func testASyncStoppedHereDoesNotBlameTheNetwork() async {
        let stopped = "sync: stopped by an error on this iPhone"
        let device = FakeDevice()
        let core = CoreService(device: device, runner: DirectRunner())
        device.syncError = BarkingError.Storage(detail: "locked")
        device.quickSyncError = BarkingError.Storage(detail: "locked")
        for outcome in [await core.sync(reason: .pull), await core.quickSync()] {
            XCTAssertTrue(outcome.failedLocally)
            XCTAssertFalse(outcome.networkUp)
            XCTAssertEqual(outcome.lines, ["$ barking sync", stopped])
        }
        device.syncError = nil
        for up in [false, true] {
            device.summary = SyncSummary(itemsReceived: 0, sent: 1, newMessages: [], networkUp: up, error: "storage: locked")
            let outcome = await core.sync(reason: .pull)
            XCTAssertTrue(outcome.failedLocally)
            XCTAssertEqual(outcome.networkUp, up)
            XCTAssertEqual(outcome.lines, ["$ barking sync"] + (up ? ["internet: 0 messages received, 1 sent"] : []) + [stopped])
        }
        device.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        let silent = await core.sync(reason: .pull)
        XCTAssertFalse(silent.failedLocally, "no relay answered: that is the network")
        await core.close()
        let closed = await core.sync(reason: .pull)
        XCTAssertEqual(closed.lines, ["$ barking sync", stopped])
        XCTAssertTrue(closed.failedLocally)
    }

    // MARK: Final review 1: seen and deletions leave at once

    /// Polls `device.syncEvents` until a sync started, or gives up after `timeout`.
    private func syncStarted(_ device: FakeDevice, timeout: Duration = .seconds(5)) async -> Bool {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if device.syncEvents.contains("sync") { return true }
            try? await Task.sleep(for: .milliseconds(10))
        }
        return false
    }

    /// An ephemeral seen here: my other devices must start its countdown
    /// now, not at the next timer sync (the app may go to the background).
    func testMarkSeenStartsASync() async throws {
        let device = FakeDevice()
        let core = CoreService(device: device, runner: DirectRunner())
        try await core.markSeen([])
        let none = await syncStarted(device, timeout: .milliseconds(300))
        XCTAssertFalse(none, "nothing reported, nothing to send")
        try await core.markSeen([7])
        XCTAssertEqual(device.seen, [[7]])
        let started = await syncStarted(device)
        XCTAssertTrue(started, "\(device.syncEvents)")
    }

    /// A deletion that deleted something syncs at once (its `SyncDelete`
    /// leaves for my other devices); one that deleted nothing does not.
    func testDeletionStartsASyncWhenSomethingWasDeleted() async throws {
        let deleted = DeleteOutcome(deleted: 1, cancelled: 0, partlyCancelled: 0, alreadyLeft: 1,
                                    stillReceiving: [], ownCopiesKept: false, devicesLeft: 0, devicesTotal: 0,
                                    changes: [DeliveryChange(contact: "FP1", messageId: 7)])
        let calls: [(String, (CoreService) async throws -> DeleteOutcome)] = [
            ("one", { try await $0.deleteMessage(7) }),
            ("several", { try await $0.deleteMessages([7, 8]) }),
            ("cancel all", { try await $0.cancelAllPending() }),
        ]
        for (name, call) in calls {
            let idle = FakeDevice()
            _ = try await call(CoreService(device: idle, runner: DirectRunner()))
            let none = await syncStarted(idle, timeout: .milliseconds(300))
            XCTAssertFalse(none, "\(name): nothing deleted, no sync")

            let device = FakeDevice()
            device.deleteResult = deleted
            _ = try await call(CoreService(device: device, runner: DirectRunner()))
            let started = await syncStarted(device)
            XCTAssertTrue(started, "\(name): \(device.syncEvents)")
        }
    }

    // MARK: Attachments (spec partie C)

    private func photo() -> AttachmentInput {
        AttachmentInput(path: "/prep/a.jpg", kind: .photo, mime: "image/jpeg", width: 2048, height: 1536,
                        durationMs: nil, waveform: nil, fileName: nil, blurhash: "LEHV6nWB2yk8pyo0adR*.7kCMdnj",
                        originalBytes: 4_000_000, stripped: 7)
    }

    private func ticks(_ all: [CoreChange]) -> Int { all.filter { $0 == .transfers }.count }

    /// While a run goes, `.transfers` every tick (the test opens each by
    /// hand); one more at its end, and none after it from the ticker left
    /// asleep.
    func testTransfersPublishedDuringAndAfterRun() async throws {
        XCTAssertEqual(CoreService.transferTick, .milliseconds(250))
        let gate = DeliveryGate()
        let d = FakeDevice()
        d.holdTransfers = true
        let core = CoreService(device: d, runner: DirectRunner(), sleep: { await gate.sleep($0) },
                               network: FakeNetwork(.wifi))
        let seen = Seen(await core.changes)
        try await core.downloadAttachment(7, index: 0)
        await eventually { d.transfersHeld == 1 }
        await gate.open()
        _ = await seen.eventually { self.ticks($0) >= 1 }
        await gate.open()
        let ticked = await seen.eventually { self.ticks($0) >= 2 }
        XCTAssertTrue(ticked, "\(seen.all)")
        let during = ticks(seen.all)
        d.releaseTransfers()
        let ended = await seen.eventually { self.ticks($0) == during + 1 }
        XCTAssertTrue(ended, "\(seen.all)")
        await gate.open()
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(ticks(seen.all), during + 1, "no tick once the run is over")
        let requested = await gate.requested
        XCTAssertTrue(requested.allSatisfy { $0 == CoreService.transferTick }, "\(requested)")
    }

    /// A queued batch completed (partie G): the core gets the entries, the
    /// bubbles reload, and a run starts as after a send; none prepared, no
    /// run.
    func testCompleteQueuedPublishesAndRuns() async throws {
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner(), network: FakeNetwork(.wifi))
        let seen = Seen(await core.changes)
        let left = try await core.completeQueued(7, items: [photo(), nil])
        XCTAssertEqual(left, [7])
        XCTAssertEqual(d.completions.map(\.batch), [7])
        XCTAssertEqual(d.completions.first?.items, [photo(), nil])
        let ok = await seen.eventually { $0.contains(.transfers) && $0.contains(.contacts) }
        XCTAssertTrue(ok, "\(seen.all)")
        await eventually { d.transferDeadlines.count == 1 }
        XCTAssertEqual(d.transferDeadlines, [Budget.appWorkMs - Budget.shutdownMs])
        _ = try await core.completeQueued(8, items: [nil])
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(d.transferDeadlines.count, 1, "nothing to upload")
    }

    /// A share queued: each recipient's conversation and the chat list reload.
    func testQueueAttachmentsPublishes() async throws {
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner(), network: FakeNetwork(.wifi))
        let seen = Seen(await core.changes)
        let input = QueuedInput(path: "/s/0", kind: .photo, fileName: nil, mime: "image/jpeg", width: 0, height: 0)
        let ids = try await core.queueAttachments([input], to: ["FP1", "FP2"], caption: "")
        XCTAssertEqual(ids.count, 2)
        XCTAssertEqual(d.queueCalls.first?.contacts, ["FP1", "FP2"])
        let ok = await seen.eventually {
            $0.contains(.messages(contact: "FP1")) && $0.contains(.messages(contact: "FP2")) && $0.contains(.contacts)
        }
        XCTAssertTrue(ok, "\(seen.all)")
        XCTAssertTrue(d.transferDeadlines.isEmpty, "the app prepares it first")
    }

    /// An album: the core gets the items and the caption, the conversation
    /// and the chat list reload, and a run starts with the app's budget.
    func testSendAttachmentsPublishesAndRuns() async throws {
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner(), network: FakeNetwork(.wifi))
        let seen = Seen(await core.changes)
        let id = try await core.sendAttachments([photo(), photo()], to: "FP1", caption: "Vacances",
                                                replyTo: 3, ttlSecs: 3600)
        XCTAssertEqual(id, 1001)
        let send = try XCTUnwrap(d.attachmentSends.first)
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertEqual(send.contacts, ["FP1"])
        XCTAssertEqual(send.caption, "Vacances")
        XCTAssertEqual(send.items, [photo(), photo()])
        XCTAssertEqual(send.replyTo, 3)
        XCTAssertEqual(send.ttlSecs, 3600)
        let ok = await seen.eventually { $0.contains(.messages(contact: "FP1")) && $0.contains(.contacts) }
        XCTAssertTrue(ok, "\(seen.all)")
        await eventually { d.transferDeadlines.count == 1 }
        XCTAssertEqual(d.transferDeadlines, [Budget.appWorkMs - Budget.shutdownMs])
    }

    /// A download or a retry starts a run at once; a cancel reloads the
    /// conversation and the chat list (an unsealed upload's message is
    /// gone); the attachments
    /// are read as the core gives them.
    func testDownloadStartsRun() async throws {
        let d = FakeDevice()
        d.transferDelay = 0.1
        let info = AttachmentInfo(index: 0, kind: .photo, rawKind: 1, phase: .toDownload, size: 300_000,
                                  doneBytes: 0, mime: "image/jpeg", width: 2048, height: 1536, durationMs: nil,
                                  waveform: nil, fileName: nil, blurhash: nil, path: nil, holders: 3,
                                  expiresAt: 0, erasedAt: nil, originalBytes: nil, stripped: 0, auto: false,
                                  asksLeft: 3)
        d.attachmentList = [7: [info]]
        let core = CoreService(device: d, runner: DirectRunner(), network: FakeNetwork(.wifi))
        let seen = Seen(await core.changes)
        let read = try await core.attachments(of: 7)
        XCTAssertEqual(read, [info])
        try await core.downloadAttachment(7, index: 0)
        await eventually { d.transferDeadlines.count == 1 }
        XCTAssertEqual(d.transferDeadlines, [Budget.appWorkMs - Budget.shutdownMs])
        await eventually { self.ticks(seen.all) >= 1 }
        try await core.retryAttachment(7)
        await eventually { d.transferDeadlines.count == 2 }
        XCTAssertEqual(d.transferDeadlines.count, 2)
        try await core.cancelAttachment(7, index: 0, contact: "FP1")
        XCTAssertEqual(d.attachmentCalls, ["download:7:0", "retry:7", "cancel:7:0"])
        let ok = await seen.eventually { $0.contains(.messages(contact: "FP1")) && $0.contains(.contacts) }
        XCTAssertTrue(ok, "\(seen.all)")
    }

    /// The voice calls reach the device and publish nothing: the bubble
    /// reads the player's `playedNow`.
    func testVoiceCallsPublishNothing() async throws {
        let d = FakeDevice()
        d.nextUnplayed = [7: 9]
        let core = CoreService(device: d, runner: DirectRunner())
        let seen = Seen(await core.changes)
        let marked = try await core.markVoicePlayed(7, index: 0)
        XCTAssertTrue(marked)
        let next = try await core.nextUnplayedVoice(contact: "FP1", after: 7)
        XCTAssertEqual(next, 9)
        let end = try await core.nextUnplayedVoice(contact: "FP1", after: 9)
        XCTAssertNil(end)
        XCTAssertEqual(d.voiceCalls, ["played:7:0", "next:FP1:7", "next:FP1:9"])
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(seen.all, [])
    }

    /// "Demander à nouveau" gives the core's answer and syncs at once.
    func testAskAgainSyncs() async throws {
        let d = FakeDevice()
        d.askOutcome = .tooSoon
        let core = CoreService(device: d, runner: DirectRunner())
        let outcome = try await core.askAgain(7, index: 1)
        XCTAssertEqual(outcome, .tooSoon)
        XCTAssertEqual(d.attachmentCalls, ["ask:7:1"])
        let started = await syncStarted(d)
        XCTAssertTrue(started, "\(d.syncEvents)")
    }

    /// Reset of a removed device during a transfer: `close` stops the run
    /// (the fake ends its run on the stop) and returns well within 2 s.
    func testCloseStopsTransfers() async throws {
        let d = FakeDevice()
        d.holdTransfers = true
        let core = CoreService(device: d, runner: DirectRunner(), network: FakeNetwork(.wifi))
        try await core.downloadAttachment(7, index: 0)
        await eventually { d.transfersHeld == 1 }
        let started = Date()
        await core.close()
        XCTAssertGreaterThanOrEqual(d.stopCalls, 1)
        XCTAssertLessThan(Date().timeIntervalSince(started), 2)
    }

    /// iOS ends the background time while a run goes: the run is stopped
    /// at once (memory only, never the lock), so that no chunk is written
    /// under the database lock while the app is suspended (final review R1).
    func testBackgroundExpiryStopsTheTransfers() async throws {
        let d = FakeDevice()
        d.holdTransfers = true
        let runner = ExpiringRunner()
        let core = CoreService(device: d, runner: runner, network: FakeNetwork(.wifi))
        try await core.downloadAttachment(7, index: 0)
        await eventually { d.transfersHeld == 1 }
        XCTAssertEqual(runner.expiring, ["transfers"], "only the run stops on expiry")
        XCTAssertEqual(d.stopCalls, 0)
        runner.expire()
        XCTAssertEqual(d.stopCalls, 1)
        _ = core
    }

    /// A run stopped by the background time running out starts no other
    /// run, even one a network change asked for: it would get no time.
    func testExpiredRunStartsNoOther() async throws {
        let d = FakeDevice()
        d.holdTransfers = true
        let runner = ExpiringRunner()
        let network = FakeNetwork(.wifi)
        let core = CoreService(device: d, runner: runner, network: network)
        _ = await core.sync(reason: .pull)
        await eventually { d.transfersHeld == 1 }
        network.change()
        try await Task.sleep(for: .milliseconds(50))
        d.holdTransfers = false
        runner.expire()
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(d.transferDeadlines.count, 1, "\(d.events)")
        _ = core
    }

    /// No run starts once `close` began: neither the one a network change
    /// asked for during the stopped run, nor one asked after it.
    func testCloseThenNoRunStarts() async throws {
        let d = FakeDevice()
        d.holdTransfers = true
        let network = FakeNetwork(.wifi)
        let core = CoreService(device: d, runner: DirectRunner(), network: network)
        _ = await core.sync(reason: .pull)
        await eventually { d.transfersHeld == 1 }
        network.change()
        try await Task.sleep(for: .milliseconds(50))
        await core.close()
        network.change()
        do {
            try await core.downloadAttachment(7, index: 0)
            XCTFail("call after close")
        } catch {}
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(d.transferDeadlines.count, 1, "\(d.events)")
    }

    /// A run already past the closed check when `close` stops it begins
    /// after the stop and clears it (as the core's `begin` does): `close`
    /// stops it again and still returns quickly.
    func testCloseStopsARunThatBeganAfterTheStop() async throws {
        let d = FakeDevice()
        d.holdTransfers = true
        let runner = SlowTransfersRunner()
        let core = CoreService(device: d, runner: runner, network: FakeNetwork(.wifi))
        try await core.downloadAttachment(7, index: 0)
        await eventually { runner.transfersEntered }
        let started = Date()
        await core.close()
        XCTAssertEqual(d.transfersHeld, 1, "the run began after the first stop")
        XCTAssertGreaterThanOrEqual(d.stopCalls, 2, "\(d.events)")
        XCTAssertLessThan(Date().timeIntervalSince(started), 2)
    }
}

/// Runs calls directly and keeps the expiration handler each one came
/// with; `expire` plays iOS ending the background time.
final class ExpiringRunner: CallRunner, @unchecked Sendable {
    private let lock = NSLock()
    private var handlers: [(name: String, handler: @Sendable () -> Void)] = []
    var expiring: [String] { lock.withLock { handlers.map(\.name) } }
    func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
        try await Task.detached { try body() }.value
    }
    func run<T: Sendable>(_ name: String, onExpire: @escaping @Sendable () -> Void,
                          _ body: @escaping @Sendable () throws -> T) async throws -> T {
        lock.withLock { handlers.append((name, onExpire)) }
        return try await run(name, body)
    }
    func expire() { for h in lock.withLock({ handlers }) { h.handler() } }
}

/// Holds a transfer run 100 ms between the core's closed check and the
/// device call.
final class SlowTransfersRunner: CallRunner, @unchecked Sendable {
    private let lock = NSLock()
    private var _transfersEntered = false
    var transfersEntered: Bool { lock.withLock { _transfersEntered } }
    func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
        if name == "transfers" {
            lock.withLock { _transfersEntered = true }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return try await Task.detached { try body() }.value
    }
}

/// Counts the calls that go through the core's runner.
final class RecordingRunner: CallRunner, @unchecked Sendable {
    private let lock = NSLock()
    private var _names: [String] = []
    var names: [String] { lock.withLock { _names } }
    func run<T: Sendable>(_ name: String, _ body: @escaping @Sendable () throws -> T) async throws -> T {
        lock.withLock { _names.append(name) }
        return try body()
    }
}

/// Gives its kind at start; `change` plays a path change.
final class FakeNetwork: NetworkWatching, @unchecked Sendable {
    private let lock = NSLock()
    private let kind: NetworkKind
    private var changed: (@Sendable (Bool) -> Void)?
    private var _isOffline = false
    var isOffline: Bool { get { lock.withLock { _isOffline } } set { lock.withLock { _isOffline = newValue } } }
    init(_ kind: NetworkKind) { self.kind = kind }
    func start(device: any DeviceHandle, changed: @escaping @Sendable (Bool) -> Void) async {
        device.setNetwork(kind: kind)
        lock.withLock { self.changed = changed }
    }
    func cancel() {}
    func change() { lock.withLock { changed }?(false) }
    /// The phone has a network again.
    func comeBack() {
        isOffline = false
        lock.withLock { changed }?(true)
    }
}

/// Lets `take` answer true `n` times, then false.
private actor Allowance {
    private var left: Int
    init(_ n: Int) { left = n }
    func take() -> Bool {
        guard left > 0 else { return false }
        left -= 1
        return true
    }
}
