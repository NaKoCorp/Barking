import BarkingKit
import Foundation
import Observation

/// A shared item's provider. `NSItemProvider` loads from any thread but is
/// not marked `Sendable`: this box carries it to the intake's loads.
struct ShareProvider: @unchecked Sendable {
    let item: NSItemProvider
}

/// What the sheet asks of `ShareIntake` (spec partie G, rulings "kinds",
/// "staging").
protocol ShareIntaking: Sendable {
    func load(_ providers: [ShareProvider]) -> (items: [SharedItem], overflow: Bool)
    func text(from providers: [ShareProvider]) async -> String
    func copy(_ item: SharedItem, from provider: ShareProvider) async -> SharedItem
    func discard()
}

extension ShareIntake: ShareIntaking {
    func load(_ providers: [ShareProvider]) -> (items: [SharedItem], overflow: Bool) { load(providers.map(\.item)) }
    func text(from providers: [ShareProvider]) async -> String { await text(from: providers.map(\.item)) }
    func copy(_ item: SharedItem, from provider: ShareProvider) async -> SharedItem { await copy(item, from: provider.item) }
}

/// The send (`ShareSender` in the extension).
protocol ShareSending: Sendable {
    func send(items: [SharedItem], text: String, to contacts: [String]) async throws -> ShareOutcome
}

extension ShareSender: ShareSending {}

/// The recipients: non-blocked contacts, newest conversation first, then by name.
protocol ShareTargetsLoading: Sendable {
    func targets() async throws -> [ShareTarget]
}

/// The owner check of the locked sheet (`Owner.check`).
protocol OwnerChecking: Sendable {
    func check(reason: String) async -> Bool
}

/// Face ID, Touch ID or the passcode, as the app asks for them.
struct LiveOwner: OwnerChecking {
    func check(reason: String) async -> Bool { await Owner.check(reason: reason) }
}

/// The extension's recipients: read from the existing identity, opened as
/// for a send and released at once (the core's lock goes with it). The
/// open and the read block, so they run off the main thread.
struct DeviceTargets: ShareTargetsLoading {
    func targets() async throws -> [ShareTarget] {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<[ShareTarget], Error>) in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(with: Result {
                    guard let device = try ShareSender.openDevice() else { return [] }
                    return try device.shareTargets()
                })
            }
        }
    }
}

/// The share sheet (spec partie G, ruling "the share sheet"): the lock
/// first, then the items, the text, up to 5 recipients and the send. Nothing
/// (names, items) is read before the owner check when the app lock holds.
@MainActor @Observable
final class ShareModel {
    enum Phase: Equatable {
        /// The app lock holds: the locked view.
        case locked
        /// No identity, or a wipe under way: "Open Barking to get started".
        case notReady
        /// Reading the items, the text and the recipients.
        case loading
        case ready
        case sending
        /// The core's lock was not obtained, or the send failed: the sheet
        /// stays, with its items and the recipients not yet sent to.
        case busy
    }

    /// `MAX_RECIPIENTS`.
    static let maxRecipients = 5
    /// The caption's or the text's limit, in UTF-8 bytes.
    static let maxTextBytes = 4000

    private(set) var items: [SharedItem] = []
    /// More than 10 items were shared: the extra ones were not loaded.
    private(set) var overflow = false
    var text = ""
    var query = ""
    private(set) var targets: [ShareTarget] = []
    /// Fingerprints, in tap order.
    private(set) var chosen: [String] = []
    private(set) var phase: Phase
    /// A 6th recipient was refused: "Up to 5 recipients".
    private(set) var limitHint = false
    /// The recipients could not be read (the core's lock is held, or the
    /// identity no longer opens): the banner offers `retryTargets()`, and
    /// the list shows no empty state.
    private(set) var targetsFailed = false

    @ObservationIgnored private let intake: any ShareIntaking
    @ObservationIgnored private let sender: any ShareSending
    @ObservationIgnored private let loader: any ShareTargetsLoading
    @ObservationIgnored private let owner: any OwnerChecking
    /// The gate after a successful owner check (the identity may be missing).
    @ObservationIgnored private let regate: @MainActor () -> ShareGateState
    @ObservationIgnored private let haptic: @MainActor (Haptic) -> Void
    @ObservationIgnored private var providers: [ShareProvider] = []
    @ObservationIgnored private var started = false
    @ObservationIgnored private var unlocking = false
    @ObservationIgnored private var copies: Task<Void, Never>?
    /// Cancelled or sent: a copy ending later removes the session again.
    @ObservationIgnored private var ended = false

    init(intake: any ShareIntaking, sender: any ShareSending, targets: any ShareTargetsLoading, gate: ShareGateState,
         owner: any OwnerChecking, regate: @escaping @MainActor () -> ShareGateState = { .open },
         haptic: @escaping @MainActor (Haptic) -> Void = { $0.play() }) {
        self.intake = intake
        self.sender = sender
        self.loader = targets
        self.owner = owner
        self.regate = regate
        self.haptic = haptic
        phase = switch gate {
        case .locked: .locked
        case .notReady: .notReady
        case .open: .loading
        }
    }

    // MARK: Derived

    /// The recipients the search keeps: alias, else declared name,
    /// containing the query, ignoring case and accents (as in Chats).
    var visibleTargets: [ShareTarget] {
        let q = query.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty else { return targets }
        return targets.filter { Self.name(of: $0).range(of: q, options: [.caseInsensitive, .diacriticInsensitive]) != nil }
    }

