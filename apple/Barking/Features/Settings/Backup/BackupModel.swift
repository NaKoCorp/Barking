import BarkingKit
import Foundation
import Observation

/// Settings › Contacts backup (spec §11.5), as the core holds it. One
/// instance serves the Settings row and the screen, so the row's subtitle
/// follows a change at once.
///
/// Turning it on, erasing it and giving up a pending restore are the
/// owner's alone: Face ID or the passcode first (`owner`, as in
/// `LockController`). A refusal reaches no core call and shows nothing.
@MainActor @Observable
final class BackupModel {
    /// What the screen shows, checked in this order.
    enum Phase: Equatable {
        /// The status was not read yet.
        case loading
        /// A linked device: what the device with the phrase last said, read-only.
        case linked
        /// Recovered from the phrase, the backup not read yet: it cannot be
        /// turned on before it is found or given up.
        case restorePending
        case off
        case on(Health)
    }

    /// How the last write went.
    enum Health: Equatable {
        case ok
        /// Fewer than 5 nodes confirmed it.
        case partial(nodes: Int)
        /// No node confirmed the write, and none ever held a backup.
        case notYet
        /// The last write reached no node; an earlier one stands.
        case unreachable
        /// Over 1 MiB: nothing can be written.
        case tooLarge
    }

    /// How many nodes hold a complete backup.
    static let nodeCount = 5

    private let core: CoreService
    /// Nil: `SensitiveAction.confirm(.backup)` with the reason of each step.
    private let owner: (@MainActor () async -> Bool)?
    private(set) var status: BackupStatus?
    /// A call is running: the buttons wait.
    private(set) var busy = false
    /// No relay answered "Retry restore": others are looked for.
    private(set) var rescuing = false
    /// Face ID or the passcode is up: a second tap asks nothing more.
    private var asking = false
    /// The last status read failed and none is known: the screen offers a retry.
    private(set) var loadFailed = false
    /// An erase that has not reached every node of the last write (R48, R57),
    /// as the core tells it on every device of the account; nil once done, or
    /// while on. The device that holds the phrase tries again by itself.
    var pendingErase: EraseSummary? {
        switch phase {
        case .off, .linked: status?.erase
        case .loading, .restorePending, .on: nil
        }
    }
    /// The last action did not go through: the screen shows the state the
    /// core holds now.
    private(set) var failed = false
    /// The owner confirmed: the erase confirmation is up (the dialog clears
    /// it as it closes).
    var confirmingErase = false
    /// The owner confirmed: the "go on without" confirmation is up.
    var confirmingAbandon = false
    /// The owner confirmed the erase. Apart from `confirmingErase`, which the
    /// dialog clears before its button's task runs.
    private var eraseAllowed = false
    /// The owner confirmed giving up the restore.
    private var abandonAllowed = false
    /// What the last "Retry restore" came to; nil before one.
    private(set) var restoreOutcome: RestoreState?

    init(core: CoreService, owner: (@MainActor () async -> Bool)? = nil) {
        self.core = core
        self.owner = owner
    }

    var phase: Phase {
        guard let status else { return .loading }
        if !status.isAdmin { return .linked }
        if status.restorePending { return .restorePending }
        guard status.enabled else { return .off }
        switch status.lastError {
        case .tooLarge: return .on(.tooLarge)
        case .unreachable: return .on(status.lastWritten == nil ? .notYet : .unreachable)
        case .partial: return .on(.partial(nodes: status.nodes.count))
        case nil: return .on(status.lastWritten == nil ? .notYet : .ok)
        }
    }

    /// Whether the screen shows where the copy of the contacts goes: before
    /// the backup is on, and never beside an erase that is not done.
    var drawsScene: Bool { phase == .off && pendingErase == nil }

    func load() async {
        do {
            status = try await core.backupStatus()
            loadFailed = false
        } catch {
            loadFailed = status == nil
        }
    }

