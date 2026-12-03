import BarkingKit
import SwiftUI

/// The provider's warning as a sheet (spec §9.5, spec GIF §9.2), from a
/// bubble or from Settings: what the provider receives, before anything
/// reaches it. "Not now" is the highlighted choice; it and a swipe down close
/// the sheet without turning anything on. `onUse` runs after "Use Klipy",
/// then the sheet closes.
struct ProviderWarningSheet: View {
    /// The provider (of the bubble's kind, or of GIFs): its name and privacy link.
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
                PrimaryButton("Not now", identifier: "providerWarning.notNow") { dismiss() }
                SecondaryButton("Use \(provider.name)") {
                    onUse()
                    dismiss()
                }
                .accessibilityIdentifier("providerWarning.use")
            }
            .presentationDetents([.medium, .large])
            .presentationBackground(Color.surface)
    }
}

#Preview("Warning") {
    Color.surface.sheet(isPresented: .constant(true)) {
        ProviderWarningSheet(provider: MediaProviderInfo(id: 1, name: "Klipy", warningVersion: 2,
                                                  privacyUrl: "https://klipy.com/support/privacy-policy", kinds: [.gif, .sticker, .clip, .meme]),
                        linkedDevices: 2, updated: true, onUse: {})
    }
}