    /// The text as it is sent: without its outer blanks.
    var sentText: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    var textTooLong: Bool { sentText.utf8.count > Self.maxTextBytes }

    /// At least one recipient, something to send, no failed item and a text
    /// within its limit. An item still copying is fine: `send` waits for it.
    var canSend: Bool {
        guard phase == .ready || phase == .busy else { return false }
        guard !chosen.isEmpty, !items.isEmpty || !sentText.isEmpty, !textTooLong else { return false }
        return !items.contains { if case .failed = $0.state { true } else { false } }
    }

    /// A send runs: the sheet refuses its swipe down, as its Cancel (the
    /// message may already be queued).
    var blocksDismiss: Bool { phase == .sending }

    /// « 2 sur 10 max »: how many items go, as a limit and not a page
    /// (H-V7). `bundle` is the extension's own table (`.main` there; the
    /// app's when the sheet shows in the app, which has the same key).
    func countText(bundle: Bundle = .main, locale: Locale = .current) -> String {
        SelectionCount.text(items.count, of: ShareIntake.maxItems, bundle: bundle, locale: locale)
    }

    static func name(of target: ShareTarget) -> String { target.contact.alias ?? target.contact.displayName }

    // MARK: Actions

    /// The sheet's providers. Read now when the sheet is open; when it is
    /// locked, kept until the owner check succeeds. Returns once the items,
    /// the text and the recipients are in; the copies go on (`copied()`).
    func start(_ providers: [NSItemProvider]) async {
        guard !started else { return }
        started = true
        self.providers = providers.map(ShareProvider.init)
        if phase == .loading { await load() }
    }

    /// The owner check of the locked sheet. Its success unlocks the sheet
    /// only: the app stays locked.
    func unlock() async {
        guard phase == .locked, !unlocking else { return }
        unlocking = true
        defer { unlocking = false }
        guard await owner.check(reason: String(localized: "Unlock Barking to share")) else { return }
        guard regate() != .notReady else {
            phase = .notReady
            return
        }
        phase = .loading
        if started { await load() }
    }

    /// Chooses or drops a recipient; a 6th is refused with the hint and
    /// the warning haptic.
    func toggle(_ fingerprint: String) {
        if let i = chosen.firstIndex(of: fingerprint) {
            chosen.remove(at: i)
            limitHint = false
        } else if chosen.count >= Self.maxRecipients {
            limitHint = true
            haptic(.limit)
        } else {
            chosen.append(fingerprint)
            limitHint = false
        }
    }

    /// Drops an item from the share; its staged copy goes with the session.
    func remove(item: SharedItem) {
        items.removeAll { $0.id == item.id }
    }

    /// Waits for the copies, then queues the items (or sends the text) to
    /// the chosen recipients. True once sent: the session folder is removed
    /// and the sheet closes. A refusal keeps the sheet, its items and the
    /// recipients the text has not reached yet.
    func send() async -> Bool {
        guard canSend else { return false }
        phase = .sending
        await copied()
        guard !items.contains(where: { if case .ready = $0.state { false } else { true } }) else {
            // An item failed while copying: it shows, with its remove ×.
            phase = .ready
            return false
        }
        do {
            _ = try await sender.send(items: items, text: sentText, to: chosen)
            ended = true
            intake.discard()
            return true
        } catch let error as ShareSendError {
            switch error {
            case .busy(let sent), .failed(let sent):
                chosen.removeAll { sent.contains($0) }
                phase = .busy
            case .notReady:
                phase = .notReady
            }
            return false
        } catch {
            phase = .busy
            return false
        }
    }

    /// The sheet closes without sending: the staged copies go. Not while a
    /// send runs: the core may be moving the staged files, and the message
    /// may already be queued.
    func cancel() {
        guard phase != .sending else { return }
        ended = true
        copies?.cancel()
        intake.discard()
    }

    /// Returns once every copy has ended.
    func copied() async {
        await copies?.value
    }

    // MARK: Loading

    private func load() async {
        let loaded = intake.load(providers)
        items = loaded.items
        overflow = loaded.overflow
        let pending = Self.attachmentProviders(providers)
        copies = Task { await self.copyAll(pending) }
        let shared = await intake.text(from: providers)
        if text.isEmpty { text = shared }
        await loadTargets()
    }

    /// Reads the recipients again after a failed read (the banner's action).
    func retryTargets() async {
        guard targetsFailed, phase == .busy else { return }
        phase = .loading
        await loadTargets()
    }

    private func loadTargets() async {
        do {
            targets = try await loader.targets()
            targetsFailed = false
            phase = .ready
        } catch {
            // The core's lock is held (the app syncs), or the identity no
            // longer opens: the sheet says Barking is busy, and offers to
            // try again.
            targetsFailed = true
            phase = .busy
        }
    }

    /// The providers of the attachment items, in item order (item `id` is
    /// its index among them).
    private static func attachmentProviders(_ providers: [ShareProvider]) -> [ShareProvider] {
        providers.filter { if case .attachment = ShareIntake.kind(for: $0.item) { true } else { false } }
    }

    /// One copy at a time: the session folder is written in item order, and
    /// each item's free-space check sees what the ones before it took.
    private func copyAll(_ pending: [ShareProvider]) async {
        for item in items where item.state == .copying {
            guard !Task.isCancelled else { return }
            var done = item
            if item.id < pending.count {
                done = await intake.copy(item, from: pending[item.id])
            } else {
                done.state = .failed(.unreadable)
            }
            if ended {
                intake.discard()
                return
            }
            if let i = items.firstIndex(where: { $0.id == done.id }) { items[i] = done }
        }
    }
}
