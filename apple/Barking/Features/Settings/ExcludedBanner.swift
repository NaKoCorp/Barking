import BarkingKit
import SwiftUI

/// Whether my own identity is excluded, read by the screen that shows
/// `ExcludedBanner`: an empty row of a `List` is never laid out, so the
/// banner cannot watch for itself.
@MainActor @Observable
final class ExclusionWatch {
    private(set) var excluded = false
    private let core: CoreService

    init(core: CoreService) { self.core = core }

    /// Reads now, then after each sync: a new bulletin arrives with one.
    func watch() async {
        await load()
        for await change in await core.changes where change != .syncStarted { await load() }
    }

    /// A failed read keeps what was shown: an exclusion never lifts for an error.
    func load() async {
        if let status = try? await core.moderationStatus() { excluded = status.identityExcluded }
    }
}

/// My own identity is excluded by NakoCorp's bulletin (anti-abuse spec
/// §6.6): this phone still receives, it can no longer send. Shown where
/// `RemovedBanner` is, at the top of Chats and Settings, while
/// `ExclusionWatch.excluded`, with "Contest": an e-mail to the support
/// address carrying the signed appeal (§6.7).
struct ExcludedBanner: View {
    let core: CoreService
    @Environment(\.openURL) private var openURL
    @Environment(\.locale) private var locale
    /// The appeal could not be made (a locked database, say).
    @State private var appealFailed = false
    /// No mail app took the e-mail: the address is shown instead.
    @State private var mailUnopened = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Banner(kind: .danger, title: "NakoCorp excluded your identity from Barking",
                   message: "You still receive messages, but can no longer send any. If you think this is a mistake, contest it: NakoCorp answers by e-mail within 7 days.",
                   action: .init(label: "Contest", hint: "Opens an e-mail to NakoCorp with proof that this identity is yours.") {
                       Task { await contest() }
                   })
            if appealFailed {
                Banner(kind: .warning, title: "The appeal could not be prepared. Try again.")
            }
        }
        .accessibilityIdentifier("excluded.banner")
        .supportAddressAlert(isPresented: $mailUnopened)
    }

    private func contest() async {
        appealFailed = false
        guard let appeal = try? await core.appeal() else {
            appealFailed = true
            return
        }
        let mail = ExclusionAppeal.mail(appeal: appeal, bundle: .strings(for: locale), locale: locale)
        openURL(mail) { accepted in if !accepted { mailUnopened = true } }
    }
}
