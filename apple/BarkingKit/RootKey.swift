import Foundation
import LocalAuthentication
import Security

/// This device's protection key of the root seed (security review M4): 32
/// random bytes the core seals the seed to (`Device.protectRoot`). Kept
/// behind the owner's presence, so neither a stolen database nor the
/// notification extension can open the root.
///
/// Two slots (spec PQ §4): the key of the hybrid seal, and the legacy key
/// of the seal before it, kept only until the seed has moved to a new key
/// (`RootGuard`), then deleted.
public protocol RootKeyStoring: Sendable {
    /// The phone has a passcode: without one, the key cannot be stored.
    var canProtect: Bool { get }
    /// Draws and stores a new key in place of any existing one (the legacy
    /// key stays); throws if it cannot be stored (no passcode).
    func create() throws -> Data
    /// The key is stored, read without asking anything.
    func exists() throws -> Bool
    /// The key, after Face ID or the passcode (none asked when `Owner` has
    /// just checked); `nil` when it is gone. `RootKey.Cancelled` when the
    /// owner cancels or fails. Blocks while the prompt is up: never call it
    /// on the main thread.
    func read(reason: String) throws -> Data?
    /// Deleting a missing key is not an error. The legacy key stays.
    func delete() throws
    /// The legacy key is stored, read without asking anything.
    func legacyExists() throws -> Bool
    /// The legacy key, as `read`.
    func readLegacy(reason: String) throws -> Data?
    /// Deleting a missing legacy key is not an error.
    func deleteLegacy() throws
}

public enum RootKey {
    /// The owner cancelled Face ID or the passcode, or failed it.
    public struct Cancelled: Error {}
    public struct Failure: Error, Equatable { public let status: OSStatus }
}

/// The generic password `root-protection-v2` (the legacy key:
/// `root-protection`): "when passcode set, this device only", user presence
/// required. In the app's own keychain group: the extension, which shares
/// only `BarkingKeychainGroup`, never sees it. iOS deletes it if the
/// passcode is removed (`resealRoot` then).
public struct RootKeyStore: RootKeyStoring {
    static let service = "com.nakocorp.barking.root"
    static let account = "root-protection-v2"
    static let legacyAccount = "root-protection"

    let accessGroup: String?

    public init(accessGroup: String?) { self.accessGroup = accessGroup }

    /// The app's own keychain group from the Info.plist (`$(AppIdentifierPrefix)`
    /// and the app's bundle id); `nil` when the build has no team prefix.
    static var appGroup: String? {
        guard let g = Bundle.main.object(forInfoDictionaryKey: "BarkingRootKeychainGroup") as? String,
              !g.hasPrefix("com.") else { return nil }
        return g
    }

    /// The app's key. UI tests and the unit tests' host never touch it:
    /// their phones would ask for Face ID nobody answers.
    public static var live: any RootKeyStoring {
        #if BARKING_DEV
        let info = ProcessInfo.processInfo
        if info.arguments.contains("-BarkingUITestReset") || info.environment["XCTestConfigurationFilePath"] != nil {
            return NoRootKey()
        }
        #endif
        return RootKeyStore(accessGroup: appGroup)
    }

