import Foundation

/// Files of the App Group container shared by the app and the extension
/// (spec iOS foundations §4.1).
public enum SharedPaths {
    /// App Group identifier, from the Info.plist of the running bundle.
    static var appGroup: String {
        Bundle.main.object(forInfoDictionaryKey: "BarkingAppGroup") as? String
            ?? "group.com.nakocorp.barking"
    }

    public struct NoContainer: Error {}

    /// The shared container. Without it (App Group missing from the
    /// entitlements) only Debug builds fall back to the temporary directory:
    /// elsewhere the identity would land where iOS purges it, and where the
    /// extension never looks.
    public static var container: URL {
        get throws {
            #if DEBUG
            let fallback = true
            #else
            let fallback = false
            #endif
            return try resolve(
                FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: appGroup),
                fallbackAllowed: fallback)
        }
    }

    static func resolve(_ group: URL?, fallbackAllowed: Bool) throws -> URL {
        if let group { return group }
        guard fallbackAllowed else { throw NoContainer() }
        return FileManager.default.temporaryDirectory
    }

    public static var database: URL { get throws { try container.appending(path: "barking.db") } }
    public static var lock: URL { get throws { try container.appending(path: "barking.lock") } }

    /// Measurement records (spec §6.1), created on demand.
    public static var bench: URL {
        get throws {
            let url = try container.appending(path: "bench", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            try protect(url)
            return url
        }
    }

    /// The attachment files (spec partie B), the app's only: created on
    /// demand, readable once the device has been unlocked after a reboot
    /// (a transfer may run in the background while the iPhone is locked),
    /// and kept out of backups like the rest of the container.
    public static var attachments: URL {
        get throws {
            var url = try container.appending(path: "attachments", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            try protect(url)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try url.setResourceValues(values)
            return url
        }
    }

    /// Photos being prepared for a send (spec partie C, plan Decisions
    /// "preparation runs in the app"): next to `attachments`, on the same
    /// volume so the core's import is a rename; created on demand, protected
    /// like it, out of backups, emptied at each launch (`clearPreparing`).
    public static var preparing: URL {
        get throws {
            var url = try preparingURL
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            try protect(url)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try url.setResourceValues(values)
            return url
        }
    }

    /// Voice message drafts (spec partie E), one per contact, kept across
    /// launches until sent or deleted: created on demand, protected like
    /// `attachments`, out of backups. `clearPreparing` never touches it.
    public static var voiceDrafts: URL {
        get throws {
            var url = try container.appending(path: "voice-drafts", directoryHint: .isDirectory)
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            try protect(url)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try url.setResourceValues(values)
            return url
        }
    }

    /// The share extension's staging folder (spec partie G, plan
    /// "staging"): each share copies its items into `<UUID>/<index>`, and
    /// `queue_attachments` moves them out (same volume). Created on demand,
    /// protected like `attachments`, out of backups. `clearPreparing` never
    /// touches it; `clearStaleShareInbox` removes what a dead share left.
    public static var shareInbox: URL {
        get throws {
            var url = shareInboxURL(in: try container)
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
            try protect(url)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try url.setResourceValues(values)
            return url
        }
    }

    /// Where `shareInbox` is, without creating it: the share extension
    /// names its session there before the lock check, and creates nothing
    /// until it holds.
    public static func shareInboxURL(in container: URL) -> URL {
        container.appending(path: "share-inbox", directoryHint: .isDirectory)
    }

    /// Removes the share sessions whose folder was last modified more than
    /// `seconds` before `now` (a share that died before it queued or
    /// cancelled): called at launch. A recent one may belong to a share
    /// still running, so it stays. Best effort.
    public static func clearStaleShareInbox(olderThan seconds: TimeInterval, now: Date = .now) {
        guard let container = try? container else { return }
        clearStaleShareInbox(in: container, olderThan: seconds, now: now)
    }

    static func clearStaleShareInbox(in container: URL, olderThan seconds: TimeInterval, now: Date = .now) {
        let fm = FileManager.default
        let inbox = shareInboxURL(in: container)
        guard let sessions = try? fm.contentsOfDirectory(at: inbox, includingPropertiesForKeys: [.contentModificationDateKey])
        else { return }
        let limit = now.addingTimeInterval(-seconds)
        for session in sessions {
            let modified = (try? session.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
            guard let modified, modified < limit else { continue }
            try? fm.removeItem(at: session)
        }
    }

    private static var preparingURL: URL {
        get throws { try container.appending(path: "attachments-prep", directoryHint: .isDirectory) }
    }

    /// Removes what a previous run left being prepared (a send never made,
    /// a shared copy): called at launch, before the core opens.
    public static func clearPreparing() throws {
        let url = try preparingURL
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        try FileManager.default.removeItem(at: url)
    }

    /// Readable once the device has been unlocked after a reboot, so that
    /// the extension can open the database while the iPhone is locked.
    public static func protect(_ url: URL) throws {
        try FileManager.default.setAttributes(
            [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication],
            ofItemAtPath: url.path)
    }

    /// Keeps the database out of iCloud and computer backups (spec §7.2): the
    /// container holds the database, its `-wal`/`-shm`, the lock and the
    /// outbox. Set at every open; a key that never leaves this device could
    /// not open a backed-up copy anyway.
    public static func excludeFromBackup() throws {
        var url = try container
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try url.setResourceValues(values)
    }

    #if BARKING_DEV
    /// Development files for scripted checks (card, APNs token). Written to
    /// the shared container and to the app's Documents, which
    /// `xcrun devicectl device copy from --domain-type appDataContainer` can
    /// read on a real device (the App Group container is not listed there).
    public static func devExport(_ name: String, _ text: String) {
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
        for dir in [try? container, docs].compactMap({ $0 }) {
            try? Data(text.utf8).write(to: dir.appending(path: name))
        }
    }

    /// Copies the measurement records to the app's Documents/bench, for
    /// `devicectl` (see `devExport`).
    public static func devExportBench() {
        guard let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first,
              let source = try? bench else { return }
        let target = docs.appending(path: "bench", directoryHint: .isDirectory)
        try? FileManager.default.removeItem(at: target)
        try? FileManager.default.copyItem(at: source, to: target)
    }
    #endif
}
