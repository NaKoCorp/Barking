import SwiftUI

/// Flat card: radius 12, 1 px `border`, no shadow.
struct Card<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        content
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.surfaceCard, in: .rect(cornerRadius: Radius.card))
            .overlay(RoundedRectangle(cornerRadius: Radius.card).stroke(Color.border, lineWidth: 1))
    }
}

/// Information, warning or danger banner (radius 10). The kind is also said
/// in words to VoiceOver: color is never the only signal.
struct Banner: View {
    enum Kind { case info, warning, danger }

    /// A trailing action (UI review U-23): "Check now ›", 44 pt, with a hint
    /// that says where it goes. Off (`enabled` false), it is disabled for
    /// VoiceOver too, keeps its 44 pt target, and says why in words: its
    /// hint shows in place of the label ("Resend possible in 6 h"), while
    /// VoiceOver hears the label, dimmed, then the hint.
    struct Action {
        let label: LocalizedStringKey
        let hint: LocalizedStringKey
        var enabled = true
        let perform: () -> Void
    }

    /// A close button in the top corner: its VoiceOver label, and what it does.
    struct Close {
        let label: LocalizedStringKey
        let identifier: String
        let perform: () -> Void
    }

    let kind: Kind
    let title: Text
    var message: LocalizedStringKey?
    var action: Action?
    var close: Close?

    init(kind: Kind, title: LocalizedStringKey, message: LocalizedStringKey? = nil, action: Action? = nil,
         close: Close? = nil) {
        self.init(kind: kind, title: Text(title), message: message, action: action)
        self.close = close
    }

    /// A title already localized (a sentence built with its arguments).
    init(kind: Kind, verbatim title: String, message: LocalizedStringKey? = nil, action: Action? = nil) {
        self.init(kind: kind, title: Text(verbatim: title), message: message, action: action)
    }

    private init(kind: Kind, title: Text, message: LocalizedStringKey?, action: Action?) {
        self.kind = kind
        self.title = title
        self.message = message
        self.action = action
    }

    /// `strong`: the bold title and the action. On a warning it is `warnStrong`
    /// (design system `warn-strong`), elsewhere the banner's own foreground.
    private var colors: (bg: Color, fg: Color, strong: Color, border: Color) {
        switch kind {
        case .info: (.bannerBg, .bannerFg, .bannerFg, .bannerBg)
        case .warning: (.warnBg, .warnFg, .warnStrong, .warnBorder)
        case .danger: (.surfaceCard, .danger, .danger, .danger)
        }
    }

