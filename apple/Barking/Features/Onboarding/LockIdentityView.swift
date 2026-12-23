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
    /// The steps of a new identity; nil after a recovery.
    let track: Track?
    /// The button was tapped, before any prompt.
    let onStart: () -> Void
    /// Prepares and shows the next page: the buttons wait for it too.
    let onDone: () async -> Void
    @Environment(RootController.self) private var root
    @State private var busy = false

    /// How this iPhone checks its owner: the button, the glyph and the text say it.
    enum Method: Equatable {
        case faceID, touchID, opticID, passcode

        static var current: Method {
            let ctx = LAContext()
            // The type is only known once the policy was evaluated.
            let usable = ctx.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
            return Method(ctx.biometryType, usable: usable)
        }

        /// Not set up, or refused to Barking: iOS asks for the passcode.
        init(_ biometry: LABiometryType, usable: Bool) {
            self = switch biometry {
            case .faceID where usable: .faceID
            case .touchID where usable: .touchID
            case .opticID where usable: .opticID
            default: .passcode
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
        Group {
            VStack(alignment: .leading, spacing: 0) {
                track.padding(.bottom, Space.s4)
                // Without a passcode nothing gets locked: no picture of it.
                if root.canProtect { StepScene("locked-key") }
                ScreenTitle("Lock your identity on this iPhone", size: 26)
            }
            Text(method.explanation)
                .font(BarkingFont.sans(.body, size: 15))
                .foregroundStyle(Color.fgMuted)
                .fixedSize(horizontal: false, vertical: true)
            if root.canProtect {
                PrimaryButton(method.button, isLoading: busy, identifier: "lock.use") { Task { await proceed(locking: true) } }
                Text("Asked again only when you show your code or add a device.")
                    .font(BarkingFont.mono(.caption2, size: 11)).foregroundStyle(Color.fgMuted)
            } else {
                Banner(kind: .warning, title: "Set a passcode on the iPhone to lock it",
                       message: "Until then, your identity is protected like the phone’s data.")
                PrimaryButton("Continue", isLoading: busy, identifier: "lock.continue") { Task { await proceed(locking: false) } }
            }
        }
        .barkingScreen(spacing: Space.s4)
        .navigationTitle(Text("Lock your identity"))
        .toolbarTitleDisplayMode(.inline)
        // The identity exists now: going back to the words would only loop.
        .navigationBarBackButtonHidden(true)
    }

    /// One tap: a second one, until the next page is there, does nothing.
    private func proceed(locking: Bool) async {
        guard !busy else { return }
        busy = true
        defer { busy = false }
        onStart()
        if locking, await root.lockNow(core) == .unlocked { Haptic.success.play() }
        await onDone()
    }
}
