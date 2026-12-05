import Foundation
import LocalAuthentication

/// The app lock (spec §6.1): off by default, kept in the App Group's defaults
/// so that the notification extension can read it. The app is locked at a
/// cold start, and once the delay has run out when it comes back from the
/// background.
///
/// Time away is measured on the monotonic clock (spec B10, F9), which the
/// iPhone's Date & Time setting does not move, within one boot: a wall
/// clock set back, or another boot (a restart), counts as the delay run out.
public final class AppLock: @unchecked Sendable {
    /// What the picker offers, in seconds: immediately, 1 min, 5 min, 1 h.
    public static let delays: [TimeInterval] = [0, 60, 300, 3600]

    enum Key {
        static let enabled = "barking.lock.enabled"
        static let delay = "barking.lock.delay"
        static let backgroundAt = "barking.lock.backgroundAt"
        /// `uptimeNs()` when the app left, next to `backgroundAt`.
        static let backgroundUptimeNs = "barking.lock.backgroundUptimeNs"
        /// `bootSession()` when the app left: a monotonic time only compares
        /// within one boot.
        static let backgroundBoot = "barking.lock.backgroundBoot"
        static let locked = "barking.lock.locked"
        /// The last time the app in the foreground said it is open, on both
        /// clocks; the word holds `leaseDuration`, so a crash cannot leave it
        /// open for good.
        static let leaseAt = "barking.lock.leaseAt"
        static let leaseUptimeNs = "barking.lock.leaseUptimeNs"
        static let leaseBoot = "barking.lock.leaseBoot"
    }