    private func query(_ account: String = Self.account) -> [String: Any] {
        var q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: account,
            kSecUseDataProtectionKeychain as String: true,
        ]
        if let accessGroup { q[kSecAttrAccessGroup as String] = accessGroup }
        return q
    }

    public var canProtect: Bool {
        var error: NSError?
        let ok = LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: &error)
        return ok || (error as? LAError)?.code != .passcodeNotSet
    }

    public func create() throws -> Data {
        try delete()
        var bytes = [UInt8](repeating: 0, count: 32)
        let drawn = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        guard drawn == errSecSuccess else { throw RootKey.Failure(status: drawn) }
        defer { _ = memset_s(&bytes, bytes.count, 0, bytes.count) }
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(
            nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .userPresence, &error)
        else { throw error!.takeRetainedValue() as Error }
        let key = Data(bytes)
        var q = query()
        q[kSecValueData as String] = key
        q[kSecAttrAccessControl as String] = access
        let status = SecItemAdd(q as CFDictionary, nil)
        guard status == errSecSuccess else { throw RootKey.Failure(status: status) }
        return key
    }

    public func exists() throws -> Bool { try exists(account: Self.account) }

    public func legacyExists() throws -> Bool { try exists(account: Self.legacyAccount) }

    private func exists(account: String) throws -> Bool {
        // Attributes only, and no prompt: an item behind the owner's
        // presence answers "interaction not allowed", which still means it is there.
        let ctx = LAContext()
        ctx.interactionNotAllowed = true
        var q = query(account)
        q[kSecReturnAttributes as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        q[kSecUseAuthenticationContext as String] = ctx
        var item: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &item)
        return try Self.exists(status: status)
    }

    static func exists(status: OSStatus) throws -> Bool {
        switch status {
        case errSecSuccess, errSecInteractionNotAllowed: return true
        case errSecItemNotFound: return false
        default: throw RootKey.Failure(status: status)
        }
    }

    public func read(reason: String) throws -> Data? { try read(reason: reason, account: Self.account) }

    public func readLegacy(reason: String) throws -> Data? { try read(reason: reason, account: Self.legacyAccount) }

    private func read(reason: String, account: String) throws -> Data? {
        // The context `Owner` has just evaluated opens the item without a
        // second prompt (the app lock, then the root, one Face ID).
        let ctx = AuthContexts.recent() ?? LAContext()
        ctx.localizedReason = reason
        var q = query(account)
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        q[kSecUseAuthenticationContext as String] = ctx
        var item: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &item)
        return try Self.read(status: status, item: item)
    }

    static func read(status: OSStatus, item: CFTypeRef?) throws -> Data? {
        switch status {
        case errSecSuccess:
            guard let data = item as? Data, data.count == 32 else { return nil }
            return data
        case errSecItemNotFound: return nil
        case errSecUserCanceled, errSecAuthFailed, errSecInteractionNotAllowed: throw RootKey.Cancelled()
        default: throw RootKey.Failure(status: status)
        }
    }

    public func delete() throws { try delete(account: Self.account) }

    public func deleteLegacy() throws { try delete(account: Self.legacyAccount) }

    private func delete(account: String) throws {
        let status = SecItemDelete(query(account) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw RootKey.Failure(status: status)
        }
    }
}

/// No protection key can be kept (UI tests, the unit tests' host): the root
/// stays as before, protected like the device's data.
public struct NoRootKey: RootKeyStoring {
    public init() {}
    public var canProtect: Bool { false }
    public func create() throws -> Data { throw RootKey.Failure(status: errSecNotAvailable) }
    public func exists() throws -> Bool { false }
    public func read(reason: String) throws -> Data? { nil }
    public func delete() throws {}
    public func legacyExists() throws -> Bool { false }
    public func readLegacy(reason: String) throws -> Data? { nil }
    public func deleteLegacy() throws {}
}

/// The last `LAContext` `Owner.check` evaluated, for a few seconds: the
/// root key read right after reuses it instead of asking again.
public enum AuthContexts {
    /// How long a check stands for the root key.
    static let reuse: TimeInterval = 10

    private final class Slot: @unchecked Sendable {
        let lock = NSLock()
        var context: LAContext?
        var at: Date = .distantPast
    }

    private static let slot = Slot()

    static func remember(_ context: LAContext, at date: Date = Date()) {
        slot.lock.withLock {
            slot.context = context
            slot.at = date
        }
    }

    /// The context evaluated less than `reuse` seconds ago; nil otherwise.
    static func recent(at date: Date = Date()) -> LAContext? {
        slot.lock.withLock {
            guard let c = slot.context, date.timeIntervalSince(slot.at) < reuse else { return nil }
            return c
        }
    }

    /// After the app is left: nothing is reused across a return.
    public static func forget() {
        slot.lock.withLock {
            slot.context = nil
            slot.at = .distantPast
        }
    }
}
