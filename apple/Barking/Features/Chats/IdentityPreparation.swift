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
    /// The first slice has answered.
    var answered: Bool { progress != nil }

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

/// Where the notifications of a new phone stand, for "Getting Barking
/// ready": on in this build and allowed, but no node holds a current
/// subscription yet (`pending`), or held by `nodes` nodes (`ready`). Off, denied or not
/// asked: Settings › Notifications speaks for it, the card stays out of it.
@MainActor @Observable
final class WakeWatch {
    enum State: Equatable { case unknown, notOurs, pending, ready(nodes: Int) }

    private(set) var state: State = .unknown
    private let core: CoreService
    private let push: PushToken

    init(core: CoreService, push: PushToken = .shared) {
        self.core = core
        self.push = push
    }

    var pending: Bool { state == .pending }
    var answered: Bool { state != .unknown }

    /// Reads now, then after each sync (its end publishes `.network`).
    func watch() async {
        await read()
        for await change in await core.changes where change == .network {
            await read()
        }
    }

    func read() async {
        await push.refreshStatus()
        let instant = (try? await core.notificationPrefs().instant) ?? false
        guard NotificationsState.resolve(info: push.info, status: push.status, instant: instant) == .on else {
            state = .notOurs
            return
        }
        // A failed read keeps what was shown: never a false "connecting".
        guard let status = try? await core.wakeStatus() else { return }
        // A node that only holds subscriptions being withdrawn wakes nothing
        // to count on.
        let holding = status.nodes.count { $0.mailboxes > $0.leaving }
        state = holding == 0 ? .pending : .ready(nodes: holding)
    }
}

/// "Getting Barking ready": the two things a new phone does once, side by
/// side, until both are done. The identity's stamp (about a minute, and only
/// while Barking is on screen) and the notifications' subscriptions on the
/// relays (one sync once allowed). Without them an invitation waits and a
/// message to a closed phone wakes nothing, so it says to keep Barking open.
struct SetupCard: View {
    /// The stamp's progress, nil once it is ready.
    let identity: Double?
    let notifications: WakeWatch.State

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Getting Barking ready").fontWeight(.semibold)
                Text("Keep Barking open for a minute. Invitations and notifications start once both are done.")
            }
            VStack(alignment: .leading, spacing: Space.s2) {
                step(icon: "key", title: "Identity", done: identity == nil,
                     detail: identity.map { Text($0, format: .percent.precision(.fractionLength(0))) } ?? Text("Ready"))
                if let identity {
                    ProgressView(value: identity)
                        .tint(Color.accent)
                        .accessibilityHidden(true)
                }
                switch notifications {
                case .pending:
                    step(icon: "bell", title: "Notifications", done: false, detail: Text("Connecting to relays"))
                case let .ready(nodes):
                    step(icon: "bell", title: "Notifications", done: true,
                         detail: Text("On · \(nodes) relays"))
                case .unknown, .notOurs:
                    EmptyView()
                }
            }
        }
        .font(.bBodySmall)
        .foregroundStyle(Color.bannerFg)
        .padding(Space.s3)
        .background(Color.bannerBg, in: .rect(cornerRadius: Radius.chip))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("setup.card")
    }

    /// One line: its icon, its name, and where it stands on the trailing edge.
    private func step(icon: String, title: LocalizedStringKey, done: Bool, detail: Text) -> some View {
        HStack(spacing: 10) {
            PixelIcon(done ? "check" : icon, size: .small)
                .frame(width: 20)
            Text(title)
            Spacer(minLength: Space.s2)
            detail.monospacedDigit()
        }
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
