import Foundation

/// Time budgets (spec iOS foundations §3.3, §5.3). Every device call ends,
/// and releases the database lock, before iOS cuts the time it grants:
/// about 30 s for a background task, 25 s for the extension.
public enum Budget {
    /// Lock wait in the app (spec §3.3).
    public static let appLockMs: UInt64 = 10_000
    /// Full sync in the app. It holds the database lock for its whole run, so
    /// it stays under the lock wait of the other calls (sync + shutdown <
    /// `appLockMs`): a send during a sync waits for it instead of failing.
    /// Reads do not wait: they join the sync's lock (barking-ffi
    /// `DbLock::acquire_read`), so a screen opened meanwhile shows at once.
    public static let appSyncMs: UInt64 = 8_000
    /// Quick sync of a background (receipt) wake in the app. Like a full
    /// sync it holds the database lock for its whole run, so it gets the
    /// same bound (quick sync + shutdown < `appLockMs`), not the extension's
    /// longer work time.
    public static let appQuickSyncMs: UInt64 = appSyncMs
    /// Full sync of a background refresh (`BGAppRefreshTask`, about 30 s).
    /// The user may open the app or a push may arrive meanwhile: the app's
    /// reads go through at once, its writes queue behind the sync, and the
    /// extension's 2 s lock wait gives up and falls back to "New message".
    public static let refreshSyncMs: UInt64 = 25_000
    /// Restore of the contacts backup after a recovery (R56): bootstrap,
    /// a lookup, up to 10 dials and their reads, from an empty view, often
    /// on cellular. Its own budget, the searching screen already up; the
    /// app's other calls wait for nothing then.
    public static let restoreMs: UInt64 = 25_000
    /// A rescue entry, after a sync or a restore that reached no relay. It
    /// holds the database only to read before and to write after, so the
    /// app's other calls go through meanwhile.
    public static let rescueMs: UInt64 = 20_000
    /// The app's work after a sync or a network change, from its start:
    /// 5 s of margin on the 30 s of a background task. The transfer run
    /// that follows a sync gets what the sync left of it (`transferDeadline`).
    public static let appWorkMs: UInt64 = 25_000
    /// Below this, a transfer run is not worth starting: it waits for the
    /// next sync.
    public static let minTransferMs: UInt64 = 2_000
    /// One slice of the identity stamp's search (anti-abuse spec F3 §7.3).
    /// The search runs outside the database lock; a slice bounds the work
    /// left running once the app goes to the background.
    public static let stampSliceMs: UInt32 = 3_000
    /// Lock wait in the extension (spec iOS push §6.1).
    public static let extensionLockMs: UInt64 = 2_000
    /// The extension's work from its start; 5 s of margin on the 25 s.
    public static let extensionWorkMs: UInt64 = 17_000
    /// Lock wait in the share extension (spec partie G): the user waits on
    /// the sheet, in the foreground, so it waits as long as the app does.
    public static let shareLockMs: UInt64 = 10_000
    /// The share extension's quick sync after a queue or a text, so a text
    /// leaves at once: under its lock wait, like the app's sync.
    public static let shareSyncMs: UInt64 = 8_000
    /// Closing of a sync's runtime (barking-ffi `SHUTDOWN`).
    public static let shutdownMs: UInt64 = 1_000

    /// What is left of the app's work for a transfer run, its closing
    /// included; `nil` when too little is left (`minTransferMs`).
    public static func transferDeadline(elapsedMs: UInt64) -> UInt64? {
        let left = appWorkMs > elapsedMs + shutdownMs ? appWorkMs - elapsedMs - shutdownMs : 0
        return left >= minTransferMs ? left : nil
    }

    /// What is left of the extension's work for the quick sync.
    public static func quickSyncDeadline(elapsedMs: UInt64) -> UInt64 {
        extensionWorkMs > elapsedMs ? extensionWorkMs - elapsedMs : 0
    }
}
