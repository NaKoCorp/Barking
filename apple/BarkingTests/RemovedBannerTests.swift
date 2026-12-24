import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// A device removed from the account is told so, on the three screens.
@MainActor
final class RemovedBannerTests: XCTestCase {
    private struct Boom: Error {}
    private let told = "This device was removed from your account"

    override func setUp() async throws { startWithoutPhrase() }

    private func removed() -> FakeDevice {
        let device = FakeDevice()
        device.removedInfo = RemovedInfo(version: 9, at: 1)
        return device
    }

    // MARK: The watch

    func testItFollowsTheAccount() async {
        let device = FakeDevice()
        let removal = RemovalWatch(core: CoreService(device: device, runner: DirectRunner()))
        XCTAssertFalse(removal.answered)
        await removal.load()
        XCTAssertTrue(removal.answered)
        XCTAssertFalse(removal.removed)
        device.removedInfo = RemovedInfo(version: 9, at: 1)
        await removal.load()
        XCTAssertTrue(removal.removed)
    }

    /// The device list that removes it comes with a sync.
    func testASyncTellsIt() async throws {
        let device = FakeDevice()
        let core = CoreService(device: device, runner: DirectRunner())
        let removal = RemovalWatch(core: core)
        let watching = Task { await removal.watch() }
        defer { watching.cancel() }
        try await until("no first read") { removal.answered }
        device.removedInfo = RemovedInfo(version: 9, at: 1)
        // Until the watch listens, a sync's news can pass before it.
        let deadline = Date().addingTimeInterval(30)
        while !removal.removed, Date() < deadline {
            _ = await core.sync(reason: .pull)
            await Task.yield()
        }
        XCTAssertTrue(removal.removed)
    }

    func testAnErrorKeepsTheLastValue() async {
        let device = removed()
        let core = CoreService(device: device, runner: DirectRunner())
        let removal = RemovalWatch(core: core)
        let devices = DevicesModel(core: core)
        device.removedError = BarkingError.Storage(detail: "busy")
        await removal.load()
        XCTAssertFalse(removal.answered, "an error is not an answer")
        XCTAssertFalse(removal.removed)
        device.removedError = nil
        await removal.load()
        await devices.load()
        device.removedError = BarkingError.Storage(detail: "busy")
        await removal.load()
        await devices.load()
        XCTAssertTrue(removal.removed)
        XCTAssertTrue(devices.removed)
    }

    /// The core is closed by then: nothing can be read any more.
    func testItSurvivesAFailedErase() async {
        let core = CoreService(device: removed(), runner: DirectRunner())
        let removal = RemovalWatch(core: core)
        await removal.load()
        await removal.reset {
            await core.close()
            throw Boom()
        }
        await removal.load()
        XCTAssertTrue(removal.removed)
        XCTAssertTrue(removal.wipeFailed)
        var again = 0
        await removal.reset { again += 1 }
        XCTAssertEqual(again, 1, "it can be tried again")
    }

    func testOneEraseAtATime() async {
        let removal = RemovalWatch(core: CoreService(device: removed(), runner: DirectRunner()))
        var second = false
        await removal.reset { await removal.reset { second = true } }
        XCTAssertFalse(second)
    }

    // MARK: The three screens

    private enum Screen: String, CaseIterable { case chats, settings, devices }

    @ViewBuilder private func view(_ screen: Screen, _ core: CoreService) -> some View {
        switch screen {
        case .chats: ChatsView(core: core, patience: .zero)
        case .settings: SettingsView(core: core)
        case .devices: NavigationStack { DevicesView(core: core) }
        }
    }

    /// What each screen shows first when there is nothing to tell.
    private func first(_ screen: Screen) -> String {
        switch screen {
        case .chats: "No chats yet"
        case .settings: "Appearance"
        case .devices: "One identity on several devices."
        }
    }

    private func show(_ screen: Screen, _ core: CoreService, _ removal: RemovalWatch) throws -> UIWindow {
        try window(view(screen, core).environment(removal).environment(DevicesModel(core: core)))
    }

    private func window(_ view: some View) throws -> UIWindow {
        // The probe also switches accessibility on for the process.
        _ = AccessibilityProbe.host(EmptyView())
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = UIWindow(windowScene: try XCTUnwrap(scenes.first))
        let settings = AppSettings(defaults: try XCTUnwrap(UserDefaults(suiteName: "test.\(UUID())")))
        window.frame = CGRect(x: 0, y: 0, width: 375, height: 844)
        window.rootViewController = UIHostingController(rootView: view
            .environment(AppRouter(start: .onboarding)).environment(settings).environment(\.locale, Locale(identifier: "en_US")))
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        return window
    }

