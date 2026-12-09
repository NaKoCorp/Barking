import Foundation

/// What the share sheet shows first (spec partie G, ruling "Verrouiller Barking").
public enum ShareGateState: Equatable, Sendable {
    /// The app lock holds: the locked view, nothing read past it.
    case locked
    /// No device yet, a wipe under way or the database gone: "Open Barking to get started".
    case notReady
    /// The sheet.
    case open
}

/// Decides the share sheet's first view. The lock is read first and alone:
/// while it holds, neither the container nor the key is looked at. The
/// extension never writes the lock's defaults; `unlocked` is its own owner
/// check, which does not unlock the app.
public enum ShareGate {
    /// `isLocked`: the app lock as the extension reads it. `allowsContent`:
    /// no wipe under way and the database in place. `hasKey`: the identity's
    /// key is there (a keychain still locked after a reboot counts as no key).
    public static func state(unlocked: Bool = false,
                             isLocked: () -> Bool = ShareGate.liveIsLocked,
                             allowsContent: () -> Bool = ShareGate.liveAllowsContent,
                             hasKey: () throws -> Bool = ShareGate.liveHasKey) -> ShareGateState {
        if !unlocked, isLocked() { return .locked }
        guard allowsContent() else { return .notReady }
        guard (try? hasKey()) == true else { return .notReady }
        return .open
    }

    public static func liveIsLocked() -> Bool { AppLock.isLockedForExtension }

    public static func liveAllowsContent() -> Bool { Wipe.allowsContent() }

    public static func liveHasKey() throws -> Bool { try DeviceFactory.keyStore.read() != nil }
}