    /// This boot of the phone (`kern.bootsessionuuid`), the same in every
    /// process. Not `kern.boottime`: that one moves with the wall clock.
    public static func bootSession() -> String? {
        var size = 0
        guard sysctlbyname("kern.bootsessionuuid", nil, &size, nil, 0) == 0, size > 1 else { return nil }
        var buffer = [CChar](repeating: 0, count: size)
        guard sysctlbyname("kern.bootsessionuuid", &buffer, &size, nil, 0) == 0 else { return nil }
        let id = String(decoding: buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }, as: UTF8.self)
        return id.isEmpty ? nil : id
    }

    /// Nanoseconds since the phone started, sleep included, the same in every
    /// process: `clock_gettime_nsec_np(CLOCK_MONOTONIC)` on Darwin.
    public static func uptimeNs() -> UInt64 { clock_gettime_nsec_np(CLOCK_MONOTONIC) }

    private let defaults: UserDefaults
    /// This process's boot (`bootSession()`), written with every time.
    private let boot: String?
    private let state = NSLock()
    /// This launch has been unlocked since the last time the app was left.
    private var open = false

    /// A new instance is a cold start: locked while the lock is on.
    public init(defaults: UserDefaults, boot: String? = AppLock.bootSession()) {
        self.defaults = defaults
        self.boot = boot
        if defaults.bool(forKey: Key.enabled) {
            defaults.set(true, forKey: Key.locked)
        }
    }

    /// How long the app's word that it is open holds without a refresh.
    public static let leaseDuration: TimeInterval = 60
    /// How often the app in the foreground renews it.
    public static let leaseRefresh: TimeInterval = 20

    /// The one lock of the app, on the App Group's defaults (the app's own
    /// when the group is missing: only the extension must fail safe).
    public static let live = AppLock(defaults: groupDefaults ?? .standard)

    private static var groupDefaults: UserDefaults? {
        UserDefaults(suiteName: SharedPaths.appGroup)
    }

    public var enabled: Bool {
        get { defaults.bool(forKey: Key.enabled) }
        set {
            defaults.set(newValue, forKey: Key.enabled)
            // Turned on from inside the app: the app stays open.
            state.withLock { open = true }
            clear()
            refreshLease(at: Date())
        }
    }

    /// Seconds in the background before the app locks; one of `delays`.
    public var delay: TimeInterval {
        get { defaults.double(forKey: Key.delay) }
        set { defaults.set(newValue, forKey: Key.delay) }
    }

    /// The app left: the extension says "New message" once the delay has
    /// run out, on the same rule as the app.
    public func didEnterBackground(at date: Date, uptimeNs: UInt64 = AppLock.uptimeNs()) {
        defaults.set(date.timeIntervalSince1970, forKey: Key.backgroundAt)
        defaults.set(NSNumber(value: uptimeNs), forKey: Key.backgroundUptimeNs)
        set(boot, forKey: Key.backgroundBoot)
    }

    /// The app is open and says so for `leaseDuration` more.
    public func refreshLease(at date: Date, uptimeNs: UInt64 = AppLock.uptimeNs()) {
        defaults.set(date.timeIntervalSince1970, forKey: Key.leaseAt)
        defaults.set(NSNumber(value: uptimeNs), forKey: Key.leaseUptimeNs)
        set(boot, forKey: Key.leaseBoot)
    }

    private func set(_ boot: String?, forKey key: String) {
        if let boot { defaults.set(boot, forKey: key) } else { defaults.removeObject(forKey: key) }
    }

    public func needsUnlock(at date: Date, uptimeNs: UInt64 = AppLock.uptimeNs()) -> Bool {
        guard enabled else { return false }
        if !state.withLock({ open }) { return true }
        return Self.elapsed(defaults: defaults, now: date, uptimeNs: uptimeNs, boot: boot)
    }

    /// The app is active again: locks it if the delay has run out, else
    /// forgets the time spent away. Returns whether it is now locked.
    @discardableResult
    public func didBecomeActive(at date: Date, uptimeNs: UInt64 = AppLock.uptimeNs()) -> Bool {
        if needsUnlock(at: date, uptimeNs: uptimeNs) {
            state.withLock { open = false }
            defaults.set(true, forKey: Key.locked)
            return true
        }
        clearBackground()
        refreshLease(at: date, uptimeNs: uptimeNs)
        return false
    }

    /// The system's clock changed (`significantTimeChangeNotification`): no
    /// time measured so far can be trusted, the app locks at once. Returns
    /// whether it is now locked (never with the lock off).
    @discardableResult
    public func lockNow() -> Bool {
        guard enabled else { return false }
        state.withLock { open = false }
        defaults.set(true, forKey: Key.locked)
        return true
    }

    public func unlocked(at date: Date = Date(), uptimeNs: UInt64 = AppLock.uptimeNs()) {
        state.withLock { open = true }
        clear()
        refreshLease(at: date, uptimeNs: uptimeNs)
    }

    private func clear() {
        defaults.set(false, forKey: Key.locked)
        clearBackground()
    }

    private func clearBackground() {
        defaults.removeObject(forKey: Key.backgroundAt)
        defaults.removeObject(forKey: Key.backgroundUptimeNs)
        defaults.removeObject(forKey: Key.backgroundBoot)
    }

    /// The app has been away for its delay: false while it has not left.
    static func elapsed(defaults: UserDefaults, now: Date, uptimeNs: UInt64, boot: String?) -> Bool {
        guard defaults.object(forKey: Key.backgroundAt) != nil else { return false }
        return passed(defaults.double(forKey: Key.delay), since: defaults.double(forKey: Key.backgroundAt),
                      uptimeNs: defaults.object(forKey: Key.backgroundUptimeNs) as? NSNumber,
                      boot: defaults.string(forKey: Key.backgroundBoot),
                      now: now, nowUptimeNs: uptimeNs, nowBoot: boot)
    }

    /// `duration` has passed since an instant stored on both clocks and its
    /// boot. Measured on the monotonic clock, within one boot only: another
    /// or a missing boot (the phone restarted), a monotonic time behind the
    /// stored one, a wall clock behind the stored one (set back) or a
    /// missing monotonic time all count as passed.
    private static func passed(_ duration: TimeInterval, since wall: Double, uptimeNs stored: NSNumber?,
                               boot storedBoot: String?, now: Date, nowUptimeNs: UInt64, nowBoot: String?) -> Bool {
        guard let storedBoot, let nowBoot, storedBoot == nowBoot else { return true }
        guard let stored = stored?.uint64Value, nowUptimeNs >= stored else { return true }
        if now.timeIntervalSince1970 < wall { return true }
        return Double(nowUptimeNs - stored) >= duration * 1_000_000_000
    }

    /// What the extension asks: the lock is on and the app is not known to
    /// be open: it is locked, its delay in the background has run out, or
    /// its lease has (the app died while open). Same clocks as the app.
    public static func isLocked(defaults: UserDefaults, at date: Date = Date(),
                                uptimeNs: UInt64 = AppLock.uptimeNs(),
                                boot: String? = AppLock.bootSession()) -> Bool {
        guard defaults.bool(forKey: Key.enabled) else { return false }
        if defaults.bool(forKey: Key.locked) { return true }
        if defaults.object(forKey: Key.backgroundAt) != nil {
            return elapsed(defaults: defaults, now: date, uptimeNs: uptimeNs, boot: boot)
        }
        guard defaults.object(forKey: Key.leaseAt) != nil else { return true }
        return passed(leaseDuration, since: defaults.double(forKey: Key.leaseAt),
                      uptimeNs: defaults.object(forKey: Key.leaseUptimeNs) as? NSNumber,
                      boot: defaults.string(forKey: Key.leaseBoot),
                      now: date, nowUptimeNs: uptimeNs, nowBoot: boot)
    }

    /// Without the group's defaults the lock cannot be read: locked.
    public static var isLockedForExtension: Bool {
        guard let defaults = groupDefaults else { return true }
        return isLocked(defaults: defaults)
    }

    /// A phone with no passcode cannot lock the app: nothing would unlock it.
    public static func canEnable() -> Bool {
        #if BARKING_DEV
        if ProcessInfo.processInfo.arguments.contains("-BarkingUITestReset") { return true }
        #endif
        var error: NSError?
        let ok = LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: &error)
        return ok || (error as? LAError)?.code != .passcodeNotSet
    }
}
