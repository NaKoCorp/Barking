import Foundation

/// An operation that needs the root, run again once after the root is
/// unlocked when it found it locked (`BarkingError.RootLocked`). A refused
/// unlock (cancelled, the app not in front) throws `RootLocked` as it came.
public enum RootRetry {
    /// Runs on the caller's actor (`isolation`): the closures never leave it.
    public static func run<T>(isolation: isolated (any Actor)? = #isolation, unlock: () async -> Bool,
                              _ operation: () async throws -> T) async throws -> T {
        do {
            return try await operation()
        } catch BarkingError.RootLocked {
            guard await unlock() else { throw BarkingError.RootLocked }
            return try await operation()
        }
    }
}

/// The app's side of the root's protection (security review M4): creates
/// the protection key and seals the seed with it, opens the root with it
/// after Face ID or the passcode, and seals it again from the phrase when
/// the key is gone. Never used by the notification extension.
public actor RootGuard {
    /// What an unlock came to.
    public enum Unlock: Equatable, Sendable {
        case unlocked
        /// Not locked: nothing to open (no root here, or held unprotected).
        case notNeeded
        /// The owner cancelled or failed: the root stays locked, nothing shown.
        case cancelled
        /// The key is gone, or no longer opens the seed: only the phrase can
        /// seal it again (`reseal`).
        case keyMissing
        case failed
    }

    /// The core's `Crypto` as the FFI words it (`Internal`): the key does
    /// not open the seed. Any other `Internal` may pass and never offers a reseal.
    static let wrongKey = "cryptographic error"

    private let keys: any RootKeyStoring
    /// The unlock in flight: concurrent callers share it (one prompt).
    private var unlocking: Task<Unlock, Never>?

    public init(keys: any RootKeyStoring) { self.keys = keys }

    /// The phone has a passcode: the root can be protected.
    public nonisolated var canProtect: Bool { keys.canProtect }

    /// Without a protection key yet and with a passcode on the phone: a new
    /// key, stored first, then the seed sealed to it (a key that was never
    /// saved never seals anything). On every device, linked ones too: a seed
    /// received later is sealed at once. Returns the state after.
    @discardableResult
    public func provision(_ core: CoreService) async -> RootState? {
        guard let protected = try? await core.rootProtected() else { return nil }
        guard !protected, keys.canProtect else { return try? await core.rootState() }
        // A key left by an earlier identity seals nothing: replaced.
        guard var key = try? keys.create() else { return try? await core.rootState() }
        defer { key.wipe() }
        do {
            let state = try await core.protectRoot(key)
            // A legacy key sealed nothing here (the core counts one that
            // seals a seed as protected): it goes.
            try? keys.deleteLegacy()
            return state
        } catch {
            // Nothing was sealed: the next launch starts again.
            try? keys.delete()
            return try? await core.rootState()
        }
    }

    /// Opens a locked root: the key after Face ID or the passcode (`reason`),
    /// then the core keeps it in memory until `lock`.
    public func unlock(_ core: CoreService, reason: String) async -> Unlock {
        if let unlocking { return await unlocking.value }
        let task = Task { await self.runUnlock(core, reason: reason) }
        unlocking = task
        let outcome = await task.value
        unlocking = nil
        return outcome
    }

    private func runUnlock(_ core: CoreService, reason: String) async -> Unlock {
        guard let state = try? await core.rootState() else { return .failed }
        guard state == RootState.locked else { return .notNeeded }
        if (try? keys.legacyExists()) == true {
            let outcome = await migrate(core, reason: reason)
            // The legacy key opens nothing, and a new key is stored: the
            // seed moved to it before the legacy key was deleted.
            guard outcome == .keyMissing, (try? keys.exists()) == true else { return outcome }
            try? keys.deleteLegacy()
        }
        let read = await readKey(reason: reason, legacy: false)
        switch read {
        case .failure(let error):
            return error is RootKey.Cancelled ? .cancelled : .failed
        case .success(nil):
            return .keyMissing
        case .success(var key?):
            defer { key.wipe() }
            do {
                _ = try await core.unlockRoot(key)
                return .unlocked
            } catch BarkingError.Internal(let detail) where detail == Self.wrongKey {
                // The stored key does not open the seed: as good as gone.
                return .keyMissing
            } catch {
                return .failed
            }
        }
    }

    /// Opens the root with the legacy key (spec PQ §4): the core answers
    /// `needsNewKey`, a new key is stored, the seed moves to it in one
    /// transaction, and only then is the legacy key deleted. Cut short
    /// anywhere, the legacy key still opens the seed at the next unlock.
    private func migrate(_ core: CoreService, reason: String) async -> Unlock {
        let read = await readKey(reason: reason, legacy: true)
        switch read {
        case .failure(let error):
            return error is RootKey.Cancelled ? .cancelled : .failed
        case .success(nil):
            return .keyMissing
        case .success(var key?):
            defer { key.wipe() }
            do {
                switch try await core.unlockRoot(key) {
                case .unlocked:
                    return .unlocked
                case .migrated:
                    // A seed sealed with the legacy key beside the new one,
                    // sealed again to it: the legacy key opens nothing more.
                    try? keys.deleteLegacy()
                    return .unlocked
                case .needsNewKey:
                    guard var newKey = try? keys.create() else { return .failed }
                    defer { newKey.wipe() }
                    // Any error here keeps the legacy key: it opened the
                    // seed a moment ago and still does.
                    guard (try? await core.unlockRoot(key, newKey: newKey)) == .migrated else { return .failed }
                    try? keys.deleteLegacy()
                    return .unlocked
                }
            } catch BarkingError.Internal(let detail) where detail == Self.wrongKey {
                return .keyMissing
            } catch {
                return .failed
            }
        }
    }

    /// Reads a key off the actor: the read blocks while the prompt is up.
    private func readKey(reason: String, legacy: Bool) async -> Result<Data?, any Error> {
        let keys = self.keys
        return await Task.detached { () -> Result<Data?, any Error> in
            Result { legacy ? try keys.readLegacy(reason: reason) : try keys.read(reason: reason) }
        }.value
    }

    /// The root is sealed and its key gone (`keyMissing`, or no key stored,
    /// legacy or not).
    public func keyMissing(_ core: CoreService) async -> Bool {
        guard (try? await core.rootState()) == RootState.locked else { return false }
        return (try? keys.exists()) == false && (try? keys.legacyExists()) == false
    }

    /// Seals the root again from the 24-word `phrase` to a new key, when the
    /// old one is gone. `InvalidInput` for another identity's phrase; the new
    /// key is then deleted.
    @discardableResult
    public func reseal(_ core: CoreService, phrase: String) async throws -> RootState {
        var key = try keys.create()
        defer { key.wipe() }
        do {
            let state = try await core.resealRoot(phrase: phrase, key: key)
            // The seed is sealed to the new key alone.
            try? keys.deleteLegacy()
            return state
        } catch {
            try? keys.delete()
            throw error
        }
    }

    /// The app leaves the screen: the core forgets the key.
    public func lock(_ core: CoreService) async {
        await core.lockRoot()
    }
}
