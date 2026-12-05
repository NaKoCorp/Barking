import BarkingKit
import Foundation
import Observation
import SwiftUI

/// The app lock as the screens see it (spec §6.1): whether the cover shows
/// and the two settings. The state itself lives in `AppLock`, in the App
/// Group, where the notification extension reads it.
@MainActor @Observable
final class LockController {
    private let lock: AppLock
    /// The app is locked: only `unlock()` (after `Owner.check()`) opens it.
    private(set) var locked: Bool
    private(set) var enabled: Bool
    private(set) var phase: ScenePhase = .active
    /// What Settings shows; `reload` sets it without writing it back.
    private var storedDelay: TimeInterval
    /// Face ID for a longer delay is up: the picker waits for it.
    private var askingDelay = false
    /// Asks the owner for a longer delay from the picker; replaced in tests.
    private let owner: (String) async -> Bool
    /// The picker's last longer delay, waiting for the owner (tests await it).
    private(set) var pendingDelay: Task<Bool, Never>?
    /// Set from Settings' picker: see `setDelay`. A shorter delay is saved
    /// at once; until a longer one is confirmed the getter keeps the stored
    /// one, so the picker shows it.
    var delay: TimeInterval {
        get { storedDelay }
        set {
            if newValue <= storedDelay { save(newValue) } else { pendingDelay = Task { await setDelay(newValue) } }
        }
    }

    init(lock: AppLock = .live, now: Date = Date(), owner: @escaping (String) async -> Bool = Owner.check) {
        self.lock = lock
        self.owner = owner
        locked = lock.needsUnlock(at: now)
        enabled = lock.enabled
        storedDelay = lock.delay
    }

    enum Change: Equatable {
        case changed
        /// A phone without a passcode: nothing could unlock the app.
        case noPasscode
        /// Face ID, Touch ID or the passcode failed or was cancelled.
        case denied
    }

    /// Turns the lock on or off, after the owner is checked: nobody else may
    /// loosen it, and a stranger may not tighten it either. A refusal changes
    /// and saves nothing.
    func setEnabled(
        _ on: Bool,
        canEnable: () -> Bool = { AppLock.canEnable() },
        owner: () async -> Bool = { await SensitiveAction.confirm(.changeLock) }
    ) async -> Change {
        if on, !canEnable() { return .noPasscode }
        guard await owner() else { return .denied }
        lock.enabled = on
        enabled = on
        locked = false
        return .changed
    }

    /// A longer delay loosens the lock (F29): only the owner may, and a
    /// refusal saves nothing and shows nothing: the picker reads the stored
    /// value, which never changed. A shorter one is saved at once. Returns
    /// whether it was saved. `owner` replaces the controller's one.
    @discardableResult
    func setDelay(_ value: TimeInterval, owner: ((String) async -> Bool)? = nil) async -> Bool {
        guard value != storedDelay else { return true }
        if value > storedDelay {
            guard !askingDelay else { return false }
            askingDelay = true
            defer { askingDelay = false }
            guard await SensitiveAction.confirm(.lengthenLockDelay, owner: owner ?? self.owner) else { return false }
        }
        save(value)
        return true
    }

    private func save(_ value: TimeInterval) {
        storedDelay = value
        lock.delay = value
    }

    /// The cover goes up whenever the lock is on and the app is not active
    /// (the app switcher shows it), whatever the delay, and stays while locked.
    var covered: Bool { locked || (enabled && phase != .active) }

    func phaseChanged(to phase: ScenePhase, now: Date = Date(), uptimeNs: UInt64 = AppLock.uptimeNs()) {
        self.phase = phase
        switch phase {
        case .background: lock.didEnterBackground(at: now, uptimeNs: uptimeNs)
        case .active: if lock.didBecomeActive(at: now, uptimeNs: uptimeNs) { locked = true }
        default: break
        }
    }

    /// The system's clock changed (`significantTimeChangeNotification`): the
    /// time away cannot be trusted, the app locks at once (F9).
    func significantTimeChange() {
        if lock.lockNow() { locked = true }
    }

    /// Asks for the owner once the lock screen is up; "Unlock" asks again.
    func promptIfLocked(owner: () async -> Bool = { await Owner.check(reason: String(localized: "Unlock Barking")) }) async {
        guard locked else { return }
        if await owner() { unlock() }
    }

    /// While the app is active, renews the lease the extension reads, so
    /// that a crash leaves it open for a minute at most.
    func keepOpen(every interval: Duration = .seconds(AppLock.leaseRefresh)) async {
        while !Task.isCancelled {
            if enabled, !locked { lock.refreshLease(at: Date()) }
            try? await Task.sleep(for: interval)
        }
    }

    func unlock() {
        lock.unlocked()
        locked = false
    }

    /// After an erase: the settings are gone with the rest. Reads only: a
    /// write here would put a `barking.lock.` key back after the wipe.
    func reload() {
        enabled = lock.enabled
        storedDelay = lock.delay
        locked = lock.needsUnlock(at: Date())
    }
}
