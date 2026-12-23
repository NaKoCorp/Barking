import BarkingKit
import SwiftUI

/// Whether my own identity is excluded, read by the screen that shows
/// `ExcludedBanner`: an empty row of a `List` is never laid out, so the
/// banner cannot watch for itself.
@MainActor @Observable
final class ExclusionWatch {
    private(set) var excluded = false
    /// The first read has answered: not excluded is known, not supposed.
    private(set) var answered = false
    /// The bulletin's `YYYY-MM-DD` for my exclusion.
    private(set) var since: String?
    private let core: CoreService
    private let defaults: UserDefaults

    /// The exclusion `ExcludedIdentityView` last opened by itself for: its
    /// `since`, so a new exclusion after a lift opens it again.
    static let seenKey = "excludedScreenSeen"

    init(core: CoreService, defaults: UserDefaults = .standard) {
        self.core = core
        self.defaults = defaults
    }

    /// Reads now, then after each sync: a new bulletin arrives with one.
    func watch() async {
        await load()
        for await change in await core.changes where change != .syncStarted { await load() }
    }

    /// A failed read keeps what was shown: an exclusion never lifts for an error.
    func load() async {
        if let status = try? await core.moderationStatus() {
            excluded = status.identityExcluded
            since = status.identityExcludedSince
            answered = true
        }
    }

    /// Excluded, and the screen has not opened by itself for this exclusion.
    var unseen: Bool { excluded && defaults.string(forKey: Self.seenKey) != (since ?? "") }

    func markSeen() { defaults.set(since ?? "", forKey: Self.seenKey) }
}

/// My own identity is excluded by NakoCorp's bulletin (anti-abuse spec
/// §6.6): this phone still receives, it can no longer send. Shown where
/// `RemovedBanner` is, at the top of Chats and Settings, while
/// `ExclusionWatch.excluded`. "Details" opens `ExcludedIdentityView`,
/// which explains it and offers Contest (§6.7).
struct ExcludedBanner: View {
    let open: () -> Void

    var body: some View {
        Banner(kind: .danger, title: "NakoCorp excluded your identity from Barking",
               message: "You still receive messages, but can no longer send any.",
               action: .init(label: "Details", hint: "Explains the exclusion and how to contest it.", perform: open))
            .accessibilityIdentifier("excluded.banner")
    }
}
