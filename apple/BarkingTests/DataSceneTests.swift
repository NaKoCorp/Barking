import SwiftUI
import UIKit
import UserNotifications
import XCTest
@testable import Barking
@testable import BarkingKit

/// The small scenes at the head of the screens where data is explained:
/// when each is drawn, that its story is told once per opening of the app,
/// and that nothing under it moves when it goes.
@MainActor
final class DataSceneTests: XCTestCase {
    private static let ids = ["wake-up", "contacts-copy", "same-code", "media-direct", "invitation"]
    private let en = Locale(identifier: "en_US")
    private let fr = Locale(identifier: "fr_FR")
    private let contact = "zab2-2ccf-kzfa-fsms-5gfi"

    private func core(_ d: FakeDevice) -> CoreService { CoreService(device: d, runner: DirectRunner()) }

    // MARK: When: Notifications

    private func notifications(_ status: UNAuthorizationStatus, relay: String = "relay.local",
                               _ d: FakeDevice = FakeDevice()) -> NotificationsModel {
        let push = PushToken()
        push.info = ["BarkingRelayHost": relay]
        push.authorization = { status }
        return NotificationsModel(core: core(d), push: push)
    }

    func testWakeUpNeedsARelayAndThePermission() async {
        for (status, drawn) in [(UNAuthorizationStatus.authorized, true), (.notDetermined, true), (.denied, false)] {
            let m = notifications(status)
            XCTAssertNil(m.drawsScene, "the permission was not read")
            await m.load()
            XCTAssertEqual(m.drawsScene, drawn, "\(status.rawValue)")
        }
        let none = notifications(.authorized, relay: "")
        XCTAssertEqual(none.drawsScene, false, "no relay in this build: known at once")
        await none.load()
        XCTAssertEqual(none.drawsScene, false)
    }

    /// The switch changes nothing: the scene says what happens when it is on.
    func testWakeUpStaysWithTheSwitchOff() async {
        let d = FakeDevice()
        let m = notifications(.authorized, d)
        await m.load()
        await m.setInstant(false)
        XCTAssertEqual(m.state, .off)
        XCTAssertEqual(m.drawsScene, true)
    }

    // MARK: When: Contacts backup

    private func backup(_ change: (inout BackupStatus) -> Void) async -> BackupModel {
        let d = FakeDevice()
        change(&d.backup)
        let m = BackupModel(core: core(d), owner: { true })
        await m.load()
        return m
    }

    func testContactsCopyOnlyBeforeTheBackupIsOn() async {
        XCTAssertFalse(BackupModel(core: core(FakeDevice())).drawsScene, "loading")
        let off = await backup { _ in }
        XCTAssertEqual(off.phase, .off)
        XCTAssertTrue(off.drawsScene)
        let on = await backup { $0.enabled = true }
        XCTAssertFalse(on.drawsScene)
        let linked = await backup { $0.isAdmin = false }
        XCTAssertFalse(linked.drawsScene)
        let pending = await backup { $0.restorePending = true }
        XCTAssertFalse(pending.drawsScene)
        for reached: UInt32 in [0, 3] {
            let erasing = await backup { $0.erase = EraseSummary(reached: reached, expected: 5, done: false) }
            XCTAssertEqual(erasing.phase, .off)
            XCTAssertFalse(erasing.drawsScene, "an erase is pending: \(reached) nodes reached")
        }
    }

    // MARK: When: Safety code

    private func safety(_ d: FakeDevice, verified: Bool = false, known: Bool? = nil) -> ContactModel {
        d.contactList = [Contact(fingerprint: contact, alias: nil, displayName: "Maya", verified: verified, inviteLine: .none)]
        return ContactModel(contact: contact, core: core(d), verified: known)
    }

