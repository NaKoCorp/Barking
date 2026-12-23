import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// "Disconnect this device" belongs to the app, not to its screen: what
/// follows the confirmation goes on when the person leaves the screen.
@MainActor
final class DepartureTests: XCTestCase {
    private struct Boom: Error {}

    private let admin = MyDeviceInfo(id: "a", name: "iPhone", issuedAt: 1, thisDevice: true, admin: true)
    private let tablet = MyDeviceInfo(id: "t", name: "iPad", issuedAt: 2, thisDevice: false, admin: false)
    private let linked = MyDeviceInfo(id: "a", name: "iPhone", issuedAt: 1, thisDevice: true, admin: false)

    /// What the app keeps between two launches.
    private var defaults: UserDefaults!
    private var suite = ""

    override func setUp() async throws {
        startWithoutPhrase()
        suite = "test.\(UUID())"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
    }

    override func tearDown() async throws { defaults.removePersistentDomain(forName: suite) }

    /// An erase the test ends when it wants.
    @MainActor
    private final class Erase {
        private(set) var runs = 0
        private(set) var closing: [CoreService?] = []
        var fails = false
        private var waiting: CheckedContinuation<Void, Never>?
        var holds = false

        func run(_ core: CoreService?) async throws {
            runs += 1
            closing.append(core)
            if holds { await withCheckedContinuation { waiting = $0 } }
            if fails { throw Boom() }
        }

        func go() {
            waiting?.resume()
            waiting = nil
        }

        var held: Bool { waiting != nil }
    }

    private func setUp(_ device: FakeDevice) -> (AppRouter, CoreService, DevicesModel, Erase) {
        let core = CoreService(device: device, runner: DirectRunner())
        let router = AppRouter(start: .ready(core))
        let erase = Erase()
        let model = DevicesModel(core: core, router: router, owner: { _ in true }, erase: { try await erase.run($0) },
                                 defaults: defaults)
        return (router, core, model, erase)
    }

    private func isOnWelcome(_ router: AppRouter) -> Bool {
        if case .onboarding = router.state { true } else { false }
    }

