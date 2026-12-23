import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// The empty lists and the failures: their picture, and their words, which
/// say everything without it.
@MainActor
final class MomentTests: XCTestCase {
    private let en = Locale(identifier: "en_US")

    private func height(_ view: some View, _ size: DynamicTypeSize = .large) -> CGFloat {
        let host = UIHostingController(rootView: view.dynamicTypeSize(size).environment(\.locale, en))
        return host.sizeThatFits(in: CGSize(width: 335, height: 4000)).height
    }

    private func until(_ failure: String, line: UInt = #line, _ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while !condition() {
            if Date() > deadline { return XCTFail(failure, line: line) }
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
        let alone = try await top(of: "No chats yet", with: words, in: ChatsView(core: core))
        device.requestList = [request(hidden: true)]
        var crowded = try await top(of: "No chats yet", with: words + ["Invitations, 1"], in: ChatsView(core: core))
        XCTAssertLessThan(crowded, alone - 60, "under the Invitations entry")
        device.requestList = []
        device.summary.networkUp = false
        _ = await core.sync(reason: .pull)
        crowded = try await top(of: "No chats yet", with: words, in: ChatsView(core: core))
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
