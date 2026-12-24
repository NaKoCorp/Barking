import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// The empty lists and the failures: their picture, and their words, which
/// say everything without it.
@MainActor
final class MomentTests: XCTestCase {
    private let en = Locale(identifier: "en_US")

    override func setUp() async throws { startWithoutPhrase() }

    private func height(_ view: some View, _ size: DynamicTypeSize = .large) -> CGFloat {
        let host = UIHostingController(rootView: view.dynamicTypeSize(size).environment(\.locale, en))
        return host.sizeThatFits(in: CGSize(width: 335, height: 4000)).height
    }

    private func until(_ failure: String, file: StaticString = #filePath, line: UInt = #line, _ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while !condition() {
            if Date() > deadline { return XCTFail(failure, file: file, line: line) }
            try await Task.sleep(for: .seconds(0.05))
        }
    }

    private func window(_ view: some View, height: CGFloat = 844) throws -> UIWindow {
        // The probe also switches accessibility on for the process.
        _ = AccessibilityProbe.host(EmptyView())
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = UIWindow(windowScene: try XCTUnwrap(scenes.first))
        window.frame = CGRect(x: 0, y: 0, width: 375, height: height)
        window.rootViewController = UIHostingController(rootView: view)
        window.makeKeyAndVisible()
        window.layoutIfNeeded()
        return window
    }

    // MARK: The picture

    /// Drawn in an empty screen; it goes, with its room, under other cards.
    func testThePictureGoesWhenCrowded() {
        let sky = { Moment(.sleepingSky, title: "No chats yet", crowded: $0) {} }
        XCTAssertEqual(height(sky(false)) - height(sky(true)), 41 * DotSky.pitch + Space.s4)
        let blanche = { Moment(.blanche(.worried), title: "No chats yet", crowded: $0) {} }
        XCTAssertEqual(height(blanche(false)) - height(blanche(true)), 58 + Space.s4)
    }

    func testThePictureGoesAtTheAccessibilitySizes() {
        for size in [DynamicTypeSize.accessibility1, .accessibility5] {
            let sky = { Moment(.sleepingSky, title: "No chats yet", crowded: $0) {} }
            XCTAssertEqual(height(sky(false), size), height(sky(true), size))
            let blanche = { Moment(.blanche(.worried), title: "No chats yet", crowded: $0) {} }
            XCTAssertEqual(height(blanche(false), size), height(blanche(true), size))
        }
    }

    /// The sky has nothing to say that the words under it do not.
    func testTheSkyIsSilent() throws {
        let host = AccessibilityProbe.host(Moment(.sleepingSky, title: "No chats yet") {}.environment(\.locale, en))
        let title = try XCTUnwrap(AccessibilityProbe.find("No chats yet", in: host))
        XCTAssertTrue(title.accessibilityTraits.contains(.header))
        XCTAssertNil(AccessibilityProbe.find(try XCTUnwrap(SkyScene.load("quiet")).title(en), in: host))
    }

    // MARK: The lists

    private func request(hidden: Bool) -> ContactRequestInfo {
        ContactRequestInfo(fingerprint: "a11ce5a1b2c3", displayName: "Alice", firstSeen: 1, lastSeen: 1,
                           inviteCount: 1, pendingMessages: 0, hidden: hidden, unseen: false, nameClash: false)
    }

    /// Where the title of an empty list ends up, once its buttons are there.
    private func top(of title: String, with others: [String], in view: some View, line: UInt = #line) async throws -> CGFloat {
        let window = try window(view.environment(AppRouter(start: .onboarding)).environment(\.locale, en))
        defer { window.isHidden = true }
        for label in [title] + others {
            try await until("no \(label)", line: line) { AccessibilityProbe.find(label, in: window) != nil }
        }
        return try XCTUnwrap(AccessibilityProbe.find(title, in: window), line: line).accessibilityFrame.minY
    }

    /// A card above takes less room than the sky it sends away, so the title
    /// goes up: the sky was there, and is gone.
    func testAnEmptyContactsListShowsItsSkyWhenAlone() async throws {
        let device = FakeDevice()
        let words = ["Add someone from their code, or show them yours."]
        func list() -> ContactsView { ContactsView(core: CoreService(device: device, runner: DirectRunner())) }
        let alone = try await top(of: "No contacts yet", with: words, in: list())
        device.requestList = [request(hidden: true)]
        let crowded = try await top(of: "No contacts yet", with: words + ["Invitations, 1"], in: list())
        XCTAssertLessThan(crowded, alone - 60)
    }

    func testAnEmptyChatsListShowsItsSkyWhenAlone() async throws {
        let device = FakeDevice()
        let core = CoreService(device: device, runner: DirectRunner())
        let words = ["Add someone from their code, or show them yours.", "Add a contact"]
        let alone = try await top(of: "No chats yet", with: words, in: ChatsView(core: core).environment(RemovalWatch(core: core)).environment(DevicesModel(core: core)))
        device.requestList = [request(hidden: true)]
        var crowded = try await top(of: "No chats yet", with: words + ["Invitations, 1"], in: ChatsView(core: core).environment(RemovalWatch(core: core)).environment(DevicesModel(core: core)))
        XCTAssertLessThan(crowded, alone - 60, "under the Invitations entry")
        device.requestList = []
        device.summary.networkUp = false
        _ = await core.sync(reason: .pull)
        crowded = try await top(of: "No chats yet", with: words, in: ChatsView(core: core).environment(RemovalWatch(core: core)).environment(DevicesModel(core: core)))
        // The banner is taller than the entry, and still shorter than the sky.
        XCTAssertLessThan(crowded, alone - 60, "under a banner")
    }

    /// Nothing is said of a list that has not been read, and no sky flashes
    /// before the chats.
    func testChatsAreEmptyOnlyOnceRead() async {
        let model = ChatsModel(core: CoreService(device: FakeDevice(), runner: DirectRunner()))
        XCTAssertFalse(model.showsEmptyState)
        await model.reload()
        XCTAssertTrue(model.showsEmptyState)
    }

    /// A first read that fails says nothing of the list; the next one does.
    func testAFailedFirstReadIsNotAnEmptyList() async {
        let device = FakeDevice()
        device.summariesError = BarkingError.Storage(detail: "busy")
        let model = ChatsModel(core: CoreService(device: device, runner: DirectRunner()))
        await model.reload()
        XCTAssertFalse(model.showsEmptyState, "said of a list that was not read")
        device.summariesError = nil
        await model.reload()
        XCTAssertTrue(model.showsEmptyState)
    }

    /// Each card that can sit above the empty state takes the picture's room.
    func testEachCardTakesThePicturesRoom() {
        XCTAssertFalse(ChatsCards().any)
        XCTAssertTrue(ChatsCards(removed: true).any)
        XCTAssertTrue(ChatsCards(excluded: true).any)
        XCTAssertTrue(ChatsCards(setup: true).any)
        XCTAssertTrue(ChatsCards(phrase: true).any)
        XCTAssertTrue(ChatsCards(offline: true).any)
        XCTAssertTrue(ChatsCards(invitations: true).any)
    }

    /// The pink of her ears, which nothing else in the app has.
    private func showsBlanche(_ window: UIWindow) throws -> Bool {
        let picture = try XCTUnwrap(ScreenPixels(window))
        let pink: [Float] = [0xF4, 0xB0, 0xC8]
        return stride(from: 0, to: picture.levels.count, by: 4).contains { at in
            (0..<3).allSatisfy { abs(picture.levels[at + $0] - pink[$0]) <= 3 }
        }
    }

    private func chats(_ core: CoreService, patience: Duration) throws -> UIWindow {
        // As the app does: one watch beside the core, running on its own.
        let removal = RemovalWatch(core: core)
        let list = ChatsView(core: core, patience: patience).task { await removal.watch() }
        return try window(list.environment(removal).environment(DevicesModel(core: core)).environment(AppRouter(start: .onboarding))
            // Without the app's scene, SwiftUI says it is in the background.
            .environment(\.scenePhase, .active).environment(\.locale, en))
    }

    /// While a card may still come, the words are there and the picture is
    /// not; it then comes into the room kept for it, and nothing moves.
    func testTheSkyWaitsUntilNoCardCanCome() async throws {
        let core = CoreService(device: FakeDevice(), runner: DirectRunner())
        let window = try chats(core, patience: .seconds(3600))
        defer { window.isHidden = true }
        try await until("no words") { AccessibilityProbe.find("Add a contact", in: window) != nil }
        let title = try XCTUnwrap(AccessibilityProbe.find("No chats yet", in: window))
        let before = title.accessibilityFrame
        XCTAssertFalse(try showsBlanche(window), "before the stamp and the sync have answered")
        _ = await core.sync(reason: .pull)
        XCTAssertFalse(try showsBlanche(window), "before the stamp has answered")
        await core.prepareStamp()
        try await until("no sky") { (try? self.showsBlanche(window)) == true }
        XCTAssertEqual(try XCTUnwrap(AccessibilityProbe.find("No chats yet", in: window)).accessibilityFrame, before)
    }

    /// Nothing ever answers: the picture comes all the same.
    func testTheSkyDoesNotWaitForEver() async throws {
        let core = CoreService(device: FakeDevice(), runner: DirectRunner())
        let window = try chats(core, patience: .milliseconds(100))
        defer { window.isHidden = true }
        try await until("no sky") { (try? self.showsBlanche(window)) == true }
    }

    /// The cards themselves, in the list: each is there, and no sky.
    func testNoSkyUnderACard() async throws {
        for card in ["setup", "excluded", "phrase"] {
            let device = FakeDevice()
            let core = CoreService(device: device, runner: DirectRunner())
            var label = ""
            switch card {
            case "setup":
                device.stampSlices = [StampProgress(ready: false, found: false, evaluated: 3, expected: 9)]
                let turn = OneTurn()
                await core.prepareStamp { await turn.take() }
                label = "Getting Barking ready"
            case "excluded":
                device.moderation.identityExcluded = true
                label = "NakoCorp excluded your identity"
            default:
                PhraseMemory.shared.phrase = ["one"]
                UserDefaults.standard.removeObject(forKey: OnboardingModel.confirmedKey)
                label = "Recovery phrase not confirmed"
            }
            let window = try chats(core, patience: .milliseconds(100))
            defer { window.isHidden = true }
            try await until("no \(card)") { self.says(label, in: window) }
            // Another list with the same patience has its sky: this one's wait is over too.
            PhraseMemory.shared.phrase = nil
            let alone = try chats(CoreService(device: FakeDevice(), runner: DirectRunner()), patience: .milliseconds(100))
            defer { alone.isHidden = true }
            try await until("no sky alone") { (try? self.showsBlanche(alone)) == true }
            if card == "phrase" { PhraseMemory.shared.phrase = ["one"] }
            XCTAssertFalse(try showsBlanche(window), card)
        }
    }

    /// The three words checked from the card: the phrase leaves memory, and
    /// the card leaves the list with its row.
    func testTheCheckedPhraseTakesItsCardAway() async throws {
        let words = Array(bip39Words().prefix(24))
        PhraseMemory.shared.phrase = words
        UserDefaults.standard.removeObject(forKey: OnboardingModel.confirmedKey)
        let window = try chats(CoreService(device: FakeDevice(), runner: DirectRunner()), patience: .zero)
        defer { window.isHidden = true }
        try await until("no card") { AccessibilityProbe.find("Check now", in: window) != nil }
        try await until("no words") { self.says("No chats yet", in: window) }
        XCTAssertFalse(try firstRowIsTheEmptyState(window))
        _ = AccessibilityProbe.find("Check now", in: window)?.accessibilityActivate()
        try await until("no questions") { self.questions(in: window).count == 3 }
        for question in questions(in: window) {
            let elements = elements(in: window)
            let row = try XCTUnwrap(elements.firstIndex { $0.accessibilityLabel == "Word \(question)" })
            let word = words[question - 1]
            let choice = try XCTUnwrap(elements[row...].first { $0.accessibilityLabel == word }, word)
            _ = choice.accessibilityActivate()
        }
        try await until("no Confirm") {
            AccessibilityProbe.find("Confirm", in: window)?.accessibilityTraits.contains(.notEnabled) == false
        }
        _ = AccessibilityProbe.find("Confirm", in: window)?.accessibilityActivate()
        try await until("the check stays") { window.rootViewController?.presentedViewController == nil }
        XCTAssertTrue(UserDefaults.standard.bool(forKey: OnboardingModel.confirmedKey))
        XCTAssertNil(PhraseMemory.shared.phrase, "a phrase that is checked has no use in memory")
        try await until("an empty row above the empty state") { (try? self.firstRowIsTheEmptyState(window)) == true }
    }

    private func firstRowIsTheEmptyState(_ window: UIWindow) throws -> Bool {
        let list = try XCTUnwrap(collection(in: window))
        let row = try XCTUnwrap(list.visibleCells.min { $0.frame.minY < $1.frame.minY })
        return says("No chats yet", in: row)
    }

    private func collection(in view: UIView) -> UICollectionView? {
        (view as? UICollectionView) ?? view.subviews.lazy.compactMap { self.collection(in: $0) }.first
    }

    /// The places of the words asked for, from their titles.
    private func questions(in window: UIWindow) -> [Int] {
        elements(in: window).compactMap { element in
            guard let label = element.accessibilityLabel, label.hasPrefix("Word ") else { return nil }
            return Int(label.dropFirst(5))
        }
    }

    /// What VoiceOver reads, in its order.
    private func elements(in o: NSObject) -> [NSObject] {
        if o.isAccessibilityElement { return [o] }
        let count = o.accessibilityElementCount()
        if count != NSNotFound, count > 0 {
            return (0..<count).flatMap { i in (o.accessibilityElement(at: i) as? NSObject).map { elements(in: $0) } ?? [] }
        }
        return (o as? UIView)?.subviews.flatMap { elements(in: $0) } ?? []
    }

    private actor OneTurn {
        private var left = 1
        func take() -> Bool { left -= 1; return left >= 0 }
    }

    /// Any element whose label holds `text`: a banner reads as one message.
    private func says(_ text: String, in o: NSObject) -> Bool {
        if o.isAccessibilityElement { return o.accessibilityLabel?.contains(text) == true }
        let count = o.accessibilityElementCount()
        if count != NSNotFound, count > 0 {
            return (0..<count).contains { i in (o.accessibilityElement(at: i) as? NSObject).map { says(text, in: $0) } ?? false }
        }
        return (o as? UIView)?.subviews.contains { says(text, in: $0) } ?? false
    }

    func testAnEmptyInvitationsScreenKeepsItsLine() async throws {
        let core = CoreService(device: FakeDevice(), runner: DirectRunner())
        let view = NavigationStack { InvitationsView(core: core) { $0 } }
        _ = try await top(of: "No invitations", with: [], in: view)
    }

    // MARK: The failures

    func testTheFailuresKeepTheirWords() async throws {
        let screens: [(AnyView, [String])] = [
            (AnyView(OpenFailedView()),
             ["Barking could not open your data", "Your data is safe. Unlock the phone and try again.", "Try again"]),
            (AnyView(WipeFailedView()), ["Barking could not finish erasing. Try again.", "Try again"]),
            (AnyView(UnreadableDataView()),
             ["Barking could not open your data", UnreadableDataView.explanation, "Link to an existing device",
              "Recover with 24 words"]),
        ]
        for (view, words) in screens {
            _ = try await top(of: words[0], with: Array(words.dropFirst()), in: view)
        }
    }

    /// At the largest text size on the smallest screen, the last button can
    /// be reached: the screen scrolls when it must.
    func testAFailureFitsOrScrolls() throws {
        for size in [DynamicTypeSize.large, .accessibility5] {
            let view = UnreadableDataView().environment(AppRouter(start: .unreadable)).environment(\.locale, en)
                .dynamicTypeSize(size)
            let window = try window(view, height: 667)
            defer { window.isHidden = true }
            let scroll = scrollView(in: window)
            if size == .large {
                XCTAssertNil(scroll, "it scrolls for nothing")
            } else {
                XCTAssertGreaterThan(try XCTUnwrap(scroll, "cut").contentSize.height, 0)
            }
        }
    }

    /// Large text on the smallest screen, with the banner of a failed erase:
    /// a long button takes its two lines, it is not cut.
    func testAFailureCutsNoButton() async throws {
        let router = AppRouter(start: .unreadable)
        router.eraseUnreadable(then: .link) { throw CocoaError(.fileWriteUnknown) }
        XCTAssertTrue(router.eraseFailed)
        let view = UnreadableDataView().environment(router).environment(\.locale, Locale(identifier: "fr_FR"))
            .dynamicTypeSize(.xxxLarge)
        let window = try window(view, height: 667)
        defer { window.isHidden = true }
        let label = "Lier à un appareil existant"
        try await until("no button") { AccessibilityProbe.find(label, in: window) != nil }
        let button = try XCTUnwrap(AccessibilityProbe.find(label, in: window))
        XCTAssertGreaterThan(button.accessibilityFrame.height, 56, "one line")
    }

    private func scrollView(in view: UIView) -> UIScrollView? {
        (view as? UIScrollView) ?? view.subviews.lazy.compactMap { self.scrollView(in: $0) }.first
    }
}
