import XCTest
@testable import Barking
@testable import BarkingKit

@MainActor
final class NetworkModelTests: XCTestCase {
    func testTerminalAfterSyncNow() async {
        let d = FakeDevice()
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        let m = NetworkModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.syncNow()
        XCTAssertEqual(m.terminal, ["$ barking sync", "internet: network unreachable"])
        XCTAssertEqual(m.internetReachable, false)
    }

    private let relay = NodeInfo(id: "R1", addr: "", reliability: .good, score: 0, manual: false, fromCard: false,
                                 lastSeen: 0, latencyMs: nil, inUse: true, origin: nil, mySubscriptions: 0, kind: .discovered)

    private func waiting(_ packets: UInt32) -> PendingPackets {
        PendingPackets(messages: [], sync: [PendingSync(kind: .ownCopy, packets: packets, names: [])], packets: packets)
    }

    /// What the last sync said of the network; the sync result uses the
    /// counts the model has.
    func testStateAndSyncResult() async {
        let d = FakeDevice()
        d.nodeList = [relay]
        d.pendingInfo = waiting(3)
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        let m = NetworkModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.load()
        XCTAssertEqual(m.state, .notSynced)
        XCTAssertNil(m.result)
        await m.syncNow()
        XCTAssertEqual(m.state, .silent)
        XCTAssertEqual(m.result, .unreachable(waiting: 3))
        d.summary = SyncSummary(itemsReceived: 0, sent: 3, newMessages: [], networkUp: true, error: nil)
        d.pendingInfo = waiting(0)
        await m.syncNow()
        XCTAssertEqual(m.state, .answered)
        XCTAssertEqual(m.result, .done(sent: 3, received: 0))
        XCTAssertEqual(NetworkModel.SyncResult.done(sent: 3, received: 0).text(), "Sent 3 packets")
        XCTAssertEqual(NetworkModel.SyncResult.done(sent: 0, received: 0).text(), "Up to date")
        XCTAssertEqual(NetworkModel.SyncResult.unreachable(waiting: 3).text(), "Still unreachable · 3 packets wait")
    }

    /// Review B4 #7: a later sync (in the background) retires the line of
    /// the last "Sync now"; the change that sync itself sends does not.
    func testSyncResultGoesWithItsSync() async throws {
        let d = FakeDevice()
        d.nodeList = [relay]
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        let core = CoreService(device: d, runner: DirectRunner())
        let m = NetworkModel(core: core)
        await m.syncNow()
        await m.load()
        XCTAssertEqual(m.result, .unreachable(waiting: 0))
        try await Task.sleep(for: .milliseconds(20))
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: true, error: nil)
        _ = await core.sync(reason: .pull)
        await m.load()
        XCTAssertNil(m.result)
        XCTAssertEqual(m.state, .answered)
    }

    func testAddRelayLinkParsing() {
        let id = String(repeating: "A", count: 52)
        XCTAssertEqual(NetworkModel.parseRelay(link: "barking://node#\(id)@203.0.113.7:4433")?.addr, "203.0.113.7:4433")
        XCTAssertNil(NetworkModel.parseRelay(link: "barking://node#SHORT@203.0.113.7:4433"))
        XCTAssertNil(NetworkModel.parseRelay(link: "barking://node#\(id)@203.0.113.7"))
        XCTAssertNil(NetworkModel.parseRelay(link: "https://node#\(id)@203.0.113.7:4433"))
    }

    func testScannedRelayReadsBytesOrText() throws {
        let id = String(repeating: "C", count: 52)
        let link = try XCTUnwrap(NetworkModel.relayLink(id: id, addr: "198.51.100.2:4433"))
        XCTAssertEqual(NetworkModel.parseRelay(link: link.absoluteString)?.id, id)
        XCTAssertEqual(NetworkModel.scannedRelay(Data(link.absoluteString.utf8), text: nil)?.addr, "198.51.100.2:4433")
        XCTAssertEqual(NetworkModel.scannedRelay(Data([0xFF, 0x00]), text: link.absoluteString + "\n")?.id, id)
        XCTAssertNil(NetworkModel.scannedRelay(Data("barking://card#barking1:abc".utf8), text: nil))
        XCTAssertNil(NetworkModel.scannedRelay(nil, text: nil))
    }

    func testRelayUniversalLinkParsesLikeItsBarkingForm() throws {
        let id = String(repeating: "D", count: 52)
        let link = try XCTUnwrap(AppLink.relay(id: id, addr: "198.51.100.2:4433"))
        XCTAssertEqual(link.absoluteString, "https://www.nakocorp.com/node/#\(id)@198.51.100.2:4433")
        XCTAssertEqual(NetworkModel.parseRelay(link: link.absoluteString)?.id, id)
        XCTAssertEqual(NetworkModel.scannedRelay(nil, text: link.absoluteString)?.addr, "198.51.100.2:4433")
        XCTAssertNil(NetworkModel.parseRelay(link: "https://example.org/node/#\(id)@198.51.100.2:4433"))
    }
}

