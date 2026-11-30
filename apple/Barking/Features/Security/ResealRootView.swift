import BarkingKit
import SwiftUI

/// Settings › Security when the key locking the identity is gone (security
/// review M4: iOS deletes it with the passcode): the 24 words seal it again
/// to a new key, behind Face ID or the passcode.
struct ResealRootView: View {
    let core: CoreService
    @Environment(RootController.self) private var root
    @Environment(\.dismiss) private var dismiss
    /// Only its words are used: validation, paste and suggestions as on Recover.
    @State private var words = OnboardingModel()
    @State private var busy = false
    @State private var error: LocalizedStringKey?

    var body: some View {
        Group {
            Text("The key that locked your identity on this iPhone is gone, for example after its passcode was removed. Type your 24 words to lock it again behind Face ID or the passcode.")
                .font(.bBody).foregroundStyle(Color.fg)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            if !root.canProtect {
                Banner(kind: .danger, title: "Set a passcode on the iPhone first")
            }
            PhraseEntry(model: words)
            if let error {
                Text(error).font(.bBodySmall).foregroundStyle(Color.danger)
            }
        }
        .barkingScreen()
        .ctaBar {
            PrimaryButton("Lock again", enabled: words.canRecover && root.canProtect, isLoading: busy,
                          reason: RecoverView.reason(for: words.recoverBlocker), identifier: "security.reseal") {
                Task { await reseal() }
            }
        }
        .navigationTitle(Text("Lock your identity again"))
        // The words are the phrase: they never outlive the screen.
        .onDisappear { words.clearRecoveryWords() }
    }

    private func reseal() async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        switch await root.reseal(core, phrase: words.recoveryPhrase) {
        case .done:
            words.clearRecoveryWords()
            dismiss()
        case .wrongPhrase: error = "These 24 words do not match an identity."
        case .noPasscode: error = "Set a passcode on the iPhone first"
        case .failed: error = "Something went wrong. Your data is safe."
        }
    }
}
