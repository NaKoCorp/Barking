import SwiftUI
import UserNotifications
import XCTest
@testable import Barking
@testable import BarkingKit

/// iOS's notification question, owed from the moment an identity exists: an
/// app killed before the last page of the onboarding asks it at the next
/// launch, once.
@MainActor
final class NotificationQuestionTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUp() async throws {
        startWithoutPhrase()
        suite = "test.\(UUID())"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
    }

    override func tearDown() async throws { defaults.removePersistentDomain(forName: suite) }

    /// Counts the prompts; one can be left on the screen.
    @MainActor
    private final class Prompt {
        private(set) var shown = 0
        var holds = false
        private var waiting: CheckedContinuation<Void, Never>?

        func show() async {
            shown += 1
            if holds { await withCheckedContinuation { waiting = $0 } }
        }

        func answer() {
            waiting?.resume()
            waiting = nil
        }
    }

    private func core() -> CoreService { CoreService(device: FakeDevice(), runner: DirectRunner()) }

    private func push(_ status: UNAuthorizationStatus) -> PushToken {
        let push = PushToken()
        push.info = [:]
        push.authorization = { status }
        return push
    }

    private func question(_ prompt: Prompt, _ status: UNAuthorizationStatus = .notDetermined) -> NotificationQuestion {
        NotificationQuestion(defaults: defaults, push: push(status), prompt: { await prompt.show() })
    }

    private func until(_ failure: String, file: StaticString = #filePath, line: UInt = #line, _ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while !condition() {
            if Date() > deadline { return XCTFail(failure, file: file, line: line) }
            try await Task.sleep(for: .seconds(0.05))
        }
    }

    // MARK: Owed

    /// An existing identity owes nothing: an update never brings the prompt up.
    func testAnUpdatedAppAsksNothing() async {
        let prompt = Prompt()
        await question(prompt).askIfOwed(core()) { true }
        XCTAssertEqual(prompt.shown, 0)
    }

    func testItIsAskedOnceAtTheNextLaunch() async {
        NotificationQuestion.owe(in: defaults)
        let prompt = Prompt()
        await question(prompt).askIfOwed(core()) { true }
        XCTAssertEqual(prompt.shown, 1)
        // The launch after that.
        await question(prompt).askIfOwed(core()) { true }
        XCTAssertEqual(prompt.shown, 1)
    }

    /// Answered already, for an identity erased since: nothing is owed.
    func testItIsNotAskedOnceAnswered() async {
        for status in [UNAuthorizationStatus.denied, .authorized, .provisional] {
            NotificationQuestion.owe(in: defaults)
            let prompt = Prompt()
            await question(prompt, status).askIfOwed(core()) { true }
            XCTAssertEqual(prompt.shown, 0, "\(status.rawValue)")
            XCTAssertFalse(question(prompt).owed, "\(status.rawValue)")
        }
    }

    /// Under the cover or away, it waits and stays owed.
    func testItWaitsUntilItMayShow() async {
        NotificationQuestion.owe(in: defaults)
        let prompt = Prompt()
        let question = question(prompt)
        await question.askIfOwed(core()) { false }
        XCTAssertEqual(prompt.shown, 0)
        XCTAssertTrue(question.owed)
        await question.askIfOwed(core()) { true }
        XCTAssertEqual(prompt.shown, 1)
    }

    /// The end of the onboarding asks it itself: the tabs, which open at the
    /// same moment, do not ask again. Killed under the prompt, it is still owed.
    func testOnePromptAtATime() async throws {
        NotificationQuestion.owe(in: defaults)
        let prompt = Prompt()
        prompt.holds = true
        let question = question(prompt)
        let core = core()
        let asking = Task { await question.ask(core) }
        try await until("no prompt") { prompt.shown == 1 }
        await question.askIfOwed(core) { true }
        XCTAssertEqual(prompt.shown, 1)
        XCTAssertTrue(question.owed, "not answered yet")
        prompt.answer()
        await asking.value
        XCTAssertFalse(question.owed)
    }

    // MARK: The three ways to an identity

    /// What an earlier identity kept of its handover (a backup brings the
    /// settings back, not the identity).
    private func keepHandover() {
        defaults.set(["device": "old", "name": "iPad"], forKey: DevicesModel.handoverKey)
    }

    private var keepsHandover: Bool { defaults.object(forKey: DevicesModel.handoverKey) != nil }

    /// The identities are the test app's own, erased before and after.
    func testCreationAndRecoveryOweIt() async throws {
        try DeviceFactory.resetIdentity()
        defer { try? DeviceFactory.resetIdentity() }
        let creating = OnboardingModel(defaults: defaults)
        creating.displayName = "Alice"
        keepHandover()
        let created = await creating.create()
        XCTAssertTrue(NotificationQuestion(defaults: defaults).owed, "creation")
        XCTAssertFalse(keepsHandover, "creation")
        let words = try XCTUnwrap(creating.phrase)
        await created?.close()

        try DeviceFactory.resetIdentity()
        defaults.removeObject(forKey: NotificationQuestion.key)
        let recovering = OnboardingModel(defaults: defaults)
        recovering.recoveryWords = words
        keepHandover()
        let recovered = await recovering.recover()
        XCTAssertNotNil(recovered)
        XCTAssertTrue(recovering.recoveryWords.allSatisfy(\.isEmpty), "the 24 words stay in memory")
        XCTAssertTrue(NotificationQuestion(defaults: defaults).owed, "recovery")
        XCTAssertFalse(keepsHandover, "recovery")
        await recovered?.close()
    }

    func testALinkOwesIt() async {
        let core = core()
        let model = NewDeviceLinkModel(begin: { _, _ in (core, Data([1])) }, reset: {}, defaults: defaults)
        await model.scannedOffer(Data([9]))
        XCTAssertFalse(NotificationQuestion(defaults: defaults).owed)
        keepHandover()
        await model.received(package: Data([1]))
        XCTAssertTrue(NotificationQuestion(defaults: defaults).owed)
        XCTAssertFalse(keepsHandover)
    }

    /// The erase takes every `barking.` setting.
    func testAnEraseForgetsIt() { XCTAssertTrue(NotificationQuestion.key.hasPrefix("barking.")) }

    // MARK: The tabs

    private func tabs(_ router: AppRouter, _ question: NotificationQuestion, _ lock: LockController) throws -> UIWindow {
        let core = try XCTUnwrap(router.core)
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = UIWindow(windowScene: try XCTUnwrap(scenes.first))
        window.rootViewController = UIHostingController(rootView:
            MainTabView(core: core, focus: AudioFocus(), router: router, question: question)
                .environment(router).environment(lock).environment(RootController())
                .environment(AppSettings(defaults: defaults)).environment(\.scenePhase, .active))
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        return window
    }

    func testTheTabsAskIt() async throws {
        NotificationQuestion.owe(in: defaults)
        let prompt = Prompt()
        let window = try tabs(AppRouter(start: .ready(core())), question(prompt), LockController(lock: AppLock(defaults: defaults)))
        defer { window.isHidden = true }
        try await until("the tabs never asked") { prompt.shown == 1 }
    }

    /// Never over the lock cover: once it lifts.
    func testTheTabsWaitForTheLock() async throws {
        NotificationQuestion.owe(in: defaults)
        defaults.set(true, forKey: "barking.lock.enabled")
        let lock = LockController(lock: AppLock(defaults: defaults))
        XCTAssertTrue(lock.locked)
        let prompt = Prompt()
        let window = try tabs(AppRouter(start: .ready(core())), question(prompt), lock)
        defer { window.isHidden = true }
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(prompt.shown, 0, "over the lock cover")
        lock.unlock()
        try await until("not asked once unlocked") { prompt.shown == 1 }
    }

    /// "Add a contact" on the last page: the add sheet comes first, and the
    /// question once it closes, not from the tabs under it.
    func testTheTabsLeaveItToTheAddSheet() async throws {
        NotificationQuestion.owe(in: defaults)
        let prompt = Prompt()
        let question = question(prompt)
        let router = AppRouter(start: .ready(core()))
        router.deferUntilAddSheetCloses {}
        let window = try tabs(router, question, LockController(lock: AppLock(defaults: defaults)))
        defer { window.isHidden = true }
        try await Task.sleep(for: .seconds(1))
        XCTAssertEqual(prompt.shown, 0)
        XCTAssertTrue(question.owed)
    }
}
