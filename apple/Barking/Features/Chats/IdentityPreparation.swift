import BarkingKit
import SwiftUI

/// Where my identity's stamp search stands (anti-abuse spec F3 §7.3), for
/// "Preparing your identity…". Read by the screen that shows the banner:
/// an empty row of a `List` is never laid out, so the banner cannot watch
/// for itself.
@MainActor @Observable
final class StampWatch {
    private(set) var progress: StampProgress?
    private let core: CoreService

    init(core: CoreService) { self.core = core }

    /// Searching, and not found yet. Nothing before the first slice: a
    /// recovered identity whose stamp is already there never shows it.
    var preparing: Bool { progress.map { !$0.ready } ?? false }

    /// How far the search has gone against its average length, held under
    /// the end: the search is random and may run past its average.
    var fraction: Double { Self.fraction(progress) }

    static func fraction(_ progress: StampProgress?) -> Double {
        guard let progress, !progress.ready, progress.expected > 0 else { return progress?.ready == true ? 1 : 0 }
        return min(Double(progress.evaluated) / Double(progress.expected), 0.95)
    }

    /// Reads now, then after each slice.
    func watch() async {
        progress = await core.stampProgress
        for await change in await core.changes where change == .stamp {
            progress = await core.stampProgress
        }
    }
}

/// "Preparing your identity…" (anti-abuse spec §7.3): the stamp my card
/// needs is being computed, about a minute once per identity. Adding a
/// contact works meanwhile; the invitation leaves once it is ready.
struct IdentityPreparationBanner: View {
    let fraction: Double

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s2) {
            Banner(kind: .info, title: "Preparing your identity…",
                   message: "Invitations leave as soon as it is ready, usually within a minute or two. Keep Barking open.")
            ProgressView(value: fraction)
                .tint(Color.accent)
                .accessibilityLabel(Text("Preparing your identity…"))
                .accessibilityValue(Text("\(Int((fraction * 100).rounded())) percent"))
        }
        .accessibilityIdentifier("identity.preparing")
    }
}

/// "Preparing your identity… 30 %" under the bar's title of the onboarding's
/// phrase screens, while the stamp of the identity just created is searched.
/// A subtitle, not a banner: those screens are for the 24 words, and the
/// search needs nothing from the person. VoiceOver reads it with the title.
struct IdentityPreparationSubtitle: ViewModifier {
    let stamp: StampWatch?
    @Environment(\.locale) private var locale

    func body(content: Content) -> some View {
        content
            .navigationSubtitle(subtitle)
            .task { await stamp?.watch() }
    }

    private var subtitle: Text {
        guard let stamp, stamp.preparing else { return Text(verbatim: "") }
        let percent = stamp.fraction.formatted(.percent.precision(.fractionLength(0)).locale(locale))
        return Text("Preparing your identity… \(percent)")
    }
}

extension View {
    func identityPreparation(_ stamp: StampWatch?) -> some View {
        modifier(IdentityPreparationSubtitle(stamp: stamp))
    }
}
