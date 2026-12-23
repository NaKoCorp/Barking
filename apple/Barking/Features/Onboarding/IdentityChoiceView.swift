import SwiftUI

/// "I already have an identity": the two ways back, each with its scene and
/// what it brings back. The scenes play once, one after the other. At the
/// accessibility text sizes there are none: the lines say it all.
struct IdentityChoiceView: View {
    let onDevice: () -> Void
    let onWords: () -> Void
    /// The first scene is over: the second one may play.
    @State private var firstIsOver = Self.device == nil

    // Read once, when the screen is first shown: each is a whole file.
    private static let device = SkyScene.load("second-device")
    private static let words = SkyScene.load("key-again")

    init(onDevice: @escaping () -> Void, onWords: @escaping () -> Void) {
        self.onDevice = onDevice
        self.onWords = onWords
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s3) {
            Choice(title: "I still have my other device", action: onDevice) {
                if let scene = Self.device {
                    SkyView(scene, play: .once, showsKey: false, gap: Space.s3, onEnd: { firstIsOver = true })
                }
            } lines: {
                ComebackLine("Your identity and your contacts", icon: "check")
                ComebackLine("Your history, if you choose it", icon: "check")
                ComebackLine("It must be your admin device: the one where you created or recovered your identity, or the one you handed that role to.",
                     icon: "key")
            }
            .accessibilityIdentifier("existing.device")
            Choice(title: "I only have my 24 words", action: onWords) {
                if let scene = Self.words {
                    SkyView(scene, play: .once, showsKey: false, waits: !firstIsOver, gap: Space.s3)
                }
            } lines: {
                ComebackLine("Your identity", icon: "check")
                ComebackLine("Your contacts, if you had turned on their backup", icon: "people")
                ComebackLine("Your history does not come back", icon: "cross")
            }
            .accessibilityIdentifier("existing.words")
            Text("If you have both, use your other device: it transfers the most.")
                .font(.bBody).foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
        }
        .barkingScreen()
        .navigationTitle(Text("I already have an identity"))
        .toolbarTitleDisplayMode(.inline)
    }
}

/// A large choice: one button, read as its title and its lines. On
/// `surface`, the ground of a sky.
private struct Choice<Scene: View, Lines: View>: View {
    let title: LocalizedStringKey
    let action: () -> Void
    @ViewBuilder let scene: Scene
    @ViewBuilder let lines: Lines

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.card)
        Button(action: action) {
            // No spacing: a scene that is not drawn leaves no gap.
            VStack(alignment: .leading, spacing: 0) {
                scene.accessibilityHidden(true)
                HStack(alignment: .firstTextBaseline, spacing: Space.s2) {
                    Text(title).font(.bNavTitle).foregroundStyle(Color.fg)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    RowGlyph()
                }
                .padding(.bottom, Space.s2)
                VStack(alignment: .leading, spacing: Space.s1) { lines }
            }
            .multilineTextAlignment(.leading)
            .fixedSize(horizontal: false, vertical: true)
            .padding(Space.s3)
            .background(Color.surface, in: shape)
            .overlay(shape.strokeBorder(DotSkyColor.borderControl, lineWidth: 1))
            .contentShape(shape)
        }
        .buttonStyle(UndimmedButtonStyle())
    }
}

/// What comes back, or not, with its icon.
struct ComebackLine: View {
    let text: LocalizedStringKey
    let icon: String

    init(_ text: LocalizedStringKey, icon: String) {
        self.text = text
        self.icon = icon
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Space.s2) {
            PixelIcon(icon, size: .small).foregroundStyle(Color.accent)
            Text(text).font(.bBody).foregroundStyle(Color.fgMuted)
        }
    }
}

#if DEBUG
#Preview("The choice of a way back") {
    NavigationStack { IdentityChoiceView(onDevice: {}, onWords: {}) }
}
#endif