    var body: some View {
        let content = VStack(alignment: .leading, spacing: Space.s1) {
            HStack(alignment: .top, spacing: 10) {
                HStack(alignment: .firstTextBaseline, spacing: 10) {
                    PixelIcon(kind == .info ? "info" : "warning", size: .small)
                    VStack(alignment: .leading, spacing: 2) {
                        title.fontWeight(.semibold).foregroundStyle(colors.strong)
                        if let message { Text(message) }
                    }
                }
                Spacer(minLength: 0)
                if let close {
                    Button(action: close.perform) {
                        PixelIcon("cross")
                            .frame(width: 44, height: 44)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    // The 44 pt target reaches past the padding, not the text.
                    .padding(.top, -12).padding(.trailing, -12)
                    .accessibilityLabel(Text(close.label))
                    .accessibilityIdentifier(close.identifier)
                }
            }
            if let action {
                // The banner's strong colour (`warnStrong` on a warning): 4.5:1 or
                // more on its ground, where `accent` is not on every banner.
                Button(action: action.perform) {
                    HStack(spacing: Space.s1) {
                        Text(action.enabled ? action.label : action.hint)
                        if action.enabled { Text(verbatim: "›").accessibilityHidden(true) }
                    }
                    .font(BarkingFont.mono(.footnote, size: 13, weight: .semibold))
                    .multilineTextAlignment(.trailing)
                    .frame(minHeight: 44)
                    .contentShape(.rect)
                }
                // Disabled, the hint ("Resend possible in 24 h") stays readable in
                // the banner's text colour: never an opacity (design system,
                // Interaction states). VoiceOver still hears it as dimmed.
                .buttonStyle(UndimmedButtonStyle())
                .foregroundStyle(action.enabled ? colors.strong : colors.fg)
                .disabled(!action.enabled)
                .accessibilityLabel(Text(action.label))
                .accessibilityHint(Text(action.hint))
                .frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
        .font(.bBodySmall)
        .foregroundStyle(colors.fg)
        .padding(.horizontal, 12)
        .padding(.top, 12)
        .padding(.bottom, action == nil ? 12 : 0)
        .background(colors.bg, in: .rect(cornerRadius: Radius.chip))
        .overlay(RoundedRectangle(cornerRadius: Radius.chip).stroke(colors.border, lineWidth: 1))
        if action == nil && close == nil {
            content.accessibilityElement(children: .combine)
        } else {
            // The text and the action stay two elements: a combined banner
            // would hide its button.
            content.accessibilityElement(children: .contain)
        }
    }
}

/// A group of rows on a flat card (UI review §4): `surfaceCard`, radius 12,
/// 1 px `border`, and a 1 px `border` divider between rows. Brand screens
/// use it in place of `Form`, whose iOS 26 rows turn into capsules.
struct FormCard<Content: View>: View {
    @ViewBuilder let content: Content

    init(@ViewBuilder content: () -> Content) { self.content = content() }

    var body: some View {
        VStack(spacing: 0) {
            Group(subviews: content) { rows in
                ForEach(rows) { row in
                    if row.id != rows.first?.id { Rectangle().fill(Color.border).frame(height: 1) }
                    row
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.surfaceCard, in: .rect(cornerRadius: Radius.card))
        .overlay(RoundedRectangle(cornerRadius: Radius.card).stroke(Color.border, lineWidth: 1))
    }
}

/// Sizes of a `FormRow`.
enum FormRowMetrics {
    /// Row inset inside a card.
    static let inset: CGFloat = 16

    static func minHeight(hasSubtitle: Bool) -> CGFloat { hasSubtitle ? 56 : 44 }
}

/// One row of a `FormCard`: an optional icon tile, a title (sans 15
/// semibold) and subtitle (sans 13 `fgMuted`) that wrap leading, and an
/// accessory (a chevron, a switch, a menu, a value).
struct FormRow<Accessory: View>: View {
    private let title: Text
    private let subtitle: Text?
    private let icon: String?
    /// The icon's colour: `accent`, or `danger` for a row that says what
    /// no longer works.
    private let iconTint: Color
    private let accessory: Accessory
    /// The icon tile grows with the text, up to 48 pt.
    @ScaledMetric(relativeTo: .subheadline) private var tile: CGFloat = 32

    init(_ title: LocalizedStringKey, subtitle: LocalizedStringKey? = nil, icon: String? = nil,
         iconTint: Color = .accent, @ViewBuilder accessory: () -> Accessory) {
        self.init(title: Text(title), subtitle: subtitle.map { Text($0) }, icon: icon, iconTint: iconTint,
                  accessory: accessory)
    }

    /// Title or subtitle from data or with a custom look (a device name, a
    /// fingerprint).
    init(title: Text, subtitle: Text? = nil, icon: String? = nil, iconTint: Color = .accent,
         @ViewBuilder accessory: () -> Accessory) {
        self.title = title
        self.subtitle = subtitle
        self.icon = icon
        self.iconTint = iconTint
        self.accessory = accessory()
    }

    var body: some View {
        HStack(spacing: Space.s3) {
            if let icon {
                PixelIcon(icon)
                    .foregroundStyle(iconTint)
                    .frame(width: min(tile, 48), height: min(tile, 48))
                    .background(Color.wash, in: .rect(cornerRadius: Radius.tile))
            }
            // Leading, also when a long French subtitle wraps (U-10).
            VStack(alignment: .leading, spacing: 2) {
                title.font(.bBody.weight(.semibold)).foregroundStyle(Color.fg)
                subtitle?.font(BarkingFont.sans(.footnote, size: 13)).foregroundStyle(Color.fgMuted)
            }
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            accessory
        }
        .padding(.horizontal, FormRowMetrics.inset)
        .padding(.vertical, Space.s2)
        .frame(minHeight: FormRowMetrics.minHeight(hasSubtitle: subtitle != nil))
        .contentShape(.rect)
    }
}

extension FormRow where Accessory == EmptyView {
    init(_ title: LocalizedStringKey, subtitle: LocalizedStringKey? = nil, icon: String? = nil,
         iconTint: Color = .accent) {
        self.init(title, subtitle: subtitle, icon: icon, iconTint: iconTint) { EmptyView() }
    }
}

/// The trailing icon of a row that opens something: a chevron, or an
/// arrow for a row that leaves the app. Not read by VoiceOver.
struct RowGlyph: View {
    var icon = "chevron-right"

    var body: some View {
        PixelIcon(icon, size: .small).foregroundStyle(Color.fgMuted)
    }
}

enum DangerZoneMetrics {
    /// Added to the screen's 24 pt section gap: 32 pt above the zone.
    static let extraTop: CGFloat = Space.danger - Space.section
}

/// The destructive actions of a screen, at the bottom, 32 pt below the rest
/// and on no shared card (UI review U-2). Placed in a `barkingScreen` stack.
struct DangerZone<Content: View>: View {
    let label: LocalizedStringKey?
    @ViewBuilder let content: Content

    init(_ label: LocalizedStringKey? = nil, @ViewBuilder content: () -> Content) {
        self.label = label
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Space.s2) {
            if let label { SectionLabel(label) }
            content
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, DangerZoneMetrics.extraTop)
    }
}

extension View {
    /// A brand screen (UI review §4): `surface` ground, 20 pt gutter, 24 pt
    /// between sections (or `spacing`), and room for the floating tab bar on
    /// a tab root.
    func barkingScreen(tabRoot: Bool = false, spacing: CGFloat = Space.section) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: spacing) { self }
                .padding(.horizontal, Space.gutter)
                .padding(.top, Space.s2)
                .padding(.bottom, Space.section)
                .coordinateSpace(.barkingContent)
        }
        .scrollDismissesKeyboard(.interactively)
        .contentMargins(.bottom, tabRoot ? 96 : 0, for: .scrollContent)
        .background(Color.surface)
    }

    /// Where this view of a `barkingScreen` ends, and how much the screen
    /// shows: the same at any scroll position. `id` is what the place
    /// depends on: another one is measured again.
    func onFirstScreen<ID: Equatable & Sendable>(id: ID, _ action: @escaping (FirstScreenSpot<ID>) -> Void) -> some View {
        onGeometryChange(for: FirstScreenSpot<ID>.self) { proxy in
            FirstScreenSpot(id: id, end: proxy.frame(in: .barkingContent).maxY,
                            screen: proxy.bounds(of: .scrollView)?.height ?? 0)
        } action: { action($0) }
    }

    /// The screen's call to action, pinned above the keyboard and the home
    /// indicator, never in a list row (U-4): 20 pt gutter, 12 pt top,
    /// `surface` ground and a 1 px `border` on top.
    func ctaBar<Bar: View>(@ViewBuilder _ bar: () -> Bar) -> some View {
        safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(spacing: Space.s2, content: bar)
                .padding(.horizontal, Space.gutter)
                .padding(.top, Space.s3)
                .padding(.bottom, Space.s2)
                .frame(maxWidth: .infinity)
                .background(Color.surface)
                .overlay(alignment: .top) { Rectangle().fill(Color.border).frame(height: 1) }
        }
    }
}

