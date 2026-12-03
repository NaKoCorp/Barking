import BarkingKit
import SwiftUI

/// The GIF warning (spec GIF §9.2): what the provider receives, before
/// anything reaches it. The only path to turning GIFs on. "Not now" is the
/// highlighted choice; it and a swipe down close the sheet without turning
/// anything on. `onUse` runs after "Use GIFs", then the sheet closes.
struct GifWarningSheet: View {
    /// The active provider (`gifProvider()`): its name and privacy link.
    let provider: MediaProviderInfo
    /// My other devices: the consent applies to them too. No line at 0.
    let linkedDevices: Int
    /// The warning changed since the version accepted: "Updated" under the title.
    let updated: Bool
    let onUse: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ProviderWarningContent(provider: provider, linkedDevices: linkedDevices, updated: updated)
            .background(Color.surface)
            .ctaBar {
                PrimaryButton("Not now", identifier: "gifWarning.notNow") { dismiss() }
                SecondaryButton("Use GIFs") {
                    onUse()
                    dismiss()
                }
                .accessibilityIdentifier("gifWarning.use")
            }
            .presentationDetents([.medium, .large])
            .presentationBackground(Color.surface)
    }
}

#Preview("Warning") {
    Color.surface.sheet(isPresented: .constant(true)) {
        GifWarningSheet(provider: MediaProviderInfo(id: 1, name: "Klipy", warningVersion: 1,
                                                  privacyUrl: "https://klipy.com/support/privacy-policy", kinds: [.gif, .sticker, .clip, .meme]),
                        linkedDevices: 2, updated: true, onUse: {})
    }
}