    func testSameCodeOnlyBeforeAnAnswer() async {
        let m = safety(FakeDevice())
        XCTAssertNil(m.drawsScene(after: nil), "the contact was not read")
        await m.load()
        XCTAssertEqual(m.drawsScene(after: nil), true)
        XCTAssertEqual(m.drawsScene(after: .sent), true)
        XCTAssertEqual(m.drawsScene(after: .tooSoon(retryAt: 1)), true)
        for refused in [AddContactModel.InviteResult.staleCard, .tooLarge, .failed] {
            XCTAssertEqual(m.drawsScene(after: refused), false, "a banner is right under it")
        }
        m.mismatch()
        XCTAssertEqual(m.drawsScene(after: nil), false)
    }

    func testSameCodeGoesOnceVerified() async {
        let m = safety(FakeDevice(), verified: true)
        await m.load()
        XCTAssertEqual(m.drawsScene(after: nil), false)
        let fresh = safety(FakeDevice())
        await fresh.load()
        await fresh.match()
        // The page closes by itself: not drawn, and nothing moves until then.
        XCTAssertNil(fresh.drawsScene(after: nil))
        await fresh.undo()
        XCTAssertEqual(fresh.drawsScene(after: nil), true)
    }

    /// The list and the conversation know it already: the page opens right.
    func testSameCodeTakesWhatIsKnown() {
        XCTAssertEqual(safety(FakeDevice(), known: true).drawsScene(after: nil), false)
        XCTAssertEqual(safety(FakeDevice(), known: false).drawsScene(after: nil), true)
    }

    func testSameCodeOfAContactThatCannotBeRead() async {
        let d = FakeDevice()
        let m = safety(d)
        d.contactsError = NSError(domain: "test", code: 1)
        await m.load()
        XCTAssertEqual(m.drawsScene(after: nil), false, "it may be verified")
    }

    // MARK: When: Media

    func testMediaDirectNeedsTheProvider() async {
        let d = FakeDevice()
        let m = MediaSettingsModel(core: core(d))
        XCTAssertNil(m.drawsScene, "the provider was not read")
        await m.load()
        XCTAssertNotNil(m.provider)
        XCTAssertEqual(m.drawsScene, true)
        await m.disable()
        XCTAssertEqual(m.drawsScene, true, "the switch changes nothing")

        let closed = core(d)
        await closed.close()
        let unknown = MediaSettingsModel(core: closed)
        await unknown.load()
        XCTAssertNil(unknown.provider)
        XCTAssertEqual(unknown.drawsScene, false)
    }

    // MARK: When: Invitation

    private func invitation(_ d: FakeDevice, clash: Bool = false) -> RequestModel {
        d.requestList = [ContactRequestInfo(fingerprint: contact, displayName: "Léa", firstSeen: 1_000, lastSeen: 2_000,
                                            inviteCount: 1, pendingMessages: 0, hidden: false, unseen: false, nameClash: clash)]
        return RequestModel(fingerprint: contact, core: core(d))
    }

    func testInvitationNeverWithAWarning() async {
        let m = invitation(FakeDevice())
        XCTAssertNil(m.drawsScene, "the request was not read")
        await m.load()
        XCTAssertEqual(m.drawsScene, true)
        let clash = invitation(FakeDevice(), clash: true)
        await clash.load()
        XCTAssertEqual(clash.drawsScene, false)
        for error in [BarkingError.StaleCard, .DeviceTaken(name: "Bob", fingerprint: "b0b")] {
            let d = FakeDevice()
            let refused = invitation(d)
            await refused.load()
            d.acceptError = error
            _ = await refused.accept(alias: "")
            XCTAssertNotNil(refused.error)
            XCTAssertEqual(refused.drawsScene, false, "\(error)")
        }
    }

    // MARK: Where

    /// Five screens and no other: above all not the sheet that asks for the
    /// media service's consent.
    func testFiveScreensHaveAScene() throws {
        let features = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Barking/Features")
        guard let walker = FileManager.default.enumerator(at: features, includingPropertiesForKeys: nil) else {
            throw XCTSkip("sources not readable at \(features.path)")
        }
        var found: [String: String] = [:]
        for case let file as URL in walker where file.pathExtension == "swift" {
            let text = try String(contentsOf: file, encoding: .utf8)
            for id in Self.ids where text.contains("DataScene(\"\(id)\"") { found[id, default: ""] += file.lastPathComponent }
        }
        XCTAssertEqual(found, ["wake-up": "NotificationsView.swift", "contacts-copy": "BackupView.swift",
                               "same-code": "SafetyCodeView.swift", "media-direct": "MediaSettingsView.swift",
                               "invitation": "RequestView.swift"])
    }

