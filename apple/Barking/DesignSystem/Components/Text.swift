import SwiftUI

/// Section kicker written as a code comment: `// …`, in `accent`.
struct Eyebrow: View {
    let text: LocalizedStringKey
    init(_ text: LocalizedStringKey) { self.text = text }

    var body: some View {
        (Text(verbatim: "// ") + Text(text))
            .font(BarkingFont.mono(.footnote, size: 13))
            .foregroundStyle(Color.accent)
            .accessibilityAddTraits(.isHeader)
    }
}

/// Screen title in Fira Code 600.
struct ScreenTitle: View {
    private let text: Text
    var size: CGFloat = 30
    init(_ text: LocalizedStringKey, size: CGFloat = 30) {
        self.text = Text(text)
        self.size = size
    }

    /// Text from data (a contact's name): never a localization key.
    init(verbatim: String, size: CGFloat = 30) {
        self.text = Text(verbatim: verbatim)
        self.size = size
    }

    var body: some View {
        text
            .font(BarkingFont.mono(.largeTitle, size: size, weight: .semibold))
            .tracking(-0.5)
            .foregroundStyle(Color.fg)
            .accessibilityAddTraits(.isHeader)
    }
}

/// The only in-page section header: Fira Code 13/500 `fgMuted`, sentence
/// case, never uppercase-tracked. `Eyebrow` stays the only kicker.
struct SectionLabel: View {
    private let text: Text
    init(_ text: LocalizedStringKey) { self.text = Text(text) }
    /// Text from data (a day's title): never a localization key.
    init(verbatim: String) { self.text = Text(verbatim: verbatim) }

    var body: some View {
        text
            .font(.bSectionLabel)
            .foregroundStyle(Color.fgMuted)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isHeader)
    }
}

/// A small label on a row: "this device", "admin", "sent 12:01".
/// Fira Code 600 11, radius 4. A `FlowLayout` moves it to the next row;
/// only a tag wider than the whole row (French at AX sizes) wraps inside
/// itself, up to two lines, then truncates.
struct Tag: View {
    enum Style {
        case accent, neutral, ok, danger

        /// Asset names of the text and its ground.
        var tokens: (text: String, fill: String) {
            switch self {
            case .accent: ("accent", "wash")
            case .neutral: ("fgMuted", "field")
            case .ok: ("ok", "okBg")
            case .danger: ("danger", "surfaceCard")
            }
        }
    }

    private let text: Text
    let style: Style

    init(_ text: LocalizedStringKey, style: Style = .neutral) {
        self.text = Text(text)
        self.style = style
    }

    init(verbatim: String, style: Style = .neutral) {
        self.text = Text(verbatim: verbatim)
        self.style = style
    }

    var body: some View {
        let t = style.tokens
        let shape = RoundedRectangle(cornerRadius: Radius.tag)
        text
            .font(.bTag)
            .lineLimit(2)
            .multilineTextAlignment(.leading)
            .foregroundStyle(Color(t.text))
            .padding(.horizontal, 6).padding(.vertical, 2)
            .background(Color(t.fill), in: shape)
            .overlay { if style == .danger { shape.strokeBorder(Color.danger, lineWidth: 1) } }
    }
}

/// Lays its children out in rows, wrapping to the next row when the width
/// runs out (tags, chips).
struct FlowLayout: Layout {
    var spacing: CGFloat = 6

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = arrange(width: proposal.width ?? .infinity, subviews)
        let width = rows.map(\.width).max() ?? 0
        let height = rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(rows.count - 1, 0))
        return CGSize(width: width, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in arrange(width: bounds.width, subviews) {
            var x = bounds.minX
            for i in row.items {
                let size = Self.size(of: subviews[i], width: bounds.width)
                subviews[i].place(at: CGPoint(x: x, y: y + (row.height - size.height) / 2),
                                  proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row { var items: [Int] = []; var width: CGFloat = 0; var height: CGFloat = 0 }

    /// Its ideal size, but never wider than the row: a longer child wraps
    /// within the row instead of running past it.
    private static func size(of view: LayoutSubview, width: CGFloat) -> CGSize {
        let ideal = view.sizeThatFits(.unspecified)
        guard width.isFinite, ideal.width > width else { return ideal }
        return view.sizeThatFits(ProposedViewSize(width: width, height: nil))
    }

    private func arrange(width: CGFloat, _ subviews: Subviews) -> [Row] {
        var rows: [Row] = [Row()]
        for i in subviews.indices {
            let size = Self.size(of: subviews[i], width: width)
            let extra = rows[rows.count - 1].items.isEmpty ? size.width : rows[rows.count - 1].width + spacing + size.width
            if extra > width, !rows[rows.count - 1].items.isEmpty {
                rows.append(Row())
            }
            var row = rows[rows.count - 1]
            row.width = row.items.isEmpty ? size.width : row.width + spacing + size.width
            row.height = max(row.height, size.height)
            row.items.append(i)
            rows[rows.count - 1] = row
        }
        return rows.filter { !$0.items.isEmpty }
    }
}

/// A status as a glyph plus a word, never colour alone: reachable or
/// verified ● `ok`; waiting or offline ○ `warnFg` (nothing is lost, so not
/// red); checking ○ `fgSoft`; a threat or a wrong answer ✗ `danger`.
struct StatusDot: View {
    enum State {
        case ok, waiting, down, checking

        var glyph: String {
            switch self {
            case .ok: "●"
            case .waiting, .checking: "○"
            case .down: "✗"
            }
        }

        var token: String {
            switch self {
            case .ok: "ok"
            case .waiting: "warnFg"
            case .down: "danger"
            case .checking: "fgSoft"
            }
        }
    }

    let state: State
    private let label: Text

    init(_ state: State, label: LocalizedStringKey) {
        self.state = state
        self.label = Text(label)
    }

    /// A word already localized (a sync result with its counts).
    init(_ state: State, verbatim label: String) {
        self.state = state
        self.label = Text(verbatim: label)
    }

    var body: some View {
        HStack(spacing: 8) {
            // The system font: Fira Code draws ✗ and ● at another weight.
            Text(verbatim: state.glyph).font(.bSymbol(11, relativeTo: .caption, weight: .bold))
                .accessibilityHidden(true)
            label.font(.bMeta)
        }
        .foregroundStyle(Color(state.token))
        .accessibilityElement(children: .combine)
    }
}

#if DEBUG
#Preview("Text") {
    PreviewMatrix {
        Eyebrow("welcome")
        SectionLabel("Appearance")
        FlowLayout {
            Tag("this device", style: .accent)
            Tag(verbatim: "admin")
            Tag("verified", style: .ok)
            Tag("Remove", style: .danger)
        }
        StatusDot(.ok, label: "Verified")
        StatusDot(.waiting, label: "Unreachable right now · last known details")
        StatusDot(.checking, label: "Not synced yet")
        StatusDot(.down, label: "Do not trust this contact until you meet")
    }
}
#endif