    private func until(_ failure: String, file: StaticString = #filePath, line: UInt = #line, _ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while !condition() {
            if Date() > deadline { return XCTFail(failure, file: file, line: line) }
            try await Task.sleep(for: .seconds(0.05))
        }
    }

    /// The first element whose label begins with `text`.
    private func element(_ text: String, in o: NSObject) -> NSObject? {
        if o.isAccessibilityElement { return o.accessibilityLabel?.hasPrefix(text) == true ? o : nil }
        let count = o.accessibilityElementCount()
        if count != NSNotFound, count > 0 {
            for i in 0..<count {
                if let child = o.accessibilityElement(at: i) as? NSObject, let hit = element(text, in: child) { return hit }
            }
            return nil
        }
        guard let view = o as? UIView else { return nil }
        return view.subviews.lazy.compactMap { self.element(text, in: $0) }.first
    }

    func testTheThreeScreensTellIt() async throws {
        for screen in Screen.allCases {
            let core = CoreService(device: removed(), runner: DirectRunner())
            let removal = RemovalWatch(core: core)
            await removal.load()
            let window = try show(screen, core, removal)
            defer { window.isHidden = true }
            try await until("\(screen)") { self.element(self.told, in: window) != nil }
            try await until("\(screen)'s own content") { self.element(self.first(screen), in: window) != nil }
            XCTAssertNotNil(element("Reset this device", in: window), screen.rawValue)
            let banner = try XCTUnwrap(element(told, in: window)).accessibilityFrame
            let next = try XCTUnwrap(element(first(screen), in: window)).accessibilityFrame
            XCTAssertLessThan(banner.maxY, next.minY, screen.rawValue)
        }
    }

    /// The core is closed and the erase failed: each screen, opened after
    /// that, still says so and offers to try again.
    func testTheThreeScreensOfferToTryAgain() async throws {
        let core = CoreService(device: removed(), runner: DirectRunner())
        let removal = RemovalWatch(core: core)
        await removal.load()
        await removal.reset {
            await core.close()
            throw Boom()
        }
        for screen in Screen.allCases {
            let window = try show(screen, core, removal)
            defer { window.isHidden = true }
            try await until("\(screen)") { self.element(self.told, in: window) != nil }
            XCTAssertNotNil(element("Barking could not erase everything", in: window), screen.rawValue)
            XCTAssertNotNil(element("Try again", in: window), screen.rawValue)
        }
    }

    /// Nothing to tell: the screens start as if the banner did not exist.
    func testItLeavesNoGap() async throws {
        let core = CoreService(device: FakeDevice(), runner: DirectRunner())
        let removal = RemovalWatch(core: core)
        await removal.load()

        let bare = try window(NavigationStack {
            Text(verbatim: "Bare").font(.bBody).barkingScreen().navigationTitle(Text("Linked devices"))
        })
        defer { bare.isHidden = true }
        try await until("bare") { self.element("Bare", in: bare) != nil }
        let top = try XCTUnwrap(element("Bare", in: bare)).accessibilityFrame.minY
        let devices = try show(.devices, core, removal)
        defer { devices.isHidden = true }
        try await until("devices") { self.element(self.first(.devices), in: devices) != nil }
        XCTAssertNil(element(told, in: devices))
        XCTAssertEqual(try XCTUnwrap(element(first(.devices), in: devices)).accessibilityFrame.minY, top, accuracy: 1)

        let settings = try show(.settings, core, removal)
        defer { settings.isHidden = true }
        try await until("settings") { self.element(self.first(.settings), in: settings) != nil }
        let label = try XCTUnwrap(element(first(.settings), in: settings)).accessibilityFrame.minY
        let reference = try window(NavigationStack {
            SectionLabel("Appearance").barkingScreen(tabRoot: true).navigationTitle(Text("Settings"))
        })
        defer { reference.isHidden = true }
        try await until("reference") { self.element("Appearance", in: reference) != nil }
        let alone = try XCTUnwrap(element("Appearance", in: reference)).accessibilityFrame.minY
        XCTAssertEqual(label, alone, accuracy: 1)

        let chats = try show(.chats, core, removal)
        defer { chats.isHidden = true }
        try await until("chats") { self.element(self.first(.chats), in: chats) != nil }
        let list = try XCTUnwrap(collection(in: chats))
        let row = try XCTUnwrap(list.visibleCells.min { $0.frame.minY < $1.frame.minY })
        XCTAssertNotNil(element(first(.chats), in: row), "an empty row above the empty state")
    }

    private func collection(in view: UIView) -> UICollectionView? {
        (view as? UICollectionView) ?? view.subviews.lazy.compactMap { self.collection(in: $0) }.first
    }

    // MARK: Leaving by itself

    /// Its own departure ends in the same removal: no banner before its wipe.
    func testADeviceThatLeavesIsNotTold() async throws {
        let device = removed()
        device.devicesList = [MyDeviceInfo(id: "a", name: "iPhone", issuedAt: 1, thisDevice: true, admin: false)]
        let core = CoreService(device: device, runner: DirectRunner())
        var during: Bool?
        var model: DevicesModel!
        model = DevicesModel(core: core, owner: { _ in true }, wipe: { _ in
            during = await model.erasesItself
            throw Boom()
        })
        XCTAssertFalse(model.erasesItself)
        await model.load()
        await model.disconnect()
        XCTAssertEqual(during, true)
        XCTAssertEqual(model.departure, .wipeFailed)
        XCTAssertTrue(model.erasesItself, "its own row says it and tries again")
    }
}