    // MARK: Its room

    /// A scene as the screens place it: right above what follows.
    private struct Page: View {
        let id: String
        let shown: Bool?
        var memory = DataSceneMemory()
        var body: some View {
            VStack(spacing: 0) {
                DataScene(id, shown: shown, memory: memory)
                Text(verbatim: "under it").frame(height: 40)
            }
        }
    }

    private func height(_ id: String, _ shown: Bool?, _ size: DynamicTypeSize = .large, _ locale: Locale, width: CGFloat) -> CGFloat {
        let page = Page(id: id, shown: shown).dynamicTypeSize(size).environment(\.locale, locale).frame(width: width)
        return UIHostingController(rootView: page).sizeThatFits(in: CGSize(width: 1000, height: 1000)).height
    }

    /// All its room or none, at every text size: never a gap.
    func testARoomOrNoGap() throws {
        let room = 23 * DotSky.pitch + Space.s4
        for id in Self.ids {
            for locale in [en, fr] {
                XCTAssertEqual(height(id, true, locale, width: 335), 40 + room, id)
                XCTAssertEqual(height(id, nil, locale, width: 335), 40 + room, "\(id): its room is kept until it is known")
                XCTAssertEqual(height(id, false, locale, width: 335), 40, id)
                XCTAssertEqual(height(id, true, .accessibility1, locale, width: 335), 40, id)
                XCTAssertEqual(height(id, nil, .accessibility1, locale, width: 335), 40, id)
                let scene = try XCTUnwrap(SkyScene.load(id))
                for size in [DynamicTypeSize.xLarge, .xxLarge, .xxxLarge] {
                    let plates = SkyPlate.placed(of: scene, locale: locale, typeSize: size)
                    let needed = SkyPlate.width(for: plates.map(\.frame), over: scene.drawing)
                    let fits = needed.map { $0 <= 335 } ?? false
                    XCTAssertEqual(height(id, true, size, locale, width: 335), fits ? 40 + room : 40, "\(id) \(size)")
                }
            }
        }
    }

    private func height(_ id: String, _ shown: Bool?, _ locale: Locale, width: CGFloat) -> CGFloat {
        height(id, shown, .large, locale, width: width)
    }

    /// One image with its name; no word of its plates, and nothing while the
    /// condition is not known.
    func testWhatVoiceOverReads() throws {
        for id in Self.ids {
            let title = try XCTUnwrap(SkyScene.load(id)).title(fr)
            let image = AccessibilityProbe.element(labelled: title, in: Page(id: id, shown: true).environment(\.locale, fr))
            XCTAssertEqual(image?.accessibilityTraits.contains(.image), true, id)
        }
        let title = try XCTUnwrap(SkyScene.load("invitation")).title(fr)
        for shown in [nil, false] as [Bool?] {
            let page = Page(id: "invitation", shown: shown).environment(\.locale, fr)
            XCTAssertNil(AccessibilityProbe.element(labelled: title, in: page), "\(String(describing: shown))")
        }
    }