@MainActor
final class SettingsModelTests: XCTestCase {
    func testAppearancePersists() {
        let defaults = UserDefaults(suiteName: "test.\(UUID())")!
        let s = AppSettings(defaults: defaults)
        XCTAssertEqual(s.appearance, .system)
        XCTAssertNil(s.colorScheme)
        s.appearance = .dark
        let again = AppSettings(defaults: defaults)
        XCTAssertEqual(again.appearance, .dark)
        XCTAssertEqual(again.colorScheme, .dark)
    }

    /// The language now comes from the phone: a choice saved by the old
    /// in-app picker would hide it, so it is dropped.
    func testOldLanguageChoiceIsDropped() {
        let defaults = UserDefaults(suiteName: "test.\(UUID())")!
        defaults.set("french", forKey: "barking.language")
        _ = AppSettings(defaults: defaults)
        XCTAssertNil(defaults.object(forKey: "barking.language"))
    }

    func testDisplayNameIsTrimmedAndBounded() {
        XCTAssertEqual(SettingsModel.validName("  Alice "), "Alice")
        XCTAssertNil(SettingsModel.validName("   "))
        XCTAssertNil(SettingsModel.validName(String(repeating: "a", count: 65)))
        XCTAssertEqual(SettingsModel.validName(String(repeating: "a", count: 64))?.count, 64)
    }
}

@MainActor
final class LinkModelTests: XCTestCase {
    func testFullFlowAgainstFake() async {
        let core = CoreService(device: FakeDevice(), runner: DirectRunner())
        let m = LinkModel(core: core, inspect: { _ in "tablet" }, owner: { _ in true })
        await m.start()
        guard case .offer = m.state else { return XCTFail("\(m.state)") }
        await m.scannedRequest(Data([1]))
        XCTAssertEqual(m.state, .confirm(name: "tablet"))
        await m.accept(history: true)
        guard case .share = m.state else { return XCTFail("\(m.state)") }
    }

    /// F2: the owner is asked, with the reason that names the action, before
    /// the first code shows; once is enough for the whole flow.
    func testLinkStartRequiresOwner() async {
        let d = FakeDevice()
        var reasons: [String] = []
        let m = LinkModel(core: CoreService(device: d, runner: DirectRunner()), inspect: { _ in "tablet" },
                          owner: { reasons.append($0); return true })
        await m.start()
        XCTAssertEqual(reasons, [SensitiveAction.link.reason()])
        guard case .offer = m.state else { return XCTFail("\(m.state)") }
        await m.scannedRequest(Data([1]))
        await m.accept(history: true)
        XCTAssertEqual(reasons.count, 1)
        XCTAssertEqual(d.linkCalls, 1)
    }

    /// Review fix 1: the button checked the owner before the sheet; the first
    /// code asks nothing more, "New code" and "Start again" ask again.
    func testNewCodePromptsAgain() async {
        var reasons: [String] = []
        var allow = true
        let m = LinkModel(core: CoreService(device: FakeDevice(), runner: DirectRunner()), inspect: { _ in "tablet" },
                          owner: { reasons.append($0); return allow }, confirmed: true)
        await m.start()
        XCTAssertEqual(reasons, [])
        guard case .offer = m.state else { return XCTFail("\(m.state)") }
        await m.start()   // "New code"
        XCTAssertEqual(reasons, [SensitiveAction.link.reason()])
        guard case .offer = m.state else { return XCTFail("\(m.state)") }
        allow = false
        await m.start()
        XCTAssertEqual(reasons.count, 2)
        XCTAssertEqual(m.state, .cancelled)
    }

