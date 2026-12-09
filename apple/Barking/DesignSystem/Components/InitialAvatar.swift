import SwiftUI

/// A contact's initial on its stable colour: `Avatar` without the photo or
/// emoji I gave the contact. Shared with the share extension, which has no
/// `AvatarStore`.
struct InitialAvatar: View {
    let name: String
    let fingerprint: String
    var size: CGFloat = 48

    var body: some View {
        let c = AvatarPalette.colors(for: fingerprint)
        Self.initial(of: name, size: size, color: c.text)
            .frame(width: size, height: size)
            .background(c.fill)
            .clipShape(.circle)
            .accessibilityHidden(true)
    }

    /// The initial alone, as `Avatar` draws it without a photo or an emoji.
    static func initial(of name: String, size: CGFloat, color: Color) -> some View {
        Text(String(name.first ?? "?").uppercased())
            .font(.system(size: size * 0.38, weight: .bold))
            .foregroundStyle(color)
    }
}
