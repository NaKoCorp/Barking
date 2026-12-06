import BarkingKit
import LocalAuthentication
import SwiftUI

/// The last onboarding step (create and recover): says what Face ID guards,
/// then locks the identity and opens it once, so the system prompt comes
/// here, read in context, and not at the first return to the app (security
/// review M4). No "Not now": a cancelled prompt goes on, and the app asks
/// again the next time the identity is needed.
struct LockIdentityView: View {
    let core: CoreService
    /// "step 3 of 3" on a new identity; nil after a recovery (no counter there).
    let step: LocalizedStringKey?
    let onDone: () -> Void
    @Environment(RootController.self) private var root
    @State private var busy = false

    /// How this iPhone checks its owner: the button, the glyph and the text say it.
    enum Method: Equatable {
        case faceID, touchID, opticID, passcode

        static var current: Method {
            let ctx = LAContext()
            _ = ctx.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
            switch ctx.biometryType {
            case .faceID: return .faceID
            case .touchID: return .touchID
            case .opticID: return .opticID
            default: return .passcode
            }
        }

        var symbol: String {
            switch self {
            case .faceID: "faceid"
            case .touchID: "touchid"
            case .opticID: "opticid"
            case .passcode: "lock"
            }
        }

        var button: LocalizedStringKey {
            switch self {
            case .faceID: "Use Face ID"
            case .touchID: "Use Touch ID"
            case .opticID: "Use Optic ID"
            case .passcode: "Use the passcode"
            }
        }

        var explanation: LocalizedStringKey {
            switch self {
            case .faceID: "Your identity signs your code and holds your rescue key. Face ID keeps it closed if someone else has your phone."
            case .touchID: "Your identity signs your code and holds your rescue key. Touch ID keeps it closed if someone else has your phone."
            case .opticID: "Your identity signs your code and holds your rescue key. Optic ID keeps it closed if someone else has your phone."
            case .passcode: "Your identity signs your code and holds your rescue key. The iPhone passcode keeps it closed if someone else has your phone."
            }
        }
    }

    private let method = Method.current

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let step { Eyebrow(step) }
                ScreenTitle("Lock your identity on this iPhone", size: 26)
                Text(method.explanation)
                    .font(BarkingFont.sans(.body, size: 15))
                    .foregroundStyle(Color.fgMuted)
                    .fixedSize(horizontal: false, vertical: true)
                glyph
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, Space.s4)
                if root.canProtect {
                    PrimaryButton(method.button, isLoading: busy, identifier: "lock.use") { Task { await lock() } }
                    Text("Asked again when you come back to Barking or show your code.")
                        .font(BarkingFont.mono(.caption2, size: 11)).foregroundStyle(Color.fgMuted)
                } else {
                    Banner(kind: .warning, title: "Set a passcode on the iPhone to lock it",
                           message: "Until then, your identity is protected like the phone’s data.")
                    PrimaryButton("Continue", identifier: "lock.continue", action: onDone)
                }
            }
            .padding(24)
        }
        .background(Color.surfaceWelcome)
        .navigationTitle(Text("Lock your identity"))
        .toolbarTitleDisplayMode(.inline)
        // The identity exists now: going back to the words would only loop.
        .navigationBarBackButtonHidden(true)
    }

    /// The one visual of the step: the system's own glyph for the check this
    /// iPhone will ask for, on a quiet tile.
    private var glyph: some View {
        Image(systemName: method.symbol)
            .font(.bSymbol(44, relativeTo: .largeTitle, weight: .light, maximum: 56))
            .foregroundStyle(Color.accent)
            .frame(width: 96, height: 96)
            .background(Color.surfaceAlt, in: .rect(cornerRadius: Radius.panel))
            .accessibilityHidden(true)
    }

    private func lock() async {
        guard !busy else { return }
        busy = true
        let outcome = await root.lockNow(core)
        busy = false
        if outcome == .unlocked { Haptic.success.play() }
        onDone()
    }
}