    /// Spec B11: "Link a new device" asks from the button itself, with the
    /// reason that names it; the sheet opens only on success.
    func testLinkButtonAsksTheOwner() async {
        var reasons: [String] = []
        var allow = false
        let m = DevicesModel(core: CoreService(device: FakeDevice(), runner: DirectRunner()),
                             owner: { reasons.append($0); return allow })
        let refused = await m.confirmLink()
        XCTAssertFalse(refused)
        allow = true
        let confirmed = await m.confirmLink()
        XCTAssertTrue(confirmed)
        XCTAssertEqual(reasons, [SensitiveAction.link.reason(), SensitiveAction.link.reason()])
    }

    /// F2: Face ID refused: no code, no message, the sheet closes.
    func testLinkRefusedShowsNoCode() async {
        let m = LinkModel(core: CoreService(device: FakeDevice(), runner: DirectRunner()), inspect: { _ in "tablet" },
                          owner: { _ in false })
        await m.start()
        XCTAssertEqual(m.state, .cancelled)
    }

    /// A flow that reaches the confirmation without a confirmed start asks
    /// again before linking, and links nothing on a refusal.
    func testLinkAcceptChecksAgainWithoutAConfirmedStart() async {
        let d = FakeDevice()
        var reasons: [String] = []
        let m = LinkModel(core: CoreService(device: d, runner: DirectRunner()), inspect: { _ in "tablet" },
                          owner: { reasons.append($0); return false })
        await m.scannedRequest(Data([1]))
        await m.accept(history: true)
        XCTAssertEqual(reasons, [SensitiveAction.link.reason()])
        XCTAssertEqual(d.linkCalls, 0)
        XCTAssertEqual(m.state, .confirm(name: "tablet"))
    }

    func testExpiredShowsExpiredText() {
        XCTAssertEqual(LinkModel.text(for: .expired), "This offer has expired. Start again.")
        XCTAssertEqual(LinkModel.text(for: .notAdmin), "Only your admin device can link new ones")
    }

    func testNotAdminHidesLinkButton() async {
        let d = FakeDevice()
        d.devicesList = [MyDeviceInfo(id: "t", name: "t", issuedAt: 1, thisDevice: true, admin: false)]
        let m = DevicesModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.load()
        XCTAssertFalse(m.canLink)
        d.devicesList = [MyDeviceInfo(id: "a", name: "a", issuedAt: 1, thisDevice: true, admin: true)]
        await m.load()
        XCTAssertTrue(m.canLink)
        XCTAssertEqual(m.count, 1)
    }

    func testAdminCanTransferToAnotherDevice() async {
        let d = FakeDevice()
        let me = MyDeviceInfo(id: "a", name: "a", issuedAt: 1, thisDevice: true, admin: true)
        let tablet = MyDeviceInfo(id: "t", name: "t", issuedAt: 2, thisDevice: false, admin: false)
        d.devicesList = [me, tablet]
        let m = DevicesModel(core: CoreService(device: d, runner: DirectRunner()), owner: { _ in true })
        await m.load()
        XCTAssertFalse(m.canTransfer(to: me))
        XCTAssertTrue(m.canTransfer(to: tablet))
        await m.transfer(to: tablet)
        XCTAssertEqual(d.transferredTo, ["t"])
        XCTAssertEqual(m.pendingTarget, "t")
        XCTAssertFalse(m.canTransfer(to: tablet))
        XCTAssertFalse(m.canLink)
    }

    /// F12: "Make admin" sends the root: the owner is asked first, with the
    /// reason that names it; a refusal sends nothing and shows nothing.
    func testTransferRequiresOwner() async {
        let d = FakeDevice()
        let me = MyDeviceInfo(id: "a", name: "a", issuedAt: 1, thisDevice: true, admin: true)
        let tablet = MyDeviceInfo(id: "t", name: "t", issuedAt: 2, thisDevice: false, admin: false)
        d.devicesList = [me, tablet]
        var reasons: [String] = []
        var allow = false
        let m = DevicesModel(core: CoreService(device: d, runner: DirectRunner()),
                             owner: { reasons.append($0); return allow })
        await m.load()
        await m.transfer(to: tablet)
        XCTAssertEqual(reasons, [SensitiveAction.transferAdmin.reason()])
        XCTAssertEqual(d.transferredTo, [])
        XCTAssertFalse(m.transferFailed)
        XCTAssertNil(m.pendingTarget)
        allow = true
        await m.transfer(to: tablet)
        XCTAssertEqual(d.transferredTo, ["t"])
    }