/// The end of a view, from the top of what its `barkingScreen` scrolls.
struct FirstScreenSpot<ID: Equatable & Sendable>: Equatable, Sendable {
    let id: ID
    let end: CGFloat
    /// The height shown between the bars; 0 before the screen has one.
    let screen: CGFloat
}

extension CoordinateSpaceProtocol where Self == NamedCoordinateSpace {
    /// What a `barkingScreen` scrolls, from its top.
    fileprivate static var barkingContent: NamedCoordinateSpace { .named("barkingScreen.content") }
}

#if DEBUG
#Preview("Form card") {
    PreviewMatrix {
        FormCard {
            FormRow("Linked devices", subtitle: "receive, write, send", icon: "device") { RowGlyph() }
            FormRow("Security", subtitle: "Lock and erase", icon: "padlock") { RowGlyph() }
            FormRow("Lock Barking") { Toggle(isOn: .constant(true)) { EmptyView() }.labelsHidden().tint(Color.toggleOn) }
        }
    }
}
#endif

/// A plain button that keeps its label as drawn when disabled: `.plain`
/// lowers the opacity, which the design system rules out (a disabled
/// control says why in readable text instead).
struct UndimmedButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        // Feedback on press only, as `.plain` gives.
        configuration.label.opacity(configuration.isPressed ? 0.6 : 1)
    }
}
