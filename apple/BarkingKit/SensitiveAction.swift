import Foundation

/// The steps that need the owner's Face ID, Touch ID or passcode first
/// (spec B10): the one list, and the one way to ask. No screen of its own:
/// the system prompt opens at once with the reason that names the action,
/// and a refusal changes nothing.
public enum SensitiveAction: Sendable, CaseIterable {
    case link, transferAdmin, removeDevice, disconnect, handOver, exportPhrase, changeLock, lengthenLockDelay, backup

    /// What the prompt says (spec B11 for linking, the admin and the delay).
    public func reason(bundle: Bundle = .main) -> String {
        switch self {
        case .link: String(localized: "Link a new device", bundle: bundle)
        case .transferAdmin: String(localized: "Make this device admin", bundle: bundle)
        case .lengthenLockDelay: String(localized: "Lengthen the lock delay", bundle: bundle)
        case .exportPhrase: String(localized: "Export your recovery phrase", bundle: bundle)
        case .changeLock: String(localized: "Change the lock", bundle: bundle)
        case .removeDevice, .disconnect, .handOver, .backup: String(localized: "Confirm it is you", bundle: bundle)
        }
    }

    /// Asks the owner for `action`. `reason` replaces the action's own when
    /// a step says more (the backup's three steps); `owner` is replaced in tests.
    /// On the main actor, with the screens' models that hold `owner`.
    @MainActor
    public static func confirm(
        _ action: SensitiveAction,
        reason: String? = nil,
        owner: (String) async -> Bool = Owner.check
    ) async -> Bool {
        await owner(reason ?? action.reason())
    }
}