    func testNonAdminCannotTransfer() async {
        let d = FakeDevice()
        let tablet = MyDeviceInfo(id: "t", name: "t", issuedAt: 2, thisDevice: false, admin: true)
        d.devicesList = [MyDeviceInfo(id: "a", name: "a", issuedAt: 1, thisDevice: true, admin: false), tablet]
        let m = DevicesModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.load()
        XCTAssertFalse(m.canTransfer(to: tablet))
    }

    func testRemovedDeviceCannotLinkNorTransfer() async {
        let d = FakeDevice()
        let tablet = MyDeviceInfo(id: "t", name: "t", issuedAt: 2, thisDevice: false, admin: false)
        d.devicesList = [MyDeviceInfo(id: "a", name: "a", issuedAt: 1, thisDevice: true, admin: true), tablet]
        d.removedInfo = RemovedInfo(version: 9, at: 1)
        let m = DevicesModel(core: CoreService(device: d, runner: DirectRunner()))
        await m.load()
        XCTAssertTrue(m.removed)
        XCTAssertFalse(m.canLink)
        XCTAssertFalse(m.canTransfer(to: tablet))
    }

    func testRemovedDeviceCannotSend() async {
        let d = FakeDevice()
        d.removedInfo = RemovedInfo(version: 9, at: 1)
        let m = ConversationModel(contact: "c", core: CoreService(device: d, runner: DirectRunner()))
        await m.onAppear()
        m.draft = "hello"
        XCTAssertFalse(m.canSend)
    }
}

/// Counts the wipes a model asked for.
@MainActor
final class WipeRecorder {
    struct Failure: Error {}
    var count = 0
    /// Wipes that fail before one succeeds.
    var failures = 0
    func wipe(_ core: CoreService) async throws {
        if failures > 0 { failures -= 1; throw Failure() }
        count += 1
    }
}

@MainActor
final class DevicesModelTests: XCTestCase {
    private let me = MyDeviceInfo(id: "a", name: "iPhone", issuedAt: 1, thisDevice: true, admin: true)
    private let tablet = MyDeviceInfo(id: "t", name: "iPad", issuedAt: 2, thisDevice: false, admin: false)

    private func model(_ d: FakeDevice, owner: Bool = true, wipes: WipeRecorder = WipeRecorder()) -> DevicesModel {
        DevicesModel(core: CoreService(device: d, runner: DirectRunner()),
                     owner: { _ in owner }, wipe: { try await wipes.wipe($0) })
    }

    private var linkedMe: MyDeviceInfo { MyDeviceInfo(id: "t", name: "iPad", issuedAt: 2, thisDevice: true, admin: false) }

    /// A sync already in flight when `leave` queued the request reports the
    /// network up, yet the request has not left: no wipe.
    func testInFlightSyncIsNotEnoughToWipe() async throws {
        let d = FakeDevice()
        d.devicesList = [linkedMe]
        d.syncDelay = 0.3
        d.depositFails = true
        let core = CoreService(device: d, runner: DirectRunner())
        let wipes = WipeRecorder()
        let m = DevicesModel(core: core, owner: { _ in true }, wipe: { try await wipes.wipe($0) })
        await m.load()
        let inFlight = Task { await core.sync(reason: .timer) }
        try await Task.sleep(for: .milliseconds(50))
        await m.disconnect()
        _ = await inFlight.value
        XCTAssertEqual(d.leaveCalls, 1)
        XCTAssertEqual(wipes.count, 0)
        XCTAssertEqual(m.departure, .notSent)
    }

    /// Same, deposits working: the wipe waits for a sync started after `leave`.
    func testWipeWaitsForASyncAfterTheLeave() async throws {
        let d = FakeDevice()
        d.devicesList = [linkedMe]
        d.syncDelay = 0.3
        let core = CoreService(device: d, runner: DirectRunner())
        let wipes = WipeRecorder()
        let m = DevicesModel(core: core, owner: { _ in true }, wipe: { try await wipes.wipe($0) })
        await m.load()
        let inFlight = Task { await core.sync(reason: .timer) }
        try await Task.sleep(for: .milliseconds(50))
        await m.disconnect()
        _ = await inFlight.value
        XCTAssertEqual(d.syncCalls, 2)
        XCTAssertEqual(wipes.count, 1)
        XCTAssertEqual(m.departure, .wiped)
    }