    /// On a 375 × 667 iPhone, whose status bar is 20 pt high, the whole
    /// safety code is on the first screen, with a name on two lines too.
    func testTheSafetyCodeStaysOnTheFirstScreen() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on")) // switches accessibility on
        let code = Array(repeating: "12345", count: 12).joined(separator: ", ")
        for locale in [en, fr] {
            for name in ["Sam", "Maximilienne de La Tour d’Auvergne"] {
                let d = FakeDevice()
                d.contactList = [Contact(fingerprint: contact, alias: nil, displayName: name, verified: false, inviteLine: .none)]
                let page = NavigationStack { SafetyCodeView(core: core(d), contact: contact, onMessage: {}) }
                let small = try window(page.environment(\.locale, locale), width: 375, height: 667)
                defer { small.isHidden = true }
                let title = try XCTUnwrap(SkyScene.load("same-code")).title(locale)
                try await until("the page is not drawn") {
                    AccessibilityProbe.find(code, in: small) != nil && AccessibilityProbe.find(title, in: small) != nil
                }
                let grid = try XCTUnwrap(AccessibilityProbe.find(code, in: small)).accessibilityFrame
                let bar = small.safeAreaInsets.top
                XCTAssertLessThanOrEqual(grid.maxY - bar + 20, 667, "\(name) \(locale.identifier)")
                print("Data scene: the code ends at \(grid.maxY - bar + 20)")
            }
        }
    }

    // MARK: Once per opening

    private func window(_ root: some View, width: CGFloat = 335, height: CGFloat = 132) throws -> UIWindow {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = UIWindow(windowScene: try XCTUnwrap(scenes.first))
        window.frame = CGRect(x: 0, y: 0, width: width, height: height)
        window.rootViewController = UIHostingController(rootView: root.environment(\.scenePhase, .active))
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        return window
    }

    /// The page with its scene at a time of its story.
    private func picture(_ id: String, _ time: TimeInterval) throws -> UIWindow {
        let scene = try XCTUnwrap(SkyScene.load(id))
        let plates = SkyPlate.placed(of: scene, locale: en, typeSize: .large)
        return try window(VStack(spacing: 0) {
            SkyPicture(drawing: scene.drawing, time: time, play: .once, plates: plates).padding(.bottom, Space.s4)
            Text(verbatim: "under it").frame(height: 40)
        }.ignoresSafeArea())
    }

    private func look(_ window: UIWindow, _ first: UIWindow, _ last: UIWindow) throws -> ScreenLook {
        let now = try XCTUnwrap(ScreenPixels(window))
        return ScreenLook(now, first: try XCTUnwrap(ScreenPixels(first)), last: try XCTUnwrap(ScreenPixels(last)))
    }

    private func until(_ failure: String, line: UInt = #line, _ condition: () throws -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while try !condition() {
            if Date() > deadline { return XCTFail(failure, line: line) }
            try await Task.sleep(for: .seconds(0.05))
        }
    }

    func testTheSecondVisitShowsTheStill() async throws {
        try XCTSkipIf(UIAccessibility.isReduceMotionEnabled || ProcessInfo.processInfo.isLowPowerModeEnabled)
        let id = "contacts-copy"
        let memory = DataSceneMemory()
        let (first, last) = (try picture(id, 0), try picture(id, .infinity))
        let visit = try window(Page(id: id, shown: true, memory: memory).environment(\.locale, en).ignoresSafeArea())
        defer { for window in [first, last, visit] { window.isHidden = true } }
        try await until("the story does not begin") { memory.hasTold(id) }
        try await until("it does not end on its still") { try self.look(visit, first, last).answer == .last }

        let again = try window(Page(id: id, shown: true, memory: memory).environment(\.locale, en).ignoresSafeArea())
        defer { again.isHidden = true }
        try await until("the second visit is not drawn") {
            let now = try self.look(again, first, last)
            XCTAssertNotEqual(now.answer, .first, "it plays again: \(now)")
            return now.answer == .last
        }
        for _ in 0..<10 {
            let now = try look(again, first, last)
            XCTAssertEqual(now.answer, .last, "it moves: \(now)")
            try await Task.sleep(for: .seconds(0.05))
        }
        XCTAssertFalse(memory.hasTold("wake-up"), "each scene has its own story")
        XCTAssertFalse(DataSceneMemory().hasTold(id), "a new opening tells it again")
    }

    // MARK: Nothing jumps

    @Observable @MainActor final class Condition {
        var shown: Bool?
        init(_ shown: Bool?) { self.shown = shown }
    }

    /// A screen: something above, the scene, then a mark far enough down to
    /// have to scroll to it.
    private struct Screen: View {
        let condition: Condition
        let memory: DataSceneMemory
        var body: some View {
            ScrollView {
                VStack(spacing: 0) {
                    Color.clear.frame(height: 60)
                    DataScene("invitation", shown: condition.shown, memory: memory)
                    Color.clear.frame(height: 500)
                    Text(verbatim: "mark").frame(height: 40)
                    Color.clear.frame(height: 900)
                }
            }
        }
    }

    private func scrollView(in view: UIView) -> UIScrollView? {
        view as? UIScrollView ?? view.subviews.lazy.compactMap { self.scrollView(in: $0) }.first
    }

    /// Where the mark is, once the screen is laid out.
    private func placed(in window: UIWindow, line: UInt = #line) async throws -> CGFloat {
        try await until("the screen is not drawn", line: line) { AccessibilityProbe.find("mark", in: window) != nil }
        return try top(of: "mark", in: window)
    }

    private func top(of label: String, in window: UIWindow) throws -> CGFloat {
        try XCTUnwrap(AccessibilityProbe.find(label, in: window), label).accessibilityFrame.minY
    }

    /// Known late: the story begins where the room was kept, and not before.
    func testAConditionKnownLateMovesNothing() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on")) // switches accessibility on
        let (condition, memory) = (Condition(nil), DataSceneMemory())
        let screen = try window(Screen(condition: condition, memory: memory).environment(\.locale, en).ignoresSafeArea(), height: 700)
        defer { screen.isHidden = true }
        let title = try XCTUnwrap(SkyScene.load("invitation")).title(en)
        let before = try await placed(in: screen)
        XCTAssertNil(AccessibilityProbe.find(title, in: screen))
        XCTAssertFalse(memory.hasTold("invitation"), "a story told behind a blank")
        condition.shown = true
        try await until("it is not drawn") { AccessibilityProbe.find(title, in: screen) != nil }
        XCTAssertEqual(try top(of: "mark", in: screen), before, accuracy: 0.5)
        if !UIAccessibility.isReduceMotionEnabled, !ProcessInfo.processInfo.isLowPowerModeEnabled {
            try await until("its story does not begin") { memory.hasTold("invitation") }
        }
    }

    /// Accept is far below the scene: when the answer is a warning, the scene
    /// goes and what the finger is on stays there.
    func testAScenePastTheTopGoesWithoutAJump() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let condition = Condition(true)
        let screen = try window(Screen(condition: condition, memory: DataSceneMemory()).environment(\.locale, en).ignoresSafeArea(), height: 500)
        defer { screen.isHidden = true }
        _ = try await placed(in: screen)
        let scroll = try XCTUnwrap(scrollView(in: screen))
        scroll.setContentOffset(CGPoint(x: 0, y: 400), animated: false)
        try await until("it does not scroll") { try self.top(of: "mark", in: screen) < 400 }
        let (before, tall) = (try top(of: "mark", in: screen), scroll.contentSize.height)
        condition.shown = false
        try await until("the scene stays") { scroll.contentSize.height < tall }
        try await until("what is under it jumps") { abs(try self.top(of: "mark", in: screen) - before) < 0.5 }
        XCTAssertEqual(scroll.contentSize.height, tall - 23 * DotSky.pitch - Space.s4, accuracy: 0.5)
    }

    /// Gone, a scene does not come back under the person's eyes: it would
    /// push the screen down. The next visit has it.
    func testASceneDoesNotComeBackDuringAVisit() async throws {
        _ = AccessibilityProbe.element(labelled: "", in: Text(verbatim: "on"))
        let condition = Condition(false)
        let screen = try window(Screen(condition: condition, memory: DataSceneMemory()).environment(\.locale, en).ignoresSafeArea(), height: 700)
        defer { screen.isHidden = true }
        let before = try await placed(in: screen)
        condition.shown = true
        for _ in 0..<10 {
            try await Task.sleep(for: .seconds(0.05))
            XCTAssertEqual(try top(of: "mark", in: screen), before, accuracy: 0.5)
        }
    }
}
