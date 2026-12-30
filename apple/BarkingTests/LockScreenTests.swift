import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// What the lock screen and the cover of the app switcher show and say.
@MainActor
final class LockScreenTests: XCTestCase {
    private var suite: String!
    private var defaults: UserDefaults!

    override func setUp() {
        suite = "lockscreen.tests.\(UUID())"
        defaults = UserDefaults(suiteName: suite)
        defaults.set(true, forKey: "barking.lock.enabled")
    }

    override func tearDown() { defaults.removePersistentDomain(forName: suite) }

    /// The lock is on; the app starts locked, or open.
    private func controller(locked: Bool) -> LockController {
        let lock = LockController(lock: AppLock(defaults: defaults), owner: { _ in false })
        if !locked { lock.unlock() }
        return lock
    }

    private func until(_ failure: String, file: StaticString = #filePath, line: UInt = #line, _ condition: () -> Bool) async throws {
        let deadline = Date().addingTimeInterval(30)
        while !condition() {
            if Date() > deadline { return XCTFail(failure, file: file, line: line) }
            try await Task.sleep(for: .seconds(0.02))
        }
    }

    private func labels(_ o: NSObject) -> [String] {
        if o.isAccessibilityElement { return [o.accessibilityLabel ?? ""] }
        let count = o.accessibilityElementCount()
        if count != NSNotFound, count > 0 {
            return (0..<count).flatMap { i in (o.accessibilityElement(at: i) as? NSObject).map(labels) ?? [] }
        }
        return (o as? UIView)?.subviews.flatMap(labels) ?? []
    }

    // MARK: Words

    /// Locked: the title says it, once; "Unlock" and "Erase Barking" follow.
    /// Without the title, in the app switcher: Blanche alone, who says it.
    func testTheCoverSaysItOnce() async throws {
        for locked in [true, false] {
            let lock = controller(locked: locked)
            if !locked { lock.phaseChanged(to: .inactive) }
            let view = LockCover(locked: lock.locked) {}
                .environment(AppRouter(start: .onboarding))
                .environment(\.locale, Locale(identifier: "en_US"))
            let host = AccessibilityProbe.host(view)
            let all = locked ? ["Barking is locked", "Unlock", "Erase Barking"] : ["Barking is locked"]
            try await until("\(labels(host))") { labels(host) == all }
            let said = try XCTUnwrap(AccessibilityProbe.find("Barking is locked", in: host))
            XCTAssertEqual(said.accessibilityTraits.contains(.header), locked)
            XCTAssertEqual(said.accessibilityTraits.contains(.image), !locked)
        }
    }

    /// The share extension's lock: its title says it, and she stays silent.
    func testTheShareLockSaysItOnce() async throws {
        let host = AccessibilityProbe.host(ShareLockView(unlock: {}, onCancel: {})
            .environment(\.locale, Locale(identifier: "en_US")))
        try await until("\(labels(host))") { labels(host) == ["Barking is locked", "Unlock", "Cancel"] }
    }

    /// Under the title she gives her room to the words, "Erase Barking" among
    /// them, at the accessibility sizes. The cover alone always has her.
    func testBlancheLeavesHerRoomToLargeText() {
        func height(titled: Bool, _ size: DynamicTypeSize) -> CGFloat {
            UIHostingController(rootView: LockedBlanche(titled: titled).dynamicTypeSize(size))
                .sizeThatFits(in: CGSize(width: 335, height: 1000)).height
        }
        XCTAssertEqual(height(titled: true, .xxxLarge), 116)
        XCTAssertEqual(height(titled: true, .accessibility1), 0)
        XCTAssertEqual(height(titled: false, .accessibility5), 116)
    }

    // MARK: The cover before the snapshot

    private func windows() -> [UIWindow] {
        UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
    }

    /// The system takes the app switcher's picture once the app is in the
    /// background. The cover is up from `.inactive`, which comes before, and
    /// nothing under it shows through: every pixel of it is opaque, with
    /// Blanche on it.
    func testTheCoverIsUpAndOpaqueBeforeTheBackground() async throws {
        // Away for less than this, the app does not lock: no prompt here.
        defaults.set(3600.0, forKey: "barking.lock.delay")
        let lock = controller(locked: false)
        let cover = LockWindow()
        let before = windows()
        cover.install(lock: lock, router: AppRouter(start: .onboarding))
        let window = try XCTUnwrap(windows().first { !before.contains($0) }, "no window of its own")
        defer { window.isHidden = true }
        XCTAssertTrue(window.isHidden, "it covers an open app")
        XCTAssertGreaterThan(window.windowLevel, .alert)

        lock.phaseChanged(to: .inactive)
        try await until("no cover") { !window.isHidden }
        XCTAssertEqual(lock.phase, .inactive, "too late")
        let picture = try XCTUnwrap(ScreenPixels(window))
        let alphas = stride(from: 3, to: picture.levels.count, by: 4).map { picture.levels[$0] }
        XCTAssertEqual(alphas.min(), 255, "what is under it shows")
        XCTAssertGreaterThan(Set(picture.levels).count, 8, "nothing is drawn on it")

        lock.phaseChanged(to: .background)
        lock.phaseChanged(to: .inactive)
        XCTAssertFalse(window.isHidden, "it goes before the app is back")
        // Back within the delay: the app is open again.
        lock.phaseChanged(to: .active)
        try await until("it stays over an open app") { window.isHidden }
    }
}