    /// A read that fails (lock held by the extension) is no failed handover.
    func testHandOverKeepsWaitingWhenReadsFail() async {
        let d = FakeDevice()
        d.devicesList = [me, tablet]
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        await m.handOver(to: tablet)
        d.readError = BarkingError.Locked
        await m.pollHandover()
        XCTAssertEqual(m.departure, .handingOver(name: "iPad"))
        d.readError = nil
        d.leaveReadyValue = true
        await m.pollHandover()
        XCTAssertEqual(m.departure, .wiped)
    }

    /// The request expired before any node took it: never counted as sent,
    /// a new one is queued, and the wipe waits for that one.
    func testExpiredRequestIsQueuedAgainBeforeTheWipe() async {
        let d = FakeDevice()
        d.devicesList = [linkedMe]
        d.leaveReadyValue = true
        d.leaveExpired = true
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        XCTAssertEqual(d.leaveCalls, 1)
        XCTAssertEqual(wipes.count, 1)
        XCTAssertEqual(m.departure, .wiped)
    }

    /// Expired, and the new request cannot leave either: nothing erased.
    func testExpiredRequestThatCannotLeaveErasesNothing() async {
        let d = FakeDevice()
        d.devicesList = [linkedMe]
        d.leaveReadyValue = true
        d.leaveExpired = true
        d.depositFails = true
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        XCTAssertEqual(wipes.count, 0)
        XCTAssertEqual(m.departure, .notSent)
    }

    /// The root moved at the ack but no request could be sealed then: this
    /// device is no longer admin, so it asks to be removed itself.
    func testHandOverWithoutRequestLeavesAsALinkedDevice() async {
        let d = FakeDevice()
        d.devicesList = [me, tablet]
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        await m.handOver(to: tablet)
        d.transferExpired = true
        d.devicesList = [MyDeviceInfo(id: "a", name: "iPhone", issuedAt: 1, thisDevice: true, admin: false),
                         MyDeviceInfo(id: "t", name: "iPad", issuedAt: 2, thisDevice: false, admin: true)]
        await m.pollHandover()
        XCTAssertEqual(d.leaveCalls, 1)
        XCTAssertEqual(m.departure, .wiped)
        XCTAssertEqual(wipes.count, 1)
    }

    /// A wipe that fails is shown, never the welcome screen; retrying works.
    func testWipeFailureIsShownAndRetried() async {
        let d = FakeDevice()
        d.devicesList = [me]
        let wipes = WipeRecorder()
        wipes.failures = 1
        let m = model(d, wipes: wipes)
        await m.load()
        await m.disconnect()
        XCTAssertEqual(m.departure, .wipeFailed)
        await m.retryWipe()
        XCTAssertEqual(m.departure, .wiped)
        XCTAssertEqual(wipes.count, 1)
    }

    func testAdminSeesRemoveOnOthersAndDisconnectOnSelf() async {
        let d = FakeDevice()
        d.devicesList = [me, tablet]
        let admin = model(d)
        await admin.load()
        XCTAssertTrue(admin.canRemove(tablet))
        XCTAssertFalse(admin.canRemove(me))
        XCTAssertTrue(admin.canDisconnect(me))
        XCTAssertFalse(admin.canDisconnect(tablet))

        let linkedMe = MyDeviceInfo(id: "t", name: "iPad", issuedAt: 2, thisDevice: true, admin: false)
        let adminOther = MyDeviceInfo(id: "a", name: "iPhone", issuedAt: 1, thisDevice: false, admin: true)
        d.devicesList = [adminOther, linkedMe]
        let linked = model(d)
        await linked.load()
        XCTAssertFalse(linked.canRemove(adminOther))
        XCTAssertTrue(linked.canDisconnect(linkedMe))
    }

    func testDisconnectPlans() async {
        let d = FakeDevice()
        d.devicesList = [me]
        let m = model(d)
        await m.load()
        XCTAssertEqual(m.disconnectPlan, .erase)
        d.devicesList = [me, tablet]
        await m.load()
        XCTAssertEqual(m.disconnectPlan, .handOver(candidates: [tablet]))
        d.devicesList = [MyDeviceInfo(id: "t", name: "iPad", issuedAt: 2, thisDevice: true, admin: false),
                         MyDeviceInfo(id: "a", name: "iPhone", issuedAt: 1, thisDevice: false, admin: true)]
        await m.load()
        XCTAssertEqual(m.disconnectPlan, .leave)
    }

