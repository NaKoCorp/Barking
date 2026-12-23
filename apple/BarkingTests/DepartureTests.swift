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
        let model = DevicesModel(core: core, router: router, owner: { _ in true }, erase: { try await erase.run($0) })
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
        async let one: Void = model.finishLeaving()
        async let two: Void = model.finishLeaving()
        _ = await (one, two)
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
}