    private func until(_ failure: String, line: UInt = #line, _ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while !condition() {
            if Date() > deadline { return XCTFail(failure, line: line) }
            try await Task.sleep(for: .seconds(0.05))
        }
    }

    private func window(_ view: some View, _ router: AppRouter) throws -> UIWindow {
        _ = AccessibilityProbe.host(EmptyView())
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = UIWindow(windowScene: try XCTUnwrap(scenes.first))
        let settings = AppSettings(defaults: try XCTUnwrap(UserDefaults(suiteName: "test.\(UUID())")))
        window.frame = CGRect(x: 0, y: 0, width: 375, height: 844)
        window.rootViewController = UIHostingController(rootView: view
            .environment(router).environment(settings).environment(\.locale, Locale(identifier: "en_US")))
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        return window
    }

    /// No screen anywhere in these: the app goes to the welcome screen all the same.
    func testTheAdministratorAloneEndsOnWelcome() async {
        let device = FakeDevice()
        device.devicesList = [admin]
        let (router, core, model, erase) = setUp(device)
        await model.load()
        await model.disconnect()
        XCTAssertTrue(isOnWelcome(router))
        XCTAssertEqual(erase.runs, 1)
        XCTAssertTrue(erase.closing.first.flatMap { $0 } === core)
    }

    func testAnOrdinaryDeviceEndsOnWelcome() async {
        let device = FakeDevice()
        device.devicesList = [linked]
        let (router, _, model, erase) = setUp(device)
        await model.load()
        await model.disconnect()
        XCTAssertEqual(device.leaveCalls, 1)
        XCTAssertTrue(isOnWelcome(router))
        XCTAssertEqual(erase.runs, 1)
    }

    /// The handover waits for the other device: the tabs follow it, whatever
    /// screen they show (here Chats).
    func testAHandoverEndsOnWelcomeFromTheTabs() async throws {
        let device = FakeDevice()
        device.devicesList = [admin, tablet]
        let (router, core, model, erase) = setUp(device)
        await model.load()
        await model.handOver(to: tablet)
        XCTAssertEqual(model.departure, .handingOver(name: "iPad"))
        let tabs = MainTabView(core: core, focus: AudioFocus(), router: router, devices: model)
        let window = try window(tabs.environment(LockController(lock: AppLock(defaults: UserDefaults(suiteName: "test.\(UUID())")!)))
            .environment(RootController()), router)
        defer { window.isHidden = true }
        XCTAssertFalse(isOnWelcome(router))
        device.leaveReadyValue = true
        _ = await core.sync(reason: .timer)
        try await until("the handover was not followed") { isOnWelcome(router) }
        XCTAssertEqual(erase.runs, 1)
    }

    /// While it erases, nothing starts a second one, from any of the ways in.
    func testOneEraseAtATime() async throws {
        let device = FakeDevice()
        device.devicesList = [admin]
        let (router, _, model, erase) = setUp(device)
        erase.holds = true
        await model.load()
        let leaving = Task { await model.disconnect() }
        try await until("no erase") { erase.held }
        XCTAssertEqual(model.departure, .erasing)
        XCTAssertFalse(model.canDisconnect(admin))
        await model.disconnect()
        await model.load()
        // "Erase Barking" and "Reset this device" join the one under way.
        var second = false
        let other = Task { try await router.eraseAndRestart { _ in second = true } }
        await Task.yield()
        XCTAssertFalse(isOnWelcome(router))
        erase.go()
        await leaving.value
        try await other.value
        XCTAssertFalse(second)
        XCTAssertEqual(erase.runs, 1)
        XCTAssertTrue(isOnWelcome(router))
    }

    /// Two taps on "Try again" send the request again, and erase, once.
    func testTwoRetriesEraseOnce() async throws {
        let device = FakeDevice()
        device.devicesList = [linked]
        device.depositFails = true
        let (_, _, model, erase) = setUp(device)
        await model.load()
        await model.disconnect()
        XCTAssertEqual(model.departure, .notSent)
        device.depositFails = false
        // Each retry would queue a request of its own for the expired one.
        device.leaveExpired = true
        let before = (syncs: device.syncCalls, leaves: device.leaveCalls)
        async let one: Void = model.finishLeaving()
        async let two: Void = model.finishLeaving()
        _ = await (one, two)
        XCTAssertEqual(device.syncCalls - before.syncs, 2, "one for the old request, one for the new")
        XCTAssertEqual(device.leaveCalls - before.leaves, 1)
        XCTAssertEqual(erase.runs, 1)
        XCTAssertEqual(model.departure, .wiped)
    }

    /// Erased from elsewhere meanwhile, and a new identity made: not that one.
    func testItNeverErasesAnotherIdentity() async {
        let device = FakeDevice()
        device.devicesList = [admin]
        let (router, _, model, erase) = setUp(device)
        await model.load()
        router.becomeReady(core: CoreService(device: FakeDevice(), runner: DirectRunner()))
        await model.disconnect()
        XCTAssertEqual(erase.runs, 0)
        XCTAssertFalse(isOnWelcome(router))
    }

    /// The erase failed with the screen gone: Chats, Settings and Linked
    /// devices, opened after that, say so, and "Try again" ends it.
    func testAFailedEraseIsSaidOnTheThreeScreens() async throws {
        for screen in ["chats", "settings", "devices"] {
            let device = FakeDevice()
            device.devicesList = [admin]
            // Its own removal is not told as news.
            device.removedInfo = nil
            let (router, core, model, erase) = setUp(device)
            let removal = RemovalWatch(core: core)
            await model.load()
            erase.fails = true
            await model.disconnect()
            await core.close()
            XCTAssertEqual(model.departure, .wipeFailed)
            XCTAssertFalse(isOnWelcome(router))
            let view: AnyView = switch screen {
            case "chats": AnyView(ChatsView(core: core, patience: .zero))
            case "settings": AnyView(SettingsView(core: core))
            default: AnyView(NavigationStack { DevicesView(core: core) })
            }
            let window = try window(view.environment(removal).environment(model), router)
            defer { window.isHidden = true }
            try await until(screen) { AccessibilityProbe.find("Try again", in: window) != nil }
            XCTAssertEqual(model.count, 1, "the closed core emptied the list")
            erase.fails = false
            _ = try XCTUnwrap(AccessibilityProbe.find("Try again", in: window)).accessibilityActivate()
            try await until("\(screen): not erased") { isOnWelcome(router) }
        }
    }

    /// What a screen said about a refused request goes with the visit.
    func testAnOldRefusalIsNotShownAtTheNextVisit() async {
        let device = FakeDevice()
        device.devicesList = [admin, tablet]
        device.removeError = Boom()
        let (_, _, model, _) = setUp(device)
        await model.load()
        await model.remove(tablet)
        XCTAssertTrue(model.removeFailed)
        await model.opened()
        XCTAssertFalse(model.removeFailed)
    }

    // MARK: Followed from the tabs

    /// The tabs alone, on Chats.
    private func tabs(_ router: AppRouter, _ core: CoreService, _ model: DevicesModel) throws -> UIWindow {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "test.\(UUID())"))
        return try window(MainTabView(core: core, focus: AudioFocus(), router: router, devices: model)
            .environment(LockController(lock: AppLock(defaults: defaults))).environment(RootController()), router)
    }

    /// The app killed after the request was queued: the next launch ends it,
    /// without Linked devices being opened.
    func testAQueuedRequestIsResumedAtLaunch() async throws {
        let device = FakeDevice()
        device.devicesList = [linked]
        device.leaveReadyValue = true
        let (router, core, model, erase) = setUp(device)
        let window = try tabs(router, core, model)
        defer { window.isHidden = true }
        try await until("not resumed") { isOnWelcome(router) }
        XCTAssertEqual(erase.runs, 1)
    }

    /// The ack of a handover comes with an ordinary sync, long after the launch.
    func testARequestQueuedByASyncIsResumed() async throws {
        let device = FakeDevice()
        device.devicesList = [admin, tablet]
        let (router, core, model, erase) = setUp(device)
        let window = try tabs(router, core, model)
        defer { window.isHidden = true }
        try await Task.sleep(for: .seconds(1))
        XCTAssertFalse(isOnWelcome(router))
        device.leaveReadyValue = true
        _ = await core.sync(reason: .timer)
        try await until("not resumed") { isOnWelcome(router) }
        XCTAssertEqual(erase.runs, 1)
    }

    /// Not sent, then sent by an ordinary sync: it ends by itself.
    func testARequestSentLaterEndsByItself() async throws {
        let device = FakeDevice()
        device.devicesList = [linked]
        device.depositFails = true
        let (router, core, model, erase) = setUp(device)
        await model.load()
        await model.disconnect()
        XCTAssertEqual(model.departure, .notSent)
        let window = try tabs(router, core, model)
        defer { window.isHidden = true }
        device.depositFails = false
        _ = await core.sync(reason: .timer)
        try await until("never ended") { isOnWelcome(router) }
        XCTAssertEqual(erase.runs, 1)
    }

    /// Killed while the root key was on its way: the next launch says the
    /// handover goes on, then ends it, or says it did not finish.
    func testAHandoverIsStillToldAfterARelaunch() async throws {
        for expires in [false, true] {
            let device = FakeDevice()
            device.devicesList = [admin, tablet]
            let (_, _, before, _) = setUp(device)
            await before.load()
            await before.handOver(to: tablet)
            let (router, core, model, erase) = setUp(device)
            let window = try tabs(router, core, model)
            defer { window.isHidden = true }
            try await until("not told") { model.departure == .handingOver(name: "iPad") }
            if expires { device.transferExpired = true } else { device.leaveReadyValue = true }
            _ = await core.sync(reason: .timer)
            try await until("not ended") { expires ? model.departure == .handoverFailed(name: "iPad") : isOnWelcome(router) }
            XCTAssertEqual(erase.runs, expires ? 0 : 1)
            XCTAssertNil(defaults.string(forKey: DevicesModel.handoverKey))
        }
    }

    /// A request that cannot leave: a look after each sync, never a sync of
    /// its own, or each would bring the next.
    func testARequestThatCannotLeaveCausesNoSync() async throws {
        for expired in [false, true] {
            let device = FakeDevice()
            device.devicesList = [linked]
            device.leaveReadyValue = true
            device.depositFails = true
            let (_, core, model, erase) = setUp(device)
            let watching = Task { await model.watch() }
            defer { watching.cancel() }
            try await until("not tried") { model.departure == .notSent }
            // Its own syncs have been heard of by then.
            try await Task.sleep(for: .seconds(0.5))
            XCTAssertLessThanOrEqual(device.syncCalls, 2)
            if expired { device.leaveExpired = true }
            let before = (syncs: device.syncCalls, leaves: device.leaveCalls)
            for _ in 0..<3 {
                _ = await core.sync(reason: .timer)
                try await Task.sleep(for: .seconds(0.3))
            }
            XCTAssertEqual(device.syncCalls - before.syncs, 3, "only the three asked for here")
            XCTAssertEqual(device.leaveCalls - before.leaves, expired ? 1 : 0)
            XCTAssertEqual(model.departure, .notSent)
            XCTAssertEqual(erase.runs, 0)
        }
    }

    /// The same, asked for after an erase that failed.
    func testADepartureAfterAFailedEraseOffersTheErase() async throws {
        let device = FakeDevice()
        device.devicesList = [linked]
        let (router, core, model, _) = setUp(device)
        await model.load()
        let window = try tabs(router, core, model)
        defer { window.isHidden = true }
        try? await router.eraseAndRestart { core in
            await core?.close()
            throw Boom()
        }
        // The tabs have seen the erase fail before the departure starts.
        try await Task.sleep(for: .seconds(0.5))
        XCTAssertEqual(model.departure, .idle)
        await model.disconnect()
        try await until("not an erase that failed") { model.departure == .wipeFailed }
    }

    /// "Erase Barking" while the request is sent, or waits to be, and it
    /// fails: the core is closed, so the row never says that nothing was
    /// erased.
    func testAFailedEraseFromElsewhereIsSaidAsOne() async throws {
        for sending in [true, false] {
            let device = FakeDevice()
            device.devicesList = [linked]
            device.depositFails = true
            let (router, core, model, _) = setUp(device)
            await model.load()
            await model.disconnect()
            XCTAssertEqual(model.departure, .notSent)
            let window = try tabs(router, core, model)
            defer { window.isHidden = true }
            try await Task.sleep(for: .seconds(0.5))
            var retry: Task<Void, Never>?
            if sending {
                device.syncDelay = 0.5
                retry = Task { await model.finishLeaving() }
                try await until("not sending") { model.departure == .sending }
            }
            do {
                try await router.eraseAndRestart { core in
                    await core?.close()
                    throw Boom()
                }
                XCTFail("it did not fail")
            } catch {}
            await retry?.value
            try await until("not an erase that failed, sending: \(sending)") { model.departure == .wipeFailed }
            await model.retryWipe()
            XCTAssertTrue(isOnWelcome(router))
        }
    }

    /// Chats and Settings say where a departure stands, as Linked devices does.
    func testChatsAndSettingsSayWhereItStands() async throws {
        let states: [(String, String?, (FakeDevice, DevicesModel) async -> Void)] = [
            ("Something went wrong. Your data is safe.", "OK", { device, model in
                device.devicesList = [self.linked]
                device.leaveError = Boom()
                await model.load()
                await model.disconnect()
            }),
            ("Handing over to iPad…", nil, { _, model in await model.handOver(to: self.tablet) }),
            ("The handover to iPad did not finish. Nothing was erased: this device is still your admin.", "OK", { device, model in
                await model.handOver(to: self.tablet)
                device.transferExpired = true
                await model.pollHandover()
            }),
            ("The request has not left this iPhone yet. Nothing was erased: try again.", "Try again", { device, model in
                device.devicesList = [self.linked]
                device.depositFails = true
                await model.load()
                await model.disconnect()
            }),
        ]
        for (text, button, reach) in states {
            let device = FakeDevice()
            device.devicesList = [admin, tablet]
            let (router, core, model, _) = setUp(device)
            await model.load()
            await reach(device, model)
            for view in [AnyView(ChatsView(core: core, patience: .zero)), AnyView(SettingsView(core: core))] {
                let window = try window(view.environment(RemovalWatch(core: core)).environment(model), router)
                defer { window.isHidden = true }
                try await until(text) { AccessibilityProbe.find(text, in: window) != nil }
                if let button { XCTAssertNotNil(AccessibilityProbe.find(button, in: window), "\(text): \(button)") }
            }
        }
    }

    /// A new identity never runs what the erased one left for its add sheet.
    func testAnEraseForgetsTheWorkOfTheAddSheet() {
        let router = AppRouter(start: .onboarding)
        router.deferUntilAddSheetCloses { XCTFail("the erased identity's work ran") }
        router.restartOnboarding()
        XCTAssertFalse(router.awaitsAddSheet)
        router.addSheetClosed()
    }

    /// Nor do the words of the erased identity stay in memory, for the next.
    func testAnEraseForgetsThePhrase() {
        PhraseMemory.shared.phrase = ["one"]
        AppRouter(start: .onboarding).restartOnboarding()
        XCTAssertTrue(PhraseMemory.shared.phrase == nil)
    }
}
