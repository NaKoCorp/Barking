import SwiftUI

/// The thumbnail sizes, named once (H-V18): the preview sheet's row, and
/// the share sheet's grid.
enum Thumb {
    static let preview: CGFloat = 56
    static let share: CGFloat = 72
}

/// The one control that takes an item out of a selection (H-V18), in the
/// preview sheet and the share sheet alike: a cross in `surfaceCard` on a
/// 24 pt `fgMuted` disc, in a 44 pt target. Placed on a tile with
/// `.overlay(alignment: .topTrailing) { RemoveBadge(…).offset(RemoveTarget.offset) }`.
/// Compiled by the share extension too.
struct RemoveBadge: View {
    /// What VoiceOver says, localized by the caller ("Remove photo 2").
    let label: String
    let action: () -> Void

    static let glyph: CGFloat = 24

    var body: some View {
        Button(action: action) {
            PixelIcon("cross", size: .small)
                .foregroundStyle(Color.surfaceCard)
                .frame(width: Self.glyph, height: Self.glyph)
                .background(Color.fgMuted, in: .circle)
                .frame(width: RemoveTarget.side, height: RemoveTarget.side)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
    }
}

/// Where a thumbnail's remove control sits: a 44 pt target centred near the
/// tile's top-trailing corner (4 pt in), aligned top-trailing then shifted
/// out, so that it never covers the tile's centre, and its 24 pt glyph
/// stops at the next tile, 8 pt on (#134).
enum RemoveTarget {
    static let side: CGFloat = 44
    static let offset = CGSize(width: side / 2 - 4, height: -(side / 2 - 4))

    /// The target's frame over a tile of `tile` points at the origin.
    static func frame(tile: CGFloat) -> CGRect {
        CGRect(x: tile - side + offset.width, y: offset.height, width: side, height: side)
    }
}

/// How many items are chosen, as a limit and not a page (H-V7): « 1 sur 10
/// max », in Fira and `fgMuted` where a count shows (the preview sheet, the
/// share sheet). `bundle` is the caller's table: the app's, or the share
/// extension's own.
enum SelectionCount {
    static func text(_ count: Int, of limit: Int, bundle: Bundle = .main, locale: Locale = .current) -> String {
        String(localized: "\(count) of \(limit) max", bundle: bundle, locale: locale)
    }
}
