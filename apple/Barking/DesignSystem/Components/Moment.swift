import SwiftUI

/// An empty list or a failure: a picture, what it is, one sentence if any,
/// what to do. The words say everything, so the picture is silent, and the
/// first to go: under other cards (`crowded`) and at the accessibility text
/// sizes. While such a card may still come (`waiting`) its room is kept empty.
struct Moment<Actions: View>: View {
    enum Picture {
        /// The quiet sky, where Blanche sleeps. Nothing moves in it.
        case sleepingSky
        case blanche(Blanche.Pose)
    }

    private let picture: Picture
    private let title: LocalizedStringKey
    private let message: LocalizedStringKey?
    private let crowded: Bool
    private let waiting: Bool
    private let actions: Actions
    @Environment(\.dynamicTypeSize) private var typeSize

    init(_ picture: Picture, title: LocalizedStringKey, message: LocalizedStringKey? = nil,
         crowded: Bool = false, waiting: Bool = false, @ViewBuilder actions: () -> Actions) {
        self.picture = picture
        self.title = title
        self.message = message
        self.crowded = crowded
        self.waiting = waiting
        self.actions = actions()
    }

    var body: some View {
        VStack(spacing: 0) {
            if !crowded, !typeSize.isAccessibilitySize { drawing.opacity(waiting ? 0 : 1) }
            VStack(spacing: Space.s4) {
                VStack(spacing: Space.s2) {
                    heading.multilineTextAlignment(.center)
                    if let message {
                        Text(message).font(isList ? .bBodySmall : .bBody).foregroundStyle(Color.fgMuted)
                            .multilineTextAlignment(.center)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                actions
            }
        }
        .frame(maxWidth: .infinity)
    }

    private var isList: Bool {
        if case .sleepingSky = picture { true } else { false }
    }

    @ViewBuilder private var drawing: some View {
        switch picture {
        case .sleepingSky:
            if let scene = QuietSky.scene {
                SkyView(scene, play: .once, showsKey: false, gap: Space.s4).accessibilityHidden(true)
            }
        case .blanche(let pose):
            Blanche(pose).padding(.bottom, Space.s4)
        }
    }

    /// The title of a screen for a failure, smaller inside a list.
    @ViewBuilder private var heading: some View {
        if isList {
            Text(title).font(BarkingFont.mono(.headline, size: 16, weight: .semibold))
                .foregroundStyle(Color.fg)
                .accessibilityAddTraits(.isHeader)
        } else {
            ScreenTitle(title, size: 22)
        }
    }
}

/// Read once: a list is drawn again at each change.
@MainActor
private enum QuietSky {
    static let scene = SkyScene.load("quiet")
}

#if DEBUG
#Preview("Moment") {
    PreviewMatrix {
        Moment(.sleepingSky, title: "No contacts yet", message: "Add someone from their code, or show them yours.") {
            PrimaryButton("Add a contact") {}
        }
        Moment(.blanche(.worried), title: "Barking could not finish erasing. Try again.") {
            PrimaryButton("Try again") {}
        }
    }
}
#endif