    /// "Turn on backup": the owner, then the first write, whose outcome
    /// the screen shows.
    func enable() async {
        guard phase == .off, await confirmOwner(String(localized: "Turn on backup")) else { return }
        busy = true
        defer { busy = false }
        restoreOutcome = nil
        do {
            status = try await core.enableBackup()
            failed = false
        } catch BarkingError.RootLocked {
            // Face ID for the identity cancelled: nothing shown, as a refused owner check.
            failed = false
        } catch {
            failed = true
            await load()
        }
    }

    /// "Try again" after a write that reached no node: a sync writes what
    /// is due. Nothing changes in the settings, so no owner check. `open`
    /// opens the identity: without it the core writes nothing, and does not
    /// ask. Refused, nothing changes on the screen.
    func retryWrite(open: (CoreService) async -> Bool) async {
        guard !busy, case .on = phase else { return }
        busy = true
        defer { busy = false }
        let core = self.core
        guard await open(core) else { return }
        _ = await core.sync(reason: .pull)
        await load()
    }

    /// "Turn off and erase from the network": the owner, then the confirmation.
    func requestErase() async {
        guard case .on = phase, await confirmOwner(String(localized: "Erase backup")) else { return }
        eraseAllowed = true
        confirmingErase = true
    }

    /// The confirmation's button.
    func confirmErase() async {
        guard eraseAllowed, !busy else { return }
        eraseAllowed = false
        confirmingErase = false
        await erase()
    }

    /// "Retry erasing" after an erase that did not reach every node of the
    /// last write (R48, R57): the owner again, no second confirmation, then
    /// the same deletion, whose nodes add up in the core.
    func retryErase() async {
        guard phase == .off, pendingErase != nil,
              await confirmOwner(String(localized: "Erase backup")) else { return }
        await erase()
    }

    /// The backup is off even when no node took the deletion (`erase_backup`
    /// then throws `Network`): the core keeps the erase that is not done
    /// (`BackupStatus.erase`), which gets its own state, not the failure
    /// banner.
    private func erase() async {
        busy = true
        defer { busy = false }
        restoreOutcome = nil
        do {
            try await core.eraseBackup()
            failed = false
        } catch BarkingError.Network {
            failed = false
        } catch BarkingError.RootLocked {
            failed = false
        } catch {
            failed = true
        }
        await load()
    }

    /// "Retry restore": the same read as after the recovery (Task 17's
    /// mapping). Found or no backup ends the restore; the others leave it
    /// pending. `open` opens the identity: the core reads nothing without it,
    /// and does not ask. Refused, nothing changes on the screen.
    func retryRestore(open: (CoreService) async -> Bool) async {
        guard !busy, phase == .restorePending else { return }
        busy = true
        defer { busy = false }
        let core = self.core
        guard await open(core) else { return }
        let outcome = await RestoreState.read(from: core, manual: true) { [weak self] in self?.rescuing = $0 }
        // Closed again as the reading started (the app was left): no answer.
        if outcome != .locked { restoreOutcome = outcome }
        await load()
    }

    /// "Go on without your backup": the owner, then the confirmation (R46).
    func requestAbandon() async {
        guard phase == .restorePending,
              await confirmOwner(String(localized: "Go on without your backup")) else { return }
        abandonAllowed = true
        confirmingAbandon = true
    }

    /// The confirmation's button: the restore is over, a new backup can be
    /// turned on.
    func confirmAbandon() async {
        guard abandonAllowed, !busy else { return }
        abandonAllowed = false
        confirmingAbandon = false
        busy = true
        defer { busy = false }
        do {
            try await core.abandonRestore()
            failed = false
            restoreOutcome = nil
        } catch BarkingError.RootLocked {
            failed = false
        } catch {
            failed = true
        }
        await load()
    }

    /// Never while a call runs or a prompt is already up (a double tap).
    private func confirmOwner(_ reason: String) async -> Bool {
        guard !busy, !asking else { return false }
        asking = true
        defer { asking = false }
        if let owner { return await owner() }
        return await SensitiveAction.confirm(.backup, reason: reason)
    }

