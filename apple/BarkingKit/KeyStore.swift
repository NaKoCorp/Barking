import Foundation
import Security

/// Keychain items by account: the `KeyStore`'s storage.
public protocol KeyEntries: Sendable {
    /// `nil` if missing; `KeyStore.Locked` before the first unlock.
    func get(_ account: String) throws -> Data?
    /// Fails with `errSecDuplicateItem` if the item exists.
    func add(_ account: String, _ value: Data) throws
    /// Deleting a missing item is not an error.
    func delete(_ account: String) throws
}

/// Generic passwords of one service, shared with the extension, "after first
/// unlock, this device only".
struct KeychainEntries: KeyEntries {
    let service: String
    let accessGroup: String?

    private func query(_ account: String) -> [String: Any] {
        var q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecUseDataProtectionKeychain as String: true,
        ]
        if let accessGroup { q[kSecAttrAccessGroup as String] = accessGroup }
        return q
    }

    func get(_ account: String) throws -> Data? {
        var q = query(account)
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &item)
        return try Self.result(status: status, item: item)
    }

    static func result(status: OSStatus, item: CFTypeRef?) throws -> Data? {
        switch status {
        case errSecSuccess: return item as? Data
        case errSecItemNotFound: return nil
        case errSecInteractionNotAllowed: throw KeyStore.Locked()
        default: throw KeyStore.Failure(status: status)
        }
    }

    func add(_ account: String, _ value: Data) throws {
        var q = query(account)
        q[kSecValueData as String] = value
        q[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(q as CFDictionary, nil)
        guard status == errSecSuccess else { throw KeyStore.Failure(status: status) }
    }

    func delete(_ account: String) throws {
        let status = SecItemDelete(query(account) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw KeyStore.Failure(status: status)
        }
    }
}

/// The database key (spec iOS foundations §4.2, spec §7): 32 random bytes,
/// wrapped by the Secure Enclave (`db-key-wrapped`). Without an enclave it
/// stays in clear in the keychain (`db-key`), as before; a clear key left by
/// an earlier version is wrapped at its first read.
public struct KeyStore: Sendable {
    public struct Failure: Error, Equatable { public let status: OSStatus }
    /// `db-key-wrapped` exists but does not unwrap (enclave key missing:
    /// backup restored on another iPhone). Nothing is overwritten.
    public struct Unavailable: Error {}
    /// From a `KeyWrapper`: no wrapping key at all. The only unwrap failure
    /// that makes the data unreadable for good.
    public struct WrappingKeyGone: Error {}
    /// The keychain refuses reads before the first unlock after a reboot:
    /// not "no key". The app retries once unlocked; nothing is opened.
    public struct Locked: Error {}

    /// The key in clear: written when there is no enclave or wrapping fails,
    /// wrapped (then deleted) at a later read once a wrapper works.
    static let clearAccount = "db-key"
    static let wrappedAccount = "db-key-wrapped"

    let entries: any KeyEntries
    let wrapper: (any KeyWrapper)?

    public init(service: String = "com.nakocorp.barking.db", accessGroup: String?) {
        self.init(entries: KeychainEntries(service: service, accessGroup: accessGroup),
                  wrapper: EnclaveKey.isAvailable ? EnclaveKey(accessGroup: accessGroup) : nil)
    }

    init(entries: any KeyEntries, wrapper: (any KeyWrapper)?) {
        self.entries = entries
        self.wrapper = wrapper
    }

    /// `secure-enclave` or `keychain`, for the transparency view.
    public var protection: String {
        // A clear `db-key` still beside the wrapped one (interrupted
        // wrapping) means the key is not protected by the enclave yet.
        guard wrapper?.hardware == true,
              let wrapped = try? entries.get(Self.wrappedAccount), !wrapped.isEmpty,
              let clear = try? entries.get(Self.clearAccount) ?? Data(), clear.isEmpty else { return "keychain" }
        return "secure-enclave"
    }

    /// The key in clear; `nil` only when there is no key at all. `Locked`
    /// before the first unlock after a reboot. Creates nothing but the
    /// wrapped copy of a clear key. `Unavailable` only when the wrapping key
    /// is gone (`WrappingKeyGone`): that offers to erase. Any other unwrap
    /// error is thrown as it came, for the retry screen.
    public func read() throws -> Data? {
        // Clear key first: wrapping writes the wrapped key before deleting
        // the clear one, so a reader in between still finds one of them.
        let clear = try entries.get(Self.clearAccount)
        if let wrapped = try entries.get(Self.wrappedAccount) {
            let key: Data
            do {
                guard let wrapper else { throw WrappingKeyGone() }
                key = try wrapper.unwrap(wrapped)
            } catch {
                // An interrupted wrapping left the clear key: it still opens.
                if let clear { return clear }
                if error is WrappingKeyGone { throw Unavailable() }
                throw error
            }
            // Finishes a wrapping cut between its two writes.
            if clear != nil { try? entries.delete(Self.clearAccount) }
            return key
        }
        guard let clear else { return nil }
        if let wrapper { wrapClearKey(clear, with: wrapper) }
        return clear
    }

    /// Wraps a clear key, then deletes it: an interruption never loses it. A
    /// failure leaves the clear key, tried again at the next read.
    private func wrapClearKey(_ key: Data, with wrapper: any KeyWrapper) {
        guard let blob = try? wrapper.wrap(key) else { return }
        do {
            try entries.add(Self.wrappedAccount, blob)
        } catch let f as Failure where f.status == errSecDuplicateItem {
            // The app and the extension wrapped it together: the other copy
            // wraps the same key.
        } catch {
            return
        }
        try? entries.delete(Self.clearAccount)
    }

    /// Draws and stores a new key; fails if one exists already, clear or
    /// wrapped. A wrap that fails keeps the key in clear, as without an
    /// enclave (`protection` says `keychain`): a new identity is never blocked.
    public func create() throws -> Data {
        guard try entries.get(Self.clearAccount) == nil, try entries.get(Self.wrappedAccount) == nil else {
            throw Failure(status: errSecDuplicateItem)
        }
        var bytes = [UInt8](repeating: 0, count: 32)
        let drawn = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        guard drawn == errSecSuccess else { throw Failure(status: drawn) }
        let key = Data(bytes)
        if let blob = try? wrapper?.wrap(key) {
            try entries.add(Self.wrappedAccount, blob)
        } else {
            try entries.add(Self.clearAccount, key)
        }
        return key
    }

    /// A new key in place of any existing one: only when the database it
    /// opened is gone (reinstall: iOS keeps keychain items, not the container).
    /// The enclave key goes too: a new identity gets a new one.
    public func replace() throws -> Data {
        try delete()
        return try create()
    }

    /// The wrapped key, a clear one, then the enclave key: only once both
    /// entries are gone, so that a failure never leaves `db-key-wrapped`
    /// without the key that opens it. Throws the first failure.
    func delete() throws {
        var first: (any Error)?
        for account in [Self.wrappedAccount, Self.clearAccount] {
            do { try entries.delete(account) } catch { first = first ?? error }
        }
        if let first { throw first }
        try wrapper?.delete()
    }
}

extension Data {
    /// Overwrites the bytes with zeros, in place (spec §7.1: the clear key
    /// lives in memory only while the database opens). Best effort: Swift
    /// may have made copies on the way (copy-on-write, bridging to the FFI)
    /// that this cannot reach; a buffer still shared is copied, then zeroed.
    public mutating func wipe() {
        let count = self.count
        withUnsafeMutableBytes { bytes in
            guard let base = bytes.baseAddress else { return }
            _ = memset_s(base, count, 0, count)
        }
    }
}
