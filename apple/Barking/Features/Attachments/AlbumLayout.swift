import SwiftUI

/// Geometry of a photo album inside a bubble (plan, Decisions "album geometry"
/// and "nested radii"). Pure values: the view only places cells at `frames`.
///
/// Width `W = min(row width, 280)`, gap 2 pt, `c = (W - 2) / 2`. One item keeps
/// its ratio clamped to `0.75...2.0`; two sit side by side (`c x c`); three are
/// one `W x c` over two `c x c`; four to ten show a 2 x 2 grid of `c x c`, the
/// rest counted by `overflow` (count - 4, drawn as "+N" over the fourth cell).
struct AlbumLayout: Equatable {
    let frames: [CGRect]
    let size: CGSize
    /// Items not shown at all (count - 4, never negative).
    let overflow: Int

    static let gap: CGFloat = 2
    static let maxWidth: CGFloat = 280
    private static let ratioRange: ClosedRange<CGFloat> = 0.75...2.0

    /// Width over height; no dimensions (0 x 0) gives a square.
    static func ratio(width: UInt16, height: UInt16) -> CGFloat {
        guard width > 0, height > 0 else { return 1 }
        return CGFloat(width) / CGFloat(height)
    }

    /// A non-finite or non-positive ratio is a square.
    private static func sane(_ ratio: CGFloat) -> CGFloat {
        ratio.isFinite && ratio > 0 ? ratio : 1
    }

    /// `width` below one whole cell (or not finite) gives no frames at all.
    /// A grid is `2 * cell + gap` wide and as tall (whole points, gap exactly
    /// 2 pt, no empty strip), which is `width` for an even whole width.
    static func make(ratios: [CGFloat], width: CGFloat) -> AlbumLayout {
        let count = ratios.count
        guard count > 0, width.isFinite else { return AlbumLayout(frames: [], size: .zero, overflow: 0) }
        if count == 1 {
            guard width > 0 else { return AlbumLayout(frames: [], size: .zero, overflow: 0) }
            let ratio = min(max(sane(ratios[0]), ratioRange.lowerBound), ratioRange.upperBound)
            let height = width / ratio
            return AlbumLayout(frames: [CGRect(x: 0, y: 0, width: width, height: height)],
                               size: CGSize(width: width, height: height), overflow: 0)
        }
        let cell = ((width - gap) / 2).rounded(.down)
        guard cell >= 1 else { return AlbumLayout(frames: [], size: .zero, overflow: 0) }
        let side = 2 * cell + gap
        let far = cell + gap
        switch count {
        case 2:
            return AlbumLayout(
                frames: [CGRect(x: 0, y: 0, width: cell, height: cell),
                         CGRect(x: far, y: 0, width: cell, height: cell)],
                size: CGSize(width: side, height: cell), overflow: 0)
        case 3:
            return AlbumLayout(
                frames: [CGRect(x: 0, y: 0, width: side, height: cell),
                         CGRect(x: 0, y: far, width: cell, height: cell),
                         CGRect(x: far, y: far, width: cell, height: cell)],
                size: CGSize(width: side, height: side), overflow: 0)
        default:
            return AlbumLayout(
                frames: [CGRect(x: 0, y: 0, width: cell, height: cell),
                         CGRect(x: far, y: 0, width: cell, height: cell),
                         CGRect(x: 0, y: far, width: cell, height: cell),
                         CGRect(x: far, y: far, width: cell, height: cell)],
                size: CGSize(width: side, height: side), overflow: count - 4)
        }
    }

    /// Radii of one cell (H-V15): a corner on the grid's outer edge is 0,
    /// the bubble's clip drawing the outer shape; a corner facing a gap,
    /// inside the grid, is `Radius.tag`. One item has none.
    static func cornerRadii(for index: Int, count: Int) -> RectangleCornerRadii {
        let grid = make(ratios: Array(repeating: 1, count: min(max(count, 0), 4)), width: maxWidth)
        guard count > 1, grid.frames.indices.contains(index) else { return RectangleCornerRadii() }
        let frame = grid.frames[index]
        let outer = CGRect(origin: .zero, size: grid.size)
        func radius(_ x: CGFloat, _ y: CGFloat) -> CGFloat {
            x == outer.minX || x == outer.maxX || y == outer.minY || y == outer.maxY ? 0 : Radius.tag
        }
        return RectangleCornerRadii(topLeading: radius(frame.minX, frame.minY),
                                    bottomLeading: radius(frame.minX, frame.maxY),
                                    bottomTrailing: radius(frame.maxX, frame.maxY),
                                    topTrailing: radius(frame.maxX, frame.minY))
    }
}
