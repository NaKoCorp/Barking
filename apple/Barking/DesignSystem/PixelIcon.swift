import SwiftUI
import UIKit

/// The two sizes of an icon. Its grid is 12 × 12, so a cell is 2 pt or 1 pt
/// wide: nothing in between, and never scaled with the text.
enum PixelIconSize {
    /// 24 pt: controls, tiles, bars and menus.
    case regular
    /// 12 pt: inline, beside small text.
    case small

    var points: CGFloat {
        switch self {
        case .regular: 24
        case .small: 12
        }
    }

    /// From the icon's top to the baseline of the text beside it.
    fileprivate var baseline: CGFloat {
        switch self {
        case .regular: 17
        case .small: 11
        }
    }

    fileprivate func asset(_ name: String) -> String {
        switch self {
        case .regular: "icon-\(name)"
        case .small: "icon-small-\(name)"
        }
    }
}

/// An icon of the app: a pictogram of `design/sky`, one square per cell, in
/// the foreground style of its context. A decoration for VoiceOver, unless
/// the call site labels it: the control or the text beside it says what it is.
struct PixelIcon: View {
    let name: String
    let size: PixelIconSize

    init(_ name: String, size: PixelIconSize = .regular) {
        self.name = name
        self.size = size
    }

    var body: some View {
        let baseline = size.baseline
        Image.pixel(name, size: size)
            .frame(width: size.points, height: size.points)
            // An image has no baseline of its own: this one centres the icon
            // on the capitals of the text beside it.
            .alignmentGuide(.firstTextBaseline) { _ in baseline }
            .alignmentGuide(.lastTextBaseline) { _ in baseline }
    }
}

extension Image {
    /// The icon as a bare image, decorative: inside a `Text` or a preview.
    /// Elsewhere, `PixelIcon`.
    static func pixel(_ name: String, size: PixelIconSize = .regular) -> Image {
        Image(decorative: size.asset(name)).renderingMode(.template).interpolation(.none)
    }

    /// The icon of a label the system draws: a tab, a menu row, a swipe
    /// action, a toolbar item. `label` repeats the words beside it: iOS gives
    /// VoiceOver no name at all for a menu row whose image is decorative.
    static func pixel(_ name: String, label: Text) -> Image {
        Image(PixelIconSize.regular.asset(name), label: label).renderingMode(.template).interpolation(.none)
    }
}

extension Label where Title == Text, Icon == Image {
    /// A label whose icon the system draws (a tab, a menu row, a swipe
    /// action, a toolbar item).
    init(_ title: LocalizedStringKey, pixel name: String) {
        self.init { Text(title) } icon: { Image.pixel(name, label: Text(title)) }
    }
}

extension UIImage {
    /// The icon for UIKit, as a template: `withTintColor` colours it.
    static func pixel(_ name: String, size: PixelIconSize = .regular) -> UIImage? {
        UIImage(named: size.asset(name))?.withRenderingMode(.alwaysTemplate)
    }
}
