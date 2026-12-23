import SwiftUI

/// Blanche with her padlock, 128 pt: the app's cover (LockView) and the share
/// extension's lock, which compiles this file too. Where a title already says
/// that Barking is locked she is silent, and leaves her room to the words at
/// the accessibility text sizes; alone, she stays and says it.
struct LockedBlanche: View {
    let titled: Bool
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if !titled || !typeSize.isAccessibilitySize {
            Blanche(.locked, large: true, label: titled ? nil : "Barking is locked")
        }
    }
}
