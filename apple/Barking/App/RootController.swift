import BarkingKit
import Foundation
import Observation
import UIKit

/// The root's protection as the screens see it (security review M4): the
/// rescue key and the identity are locked behind Face ID or the passcode
/// on this iPhone. Provisions the key in front, unlocks the root when the
/// app comes back, locks it when the app leaves.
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
    /// The app lock: never prompt while its cover is up.
    weak var lock: LockController?
    /// An unlock was tried since the app came back: a cancel does not
    /// prompt again (the prompt itself makes the scene inactive then
    /// active), until the app is left. Operations that need the root ask again.
    private var tried = false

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
    /// is created if there is none yet, then the root opened once.
    func activated(_ core: CoreService) async {
        guard canPrompt else { return }
        await guardian.provision(core)
        if !tried {
            tried = true
            apply(await guardian.unlock(core, reason: Self.reason))
        }
        await refresh(core)
    }

    /// The app is left: the core forgets the key until the next return.
    func backgrounded(_ core: CoreService) async {
        tried = false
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
        tried = true
        let outcome = await guardian.unlock(core, reason: Self.reason)
        apply(outcome)
        await refresh(core)
        return outcome
    }

    /// An operation found the root locked: Face ID again, whatever an
    /// earlier cancel did. `false` keeps the operation's `RootLocked`.
    func unlockOnDemand(_ core: CoreService) async -> Bool {
        guard canPrompt else { return false }
        let outcome = await guardian.unlock(core, reason: Self.reason)
        apply(outcome)
        await refresh(core)
        return outcome == .unlocked || outcome == .notNeeded
    }

    private var canPrompt: Bool { mayPrompt() && lock?.locked != true }

    private var keyGone = false

    private func apply(_ outcome: RootGuard.Unlock) {
        switch outcome {
        case .keyMissing: keyGone = true
        case .unlocked: keyGone = false
        default: break
        }
    }

    /// Reads the state again (Security settings shows it).
    func refresh(_ core: CoreService) async {
        guard let state = try? await core.rootState() else { return }
        switch state {
        case RootState.none: status = .notHeld
        case .unprotected: status = .unprotected
        case .unlocked: status = .unlocked
        case .locked:
            let missing = keyGone ? true : await guardian.keyMissing(core)
            status = missing ? .keyMissing : .locked
        }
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
            tried = true
            await refresh(core)
            return .done
        } catch BarkingError.InvalidInput {
            return .wrongPhrase
        } catch {
            return .failed
        }
    }
}
