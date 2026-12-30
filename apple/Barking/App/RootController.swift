import BarkingKit
import Foundation
import Observation
import UIKit

/// The root's protection as the screens see it (security review M4): the
/// rescue key and the identity are locked behind Face ID or the passcode
/// on this iPhone. Provisions the key in front, unlocks the root only when
/// an operation needs it (or on the app lock's own check), locks it when
/// the app leaves.
@MainActor @Observable
final class RootController {
    /// What Security settings shows.
    enum Status: Equatable {
        case unknown
        /// This device does not hold the root (a linked device): its key
        /// waits for a seed it may receive.
        case notHeld
        /// No protection key: no passcode on the phone (or it could not be kept).
        case unprotected
        /// Protected, not open now (Face ID cancelled).
        case locked
        /// Protected and its key gone (the passcode was removed): the phrase
        /// seals it again.
        case keyMissing
        case unlocked
    }

    private(set) var status: Status = .unknown
    private let guardian: RootGuard
    /// Whether the app is in front and may ask Face ID (not under the
    /// lock cover: its own check comes first, and the root reuses it).
    /// Inactive counts as in front: an owner check just before (a prompt
    /// makes the scene inactive) must not refuse the root's unlock.
    var mayPrompt: @MainActor () -> Bool = { UIApplication.shared.applicationState != .background }
    /// Whether the app is in front for good, not on its way back.
    var isInFront: @MainActor () -> Bool = { UIApplication.shared.applicationState == .active }
    /// The app lock: never prompt while its cover is up.
    weak var lock: LockController?
    /// The owner was just checked (the app lock's cover lifted): the root
    /// opens on that check, without a prompt of its own.
    var ownerJustChecked: @MainActor () -> Bool = { AuthContexts.fresh }

    init(keys: any RootKeyStoring = RootKeyStore.live) {
        guardian = RootGuard(keys: keys)
    }

    static var reason: String { String(localized: "Unlock your identity") }

    /// Hands `core` the unlock its root operations use when they find the
    /// root locked (`RootRetry`): only in front, never under the lock cover.
    func attach(_ core: CoreService) async {
        await core.setRootUnlocker { [weak self] in
            await self?.unlockOnDemand(core) ?? false
        }
    }

    /// The app is in front (launch, return, the lock cover lifted): the key
    /// is created if there is none yet. No Face ID of its own: messages never
    /// need the root, and the operations that do (the code, a device linked
    /// or removed, a name changed) ask for it then (`unlockOnDemand`). Only
    /// the app lock's check, just passed, opens it now, at no extra prompt.
    func activated(_ core: CoreService) async {
        guard canPrompt else { return }
        await guardian.provision(core)
        if ownerJustChecked() { apply(await guardian.unlock(core, reason: Self.reason)) }
        await refresh(core)
    }

    /// The app is left: a rescue ends, and the core forgets the key until the
    /// next return.
    func backgrounded(_ core: CoreService) async {
        await core.leftForeground()
        AuthContexts.forget()
        await guardian.lock(core)
        await refresh(core)
    }

    /// Onboarding's lock step: makes the key and seals the root, closes it,
    /// then opens it once behind Face ID or the passcode, so the system
    /// prompt comes while the screen says why (and a key that does not
    /// open shows now, not at the first return to the app). `nil` when
    /// nothing could be locked (no passcode) or no prompt may show.
    func lockNow(_ core: CoreService) async -> RootGuard.Unlock? {
        guard canPrompt, canProtect else { return nil }
        _ = await guardian.provision(core)
        guard (try? await core.rootProtected()) == true else {
            await refresh(core)
            return nil
        }
        await guardian.lock(core)
        return await open(core).outcome
    }

    /// Opens the root behind Face ID or the passcode. `closed`: the app was
    /// left meanwhile, and `backgrounded` may have run before the key got
    /// there, so it is forgotten again.
    private func open(_ core: CoreService) async -> (outcome: RootGuard.Unlock, closed: Bool) {
        let outcome = await guardian.unlock(core, reason: Self.reason)
        apply(outcome)
        let left = !mayPrompt()
        if left { await guardian.lock(core) }
        await refresh(core)
        return (outcome, left)
    }

    /// Opens the identity that `backgrounded` closed, once the app is back.
    /// False when refused there; left meanwhile, it waits for the next return.
    func reopenInFront(_ core: CoreService) async -> Bool {
        while true {
            while !isInFront() {
                do { try await Task.sleep(for: .milliseconds(200)) } catch { return false }
            }
            guard canPrompt else { return false }
            // `open` saw whether the app was left; by now it may be back.
            let (outcome, closed) = await open(core)
            if !closed { return Self.isOpen(outcome) }
        }
    }

    /// An operation found the root locked: Face ID now, whatever an
    /// earlier cancel did. `false` keeps the operation's `RootLocked`.
    func unlockOnDemand(_ core: CoreService) async -> Bool {
        guard canPrompt else { return false }
        let (outcome, closed) = await open(core)
        return !closed && Self.isOpen(outcome)
    }

    private static func isOpen(_ outcome: RootGuard.Unlock) -> Bool { outcome == .unlocked || outcome == .notNeeded }

    private var canPrompt: Bool { mayPrompt() && lock?.locked != true }

    private var keyGone = false

    private func apply(_ outcome: RootGuard.Unlock) {
        switch outcome {
        case .keyMissing: keyGone = true
        case .unlocked: keyGone = false
        default: break
        }
    }

    /// Reads the state again (Security settings shows it). Nil when it could
    /// not be read: `status` is then the last one known.
    @discardableResult
    func refresh(_ core: CoreService) async -> Status? {
        guard let state = try? await core.rootState() else { return nil }
        switch state {
        case RootState.none: status = .notHeld
        case .unprotected: status = .unprotected
        case .unlocked: status = .unlocked
        case .locked:
            let missing = keyGone ? true : await guardian.keyMissing(core)
            status = missing ? .keyMissing : .locked
        }
        return status
    }

    /// Whether the phone has a passcode (the screen says why it is not protected).
    var canProtect: Bool { guardian.canProtect }

    enum ResealOutcome: Equatable {
        case done
        /// Not the phrase of this identity.
        case wrongPhrase
        /// No passcode on the phone: nothing can keep a new key.
        case noPasscode
        case failed
    }

    /// Seals the root again from the 24 words to a new key.
    func reseal(_ core: CoreService, phrase: String) async -> ResealOutcome {
        guard canProtect else { return .noPasscode }
        do {
            try await guardian.reseal(core, phrase: phrase)
            keyGone = false
            await refresh(core)
            return .done
        } catch BarkingError.InvalidInput {
            return .wrongPhrase
        } catch {
            return .failed
        }
    }
}
