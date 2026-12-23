import BarkingKit
import SwiftUI

/// The app lock holds (ruling "Verrouiller Barking"): Blanche, "Barking
/// is locked", "Unlock" and "Cancel". The owner check is asked for at once.
/// Nothing (names, avatars, items) is read before it succeeds, and the
/// extension never writes the lock's defaults: this unlock does not unlock
/// the app.
struct ShareLockView: View {
    /// The owner check (`ShareModel.unlock`): on success the sheet loads.
    let unlock: @MainActor () async -> Void
    let onCancel: () -> Void
    @State private var prompting = false

    var body: some View {
        VStack(spacing: 20) {
            Spacer()
            LockedBlanche(titled: true)
            ScreenTitle("Barking is locked", size: 22)
                .multilineTextAlignment(.center)
            PrimaryButton("Unlock", identifier: "share.unlock") { Task { await prompt() } }
            SecondaryButton("Cancel", action: onCancel)
                .accessibilityIdentifier("share.lockCancel")
            Spacer()
        }
        .padding(.horizontal, Space.section)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.surface.ignoresSafeArea())
        .task { await prompt() }
    }

    private func prompt() async {
        guard !prompting else { return }
        prompting = true
        defer { prompting = false }
        await unlock()
    }
}

/// No device yet, or a wipe under way: the sheet has nothing to send from.
struct ShareNotReadyView: View {
    let onClose: () -> Void

    var body: some View {
        VStack(spacing: 20) {
            Spacer()
            ScreenTitle("Open Barking to get started", size: 22)
                .multilineTextAlignment(.center)
            SecondaryButton("Close", action: onClose)
                .accessibilityIdentifier("share.close")
            Spacer()
        }
        .padding(.horizontal, Space.section)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Color.surface.ignoresSafeArea())
    }
}