    // MARK: Texts

    /// The Settings row: "Off", "Being erased" while a node may still hold it,
    /// or "On · 3 h ago" from the last write.
    static func subtitle(_ status: BackupStatus?, now: Date, bundle: Bundle = .main,
                         locale: Locale = .current) -> String? {
        guard let status else { return nil }
        guard status.enabled, !status.restorePending else {
            if status.erase != nil, !status.restorePending {
                return String(localized: "Being erased", bundle: bundle, locale: locale)
            }
            return String(localized: "Off (backup)", bundle: bundle, locale: locale)
        }
        // Nothing was sent: never "no node reachable" (R49).
        if status.lastError == .tooLarge {
            return String(localized: "Too large", bundle: bundle, locale: locale)
        }
        guard let at = status.lastWritten else { return notYetLine(status, bundle: bundle, locale: locale) }
        return String(localized: "On · \(ago(at, now: now, locale: locale))", bundle: bundle, locale: locale)
    }

    /// Never written yet: "no node reachable" only once a write found none
    /// (M9), not right after turning it on or a restore.
    static func notYetLine(_ status: BackupStatus, bundle: Bundle = .main, locale: Locale = .current) -> String {
        status.lastError == .unreachable
            ? String(localized: "Not backed up yet · no node reachable", bundle: bundle, locale: locale)
            : String(localized: "Not backed up yet", bundle: bundle, locale: locale)
    }

    /// The row's subtitle takes the warn tint: the backup cannot be written,
    /// or is still being erased.
    static func subtitleWarns(_ status: BackupStatus?) -> Bool {
        guard let status, !status.restorePending else { return false }
        return status.enabled ? status.lastError == .tooLarge : status.erase != nil
    }

    /// "Last backup · 3 h ago · 5 nodes · 64 KB"; nil before any write.
    static func statusLine(_ status: BackupStatus, now: Date, bundle: Bundle = .main,
                           locale: Locale = .current) -> String? {
        guard let at = status.lastWritten else { return nil }
        let last = String(localized: "Last backup · \(ago(at, now: now, locale: locale))", bundle: bundle, locale: locale)
        let nodes = String(localized: "\(status.nodes.count) nodes", bundle: bundle, locale: locale)
        var parts = [last, nodes]
        if status.sizeBucket > 0 {
            parts.append(ByteSize.kilobytes(UInt64(status.sizeBucket), bundle: bundle, locale: locale))
        }
        return parts.joined(separator: " · ")
    }

    /// "Being erased: 2 nodes left" (R57), in the warn tint; without the count
    /// while the core does not know which nodes hold a copy.
    static func erasingLine(_ e: EraseSummary, bundle: Bundle = .main, locale: Locale = .current) -> String {
        e.left == 0 ? String(localized: "Being erased", bundle: bundle, locale: locale)
            : String(localized: "Being erased: \(Int(e.left)) nodes left", bundle: bundle, locale: locale)
    }

    /// What becomes of a node that never confirms: nothing to do, and a date.
    static func erasingNote(_ e: EraseSummary, bundle: Bundle = .main, locale: Locale = .current) -> String {
        let until = Date(timeIntervalSince1970: TimeInterval(e.until))
            .formatted(Date.FormatStyle(locale: locale).day().month(.wide))
        return String(localized: "A node that never answers cannot confirm. It drops its copy by itself, on \(until) at the latest.",
                      bundle: bundle, locale: locale)
    }

    /// "Backed up on 3 of 5 nodes", in the warn tint.
    static func partialLine(nodes: Int, bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "Backed up on \(nodes) of 5 nodes", bundle: bundle, locale: locale)
    }

    private static func ago(_ secs: UInt64, now: Date, locale: Locale) -> String {
        RequestHistory.relative(Date(timeIntervalSince1970: TimeInterval(secs)), now: now, locale: locale)
    }
}