    func testRemoveNeedsTheOwner() async {
        let d = FakeDevice()
        d.devicesList = [me, tablet]
        let refused = model(d, owner: false)
        await refused.load()
        await refused.remove(tablet)
        XCTAssertEqual(d.removedIds, [])

        let m = model(d)
        await m.load()
        await m.remove(tablet)
        XCTAssertEqual(d.removedIds, ["t"])
        XCTAssertFalse(m.removeFailed)
    }

    func testLinkedLeaveWipesOnceSent() async {
        let d = FakeDevice()
        d.devicesList = [MyDeviceInfo(id: "t", name: "iPad", issuedAt: 2, thisDevice: true, admin: false)]
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        await m.disconnect()
        XCTAssertEqual(d.leaveCalls, 1)
        XCTAssertGreaterThanOrEqual(d.syncCalls, 1)
        XCTAssertEqual(wipes.count, 1)
        XCTAssertEqual(m.departure, .wiped)
    }

    func testLeaveOfflineErasesNothing() async {
        let d = FakeDevice()
        d.devicesList = [MyDeviceInfo(id: "t", name: "iPad", issuedAt: 2, thisDevice: true, admin: false)]
        d.summary = SyncSummary(itemsReceived: 0, sent: 0, newMessages: [], networkUp: false, error: nil)
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        await m.disconnect()
        XCTAssertEqual(m.departure, .notSent)
        XCTAssertEqual(wipes.count, 0)
        // Back online: the retry sends the request, then wipes.
        d.summary = SyncSummary(itemsReceived: 0, sent: 1, newMessages: [], networkUp: true, error: nil)
        await m.finishLeaving()
        XCTAssertEqual(wipes.count, 1)
        XCTAssertEqual(d.leaveCalls, 1)
    }

    func testDeclinedOwnerErasesNothing() async {
        let d = FakeDevice()
        d.devicesList = [me]
        let wipes = WipeRecorder()
        let m = model(d, owner: false, wipes: wipes)
        await m.load()
        await m.disconnect()
        XCTAssertEqual(wipes.count, 0)
        XCTAssertEqual(m.departure, .idle)
    }

    func testAdminAloneErases() async {
        let d = FakeDevice()
        d.devicesList = [me]
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        await m.disconnect()
        XCTAssertEqual(d.leaveCalls, 0)
        XCTAssertEqual(wipes.count, 1)
        XCTAssertEqual(m.departure, .wiped)
    }

    func testHandOverWipesWhenReady() async {
        let d = FakeDevice()
        d.devicesList = [me, tablet]
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        await m.handOver(to: tablet)
        XCTAssertEqual(d.leavingTo, ["t"])
        XCTAssertEqual(m.departure, .handingOver(name: "iPad"))
        await m.pollHandover()
        XCTAssertEqual(m.departure, .handingOver(name: "iPad"))
        XCTAssertEqual(wipes.count, 0)
        d.leaveReadyValue = true
        await m.pollHandover()
        XCTAssertEqual(m.departure, .wiped)
        XCTAssertEqual(wipes.count, 1)
    }

    /// Known core limit: an expired transfer never makes `leave_ready` true.
    func testHandOverFailsWhenTheTransferExpires() async {
        let d = FakeDevice()
        d.devicesList = [me, tablet]
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        await m.handOver(to: tablet)
        d.transferExpired = true
        await m.pollHandover()
        XCTAssertEqual(m.departure, .handoverFailed(name: "iPad"))
        XCTAssertEqual(wipes.count, 0)
        m.dismissDeparture()
        XCTAssertEqual(m.departure, .idle)
    }

    /// Killed after `leave`: the request is queued, the screen finishes it.
    func testLoadResumesAQueuedLeave() async {
        let d = FakeDevice()
        d.devicesList = [MyDeviceInfo(id: "t", name: "iPad", issuedAt: 2, thisDevice: true, admin: false)]
        d.leaveReadyValue = true
        let wipes = WipeRecorder()
        let m = model(d, wipes: wipes)
        await m.load()
        XCTAssertEqual(wipes.count, 1)
    }
}
