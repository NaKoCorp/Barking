import XCTest
@testable import BarkingKit

final class AppLockTests: XCTestCase {
    private var suite: String!
    private var defaults: UserDefaults!
    private let t = Date(timeIntervalSince1970: 1_000_000)

    override func setUp() {
        suite = "applock.tests.\(UUID())"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() { defaults.removePersistentDomain(forName: suite) }

    func testOffByDefault() {
        let lock = AppLock(defaults: defaults)
        XCTAssertFalse(lock.enabled)
        XCTAssertEqual(lock.delay, 0)
    }

    func testDelayRespected() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 60
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertFalse(lock.needsUnlock(at: t.addingTimeInterval(59), uptimeNs: u + ns(59)))
        XCTAssertTrue(lock.needsUnlock(at: t.addingTimeInterval(61), uptimeNs: u + ns(61)))
    }

    func testImmediateDelayLocksAtOnce() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 0
        lock.didEnterBackground(at: t)
        XCTAssertTrue(lock.needsUnlock(at: t))
    }

    func testDisabledNeverLocks() {
        let lock = AppLock(defaults: defaults)
        lock.didEnterBackground(at: t)
        XCTAssertFalse(lock.needsUnlock(at: t.addingTimeInterval(10_000)))
        XCTAssertFalse(AppLock(defaults: defaults).needsUnlock(at: t))
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(10_000)))
    }

    func testColdStartLocksWhenEnabled() {
        let first = AppLock(defaults: defaults)
        first.enabled = true
        XCTAssertFalse(first.needsUnlock(at: t), "enabling it inside the app does not lock the app")
        let second = AppLock(defaults: defaults)
        XCTAssertTrue(second.needsUnlock(at: t))
    }

    func testUnlockedClearsTheLock() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertTrue(lock.needsUnlock(at: t, uptimeNs: u))
        lock.unlocked(at: t, uptimeNs: u)
        XCTAssertFalse(lock.needsUnlock(at: t.addingTimeInterval(5), uptimeNs: u + ns(5)))
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(5), uptimeNs: u + ns(5)))
    }

    func testReturningWithinTheDelayKeepsItOpenForGood() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 60
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertFalse(lock.didBecomeActive(at: t.addingTimeInterval(10), uptimeNs: u + ns(10)))
        XCTAssertFalse(lock.needsUnlock(at: t.addingTimeInterval(500), uptimeNs: u + ns(500)), "foreground time does not count")
    }

    func testReturningAfterTheDelayStaysLockedUntilUnlocked() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 60
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertTrue(lock.didBecomeActive(at: t.addingTimeInterval(61), uptimeNs: u + ns(61)))
        XCTAssertTrue(lock.needsUnlock(at: t.addingTimeInterval(62), uptimeNs: u + ns(62)))
        lock.unlocked()
        XCTAssertFalse(lock.needsUnlock(at: t.addingTimeInterval(63), uptimeNs: u + ns(63)))
    }

    func testExtensionSeesTheLockOnlyOnceTheAppIsLocked() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 300
        lock.refreshLease(at: t, uptimeNs: u)
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: t, uptimeNs: u))
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(299), uptimeNs: u + ns(299)))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(300), uptimeNs: u + ns(300)))
    }

    func testExtensionSeesTheColdStartLock() {
        let first = AppLock(defaults: defaults)
        first.enabled = true
        _ = AppLock(defaults: defaults)
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t))
    }

    func testTurningItOffUnlocks() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.didEnterBackground(at: t)
        lock.enabled = false
        XCTAssertFalse(lock.needsUnlock(at: t))
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: t))
    }

    func testDelaysAreTheOffered() {
        XCTAssertEqual(AppLock.delays, [0, 60, 300, 3600])
    }

    /// Fix round 1: the app died while open; no background event, no lease.
    func testExpiredLeaseWithoutBackgroundEventIsLockedForTheExtension() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.unlocked()
        lock.refreshLease(at: t, uptimeNs: u)
        let d = AppLock.leaseDuration
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(d - 1), uptimeNs: u + ns(d - 1)))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(d + 1), uptimeNs: u + ns(d + 1)))
    }

    func testNoLeaseAtAllIsLocked() {
        defaults.set(true, forKey: "barking.lock.enabled")
        defaults.removeObject(forKey: "barking.lock.leaseAt")
        defaults.removeObject(forKey: "barking.lock.leaseUptimeNs")
        defaults.set(false, forKey: "barking.lock.locked")
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t))
    }

    func testRefreshingTheLeaseKeepsItOpen() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.refreshLease(at: t, uptimeNs: u)
        lock.refreshLease(at: t.addingTimeInterval(50), uptimeNs: u + ns(50))
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(100), uptimeNs: u + ns(100)))
    }

    // MARK: Clock-proof lock (F9)

    /// Nanoseconds since boot, as `clock_gettime_nsec_np(CLOCK_MONOTONIC)`.
    private let u: UInt64 = 5_000_000_000_000
    private func ns(_ seconds: TimeInterval) -> UInt64 { UInt64(seconds * 1_000_000_000) }

    func testBackgroundWritesTheMonotonicClock() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertEqual(defaults.double(forKey: "barking.lock.backgroundAt"), t.timeIntervalSince1970)
        XCTAssertEqual((defaults.object(forKey: "barking.lock.backgroundUptimeNs") as? NSNumber)?.uint64Value, u)
    }

    /// F9: the wall clock set back a day does not reopen the app.
    func testClockSetBackStillLocks() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 3600
        lock.didEnterBackground(at: t, uptimeNs: u)
        let back = t.addingTimeInterval(-86_400)
        XCTAssertTrue(lock.needsUnlock(at: back, uptimeNs: u + ns(5)))
        XCTAssertTrue(lock.didBecomeActive(at: back, uptimeNs: u + ns(5)))
    }

    /// The wall clock frozen: the monotonic clock alone runs the delay out.
    func testMonotonicElapsedLocks() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 60
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertFalse(lock.needsUnlock(at: t, uptimeNs: u + ns(59)))
        XCTAssertTrue(lock.needsUnlock(at: t, uptimeNs: u + ns(60)))
        XCTAssertTrue(lock.didBecomeActive(at: t, uptimeNs: u + ns(61)))
    }

    /// The wall clock set forward does not shorten the delay: it is measured
    /// on the monotonic clock.
    func testDelayIsMeasuredOnTheMonotonicClock() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 60
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertFalse(lock.needsUnlock(at: t.addingTimeInterval(30), uptimeNs: u + ns(30)))
    }

    /// A monotonic clock behind the stored one: the phone restarted.
    func testRebootLocks() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 3600
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertTrue(lock.needsUnlock(at: t.addingTimeInterval(10), uptimeNs: ns(10)))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(10), uptimeNs: ns(10)))
    }

    /// Review fix 1: after a restart the monotonic clock may have climbed
    /// past the stored value; another boot still counts as elapsed, for the
    /// background time and for the lease alike.
    func testAnotherBootLocksEvenPastTheStoredUptime() {
        let lock = AppLock(defaults: defaults, boot: "boot-A")
        lock.enabled = true
        lock.delay = 3600
        lock.didEnterBackground(at: t, uptimeNs: u)
        let later = t.addingTimeInterval(10)
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: later, uptimeNs: u + ns(10), boot: "boot-A"))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: later, uptimeNs: u + ns(10), boot: "boot-B"))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: later, uptimeNs: u + ns(10), boot: nil))

        lock.unlocked(at: t, uptimeNs: u)
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: later, uptimeNs: u + ns(10), boot: "boot-A"))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: later, uptimeNs: u + ns(10), boot: "boot-B"))
        defaults.removeObject(forKey: "barking.lock.leaseBoot")
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: later, uptimeNs: u + ns(10), boot: "boot-A"),
                      "a lease without its boot")
    }

    /// The app, same rule: a background time from another boot is elapsed.
    func testAppSeesAnotherBootAsElapsed() {
        let lock = AppLock(defaults: defaults, boot: "boot-A")
        lock.enabled = true
        lock.delay = 3600
        lock.didEnterBackground(at: t, uptimeNs: u)
        defaults.set("boot-B", forKey: "barking.lock.backgroundBoot")
        XCTAssertTrue(lock.needsUnlock(at: t.addingTimeInterval(10), uptimeNs: u + ns(10)))
    }

    func testBootSessionIsReadable() {
        let boot = AppLock.bootSession()
        XCTAssertNotNil(boot)
        XCTAssertEqual(boot, AppLock.bootSession())
    }

    /// A time left from an older version, without its monotonic twin: locked.
    func testBackgroundWithoutMonotonicTimeLocks() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 3600
        lock.didEnterBackground(at: t, uptimeNs: u)
        defaults.removeObject(forKey: "barking.lock.backgroundUptimeNs")
        XCTAssertTrue(lock.needsUnlock(at: t, uptimeNs: u))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t, uptimeNs: u))
    }

    /// The system's clock changed (`significantTimeChangeNotification`): locked
    /// at once, whatever the delay, until unlocked.
    func testSignificantTimeChangeLocks() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 3600
        lock.unlocked()
        XCTAssertTrue(lock.lockNow())
        XCTAssertTrue(lock.needsUnlock(at: t, uptimeNs: u))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t, uptimeNs: u))
        lock.unlocked()
        XCTAssertFalse(lock.needsUnlock(at: t, uptimeNs: u))
    }

    func testSignificantTimeChangeDoesNothingWithTheLockOff() {
        let lock = AppLock(defaults: defaults)
        XCTAssertFalse(lock.lockNow())
        XCTAssertFalse(lock.needsUnlock(at: t, uptimeNs: u))
        XCTAssertFalse(defaults.bool(forKey: "barking.lock.locked"))
    }

    /// F9, the extension: the clock set back neither reopens a backgrounded
    /// app nor stretches the foreground lease.
    func testExtensionClockSetBackIsLocked() {
        let lock = AppLock(defaults: defaults)
        lock.enabled = true
        lock.delay = 300
        lock.didEnterBackground(at: t, uptimeNs: u)
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(10), uptimeNs: u + ns(10)))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(-86_400), uptimeNs: u + ns(10)))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t, uptimeNs: u + ns(300)))

        // The app died in the foreground: its lease runs on the monotonic clock too.
        lock.unlocked(at: t, uptimeNs: u)
        XCTAssertFalse(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(10), uptimeNs: u + ns(10)))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t.addingTimeInterval(-86_400), uptimeNs: u + ns(10)))
        XCTAssertTrue(AppLock.isLocked(defaults: defaults, at: t, uptimeNs: u + ns(AppLock.leaseDuration)))
    }
}
