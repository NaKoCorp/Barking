import BarkingKit
import SwiftUI

/// The first screen. The sky lives in the gap between the header and the
/// text, never over them. When the text is too tall for the screen
/// (accessibility sizes, French), the screen scrolls instead of truncating,
/// and has no sky. The terms line sits above the buttons: at any text size
/// it is read before a button that goes on.
struct WelcomeView: View {
    let onCreate: () -> Void
    let onExisting: () -> Void
    @Environment(\.locale) private var locale

    var body: some View {
        ViewThatFits(in: .vertical) {
            content
            ScrollView { content }.scrollBounceBehavior(.basedOnSize)
        }
        .background(Color.surface.ignoresSafeArea())
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                MadeInFranceChip()
                Spacer()
                AppearanceIcons()
            }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("welcome.header")
            WelcomeSkyGap()
            VStack(alignment: .leading, spacing: 16) {
                Eyebrow("welcome")
                Text(verbatim: "Barking")
                    .font(BarkingFont.mono(.largeTitle, size: 44, weight: .semibold))
                    .tracking(-1.5)
                    .foregroundStyle(Color.fg)
                    .accessibilityAddTraits(.isHeader)
                Text("Messages that get through. Even when the internet doesn't.")
                    .font(BarkingFont.sans(.title3, size: 17))
                    .foregroundStyle(Color.fgMuted)
                VStack(alignment: .leading, spacing: 4) {
                    Check("No phone number")
                    Check("No central server")
                    Check("End-to-end encrypted, post-quantum")
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("welcome.text")
            VStack(spacing: 12) {
                // Both links leave the app for the browser.
                Text(Self.terms(bundle: .strings(for: locale), locale: locale))
                    .font(BarkingFont.sans(.footnote, size: 13))
                    .foregroundStyle(Color.fgMuted)
                    .tint(Color.accent)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.bottom, 4)
                    .accessibilityIdentifier("welcome.terms")
                PrimaryButton("Create my identity", identifier: "welcome.create", action: onCreate)
                SecondaryButton("I already have an identity", action: onExisting)
                    .accessibilityIdentifier("welcome.existing")
                Text("by NakoCorp · AGPL-3.0")
                    .font(BarkingFont.mono(.caption2, size: 11))
                    .foregroundStyle(Color.fgMuted)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: .infinity)
            }
            .fixedSize(horizontal: false, vertical: true)
            .padding(.top, 32)
        }
        .padding(.horizontal, 24)
        .padding(.top, 16)
        .padding(.bottom, 20)
    }

    /// Creating, recovering or linking an identity accepts the terms: the
    /// line says so, and that abuse is not tolerated, with the two pages in
    /// `locale`'s language. The links are underlined: colour is not their
    /// only signal.
    static func terms(bundle: Bundle = .main, locale: Locale = .current) -> AttributedString {
        let text = String(localized: "By continuing, you accept the [Terms of use](\(LegalLinks.terms(for: locale).absoluteString)) and the [Privacy policy](\(LegalLinks.privacy(for: locale).absoluteString)). Abusive or illegal content is not tolerated.",
                          bundle: bundle, locale: locale)
        guard var line = try? AttributedString(markdown: text) else { return AttributedString(text) }
        for run in line.runs where run.link != nil {
            line[run.range].underlineStyle = .single
        }
        return line
    }

    private struct Check: View {
        let text: LocalizedStringKey
        init(_ text: LocalizedStringKey) { self.text = text }
        var body: some View {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                // The system font: Fira Code draws ✓ like a √.
                Text(verbatim: "✓").font(.bSymbol(13, relativeTo: .footnote, weight: .bold))
                    .foregroundStyle(Color.ok).accessibilityHidden(true)
                Text(text).foregroundStyle(Color.fgMuted)
            }
            .font(BarkingFont.mono(.footnote, size: 12.5))
        }
    }
}

/// The gap between the header and the text, with the largest sky it holds.
private struct WelcomeSkyGap: View {
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        GeometryReader { geometry in
            let id = WelcomeSky.choose(free: geometry.size.height) {
                WelcomeSky.fits($0, width: geometry.size.width, locale: locale, typeSize: typeSize)
            }
            if let scene = WelcomeSky.scenes.first(where: { $0.id == id }) {
                SkyView(scene, play: .repeats, showsKey: false)
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("welcome.sky")
                    .frame(maxHeight: .infinity)
            }
        }
        .frame(minHeight: WelcomeSky.gap, idealHeight: WelcomeSky.gap, maxHeight: .infinity)
    }
}

/// Which sky Welcome shows: the one of a message on its way, with Blanche,
/// or its low version without her.
enum WelcomeSky {
    /// The room kept above a sky, and under it.
    static let margin: CGFloat = Space.s3
    /// Between the header and the text when there is no sky.
    static let gap: CGFloat = Space.danger
    static let heights: [(id: String, height: CGFloat)] = [("route", 164), ("welcome-low", 68)]
    /// Read once, when Welcome is first shown: each is a whole file.
    static let scenes = heights.compactMap { SkyScene.load($0.id) }

    /// The first sky that holds in `free` points of height with its margins,
    /// and that `fits` otherwise; nil when none does.
    static func choose(free: CGFloat, fits: (String) -> Bool = { _ in true }) -> String? {
        heights.first { free >= $0.height + 2 * margin && fits($0.id) }?.id
    }

    /// The file reads, and its labels hold in this width at this text size.
    static func fits(_ id: String, width: CGFloat, locale: Locale, typeSize: DynamicTypeSize) -> Bool {
        guard !typeSize.isAccessibilitySize, let scene = scenes.first(where: { $0.id == id }) else { return false }
        let plates = SkyPlate.placed(of: scene, locale: locale, typeSize: typeSize)
        return SkyPlate.width(for: plates.map(\.frame), over: scene.drawing).map { $0 <= width } ?? false
    }
}
