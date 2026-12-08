import XCTest
@testable import Barking

/// Waiting for the photo picker to go before the preview sheet comes
/// (`PresentedScreens.settled`): it always returns, at once when no
/// dismissal will report its end, and within its bound when one never does.
@MainActor
final class PresentedScreensTests: XCTestCase {
    /// A dismissal whose end the test controls.
    private final class Dismissal: DismissalTransition {
        /// What `whenDone` answers: false when no transition runs.
        var running = true
        /// Calls the completion this many times at once (0: never).
        var endsAtOnce = 0
        private(set) var asked = 0

        func whenDone(_ completion: @escaping @Sendable () -> Void) -> Bool {
            asked += 1
            guard running else { return false }
            for _ in 0..<endsAtOnce { completion() }
            return true
        }
    }

    /// `dismissing` answers each transition in turn, then nil.
    private func settle(_ transitions: [Dismissal], timeout: Duration = .seconds(1)) async -> Duration {
        var left = transitions
        let start = ContinuousClock.now
        await PresentedScreens.settled(timeout: timeout) { left.isEmpty ? nil : left.removeFirst() }
        return ContinuousClock.now - start
    }

    func testNothingBeingDismissedReturnsAtOnce() async {
        let took = await settle([])
        XCTAssertLessThan(took, .milliseconds(100))
    }

    /// `animate` returned false: its completion will never run.
    func testNoTransitionRunningReturnsAtOnce() async {
        let none = Dismissal()
        none.running = false
        let took = await settle([none, Dismissal()])
        XCTAssertLessThan(took, .milliseconds(100))
        XCTAssertEqual(none.asked, 1)
    }

    /// A completion that never comes is not waited for past the bound.
    func testANeverEndingDismissalIsBounded() async {
        let stuck = Dismissal()
        let took = await settle([stuck], timeout: .milliseconds(200))
        XCTAssertGreaterThanOrEqual(took, .milliseconds(200))
        XCTAssertLessThan(took, .seconds(1))
    }

    /// The completion called twice (or before `animate` returned) resumes once.
    func testACompletionCalledTwiceResumesOnce() async {
        let twice = Dismissal()
        twice.endsAtOnce = 2
        let took = await settle([twice])
        XCTAssertLessThan(took, .milliseconds(100))
        XCTAssertEqual(twice.asked, 1)
    }

    /// One dismissal ended, the next one is waited for too.
    func testEachDismissalIsWaitedFor() async {
        let first = Dismissal(), second = Dismissal()
        first.endsAtOnce = 1
        second.endsAtOnce = 1
        _ = await settle([first, second])
        XCTAssertEqual([first.asked, second.asked], [1, 1])
    }
}
