import SwiftUI

/// The composer's "+" (spec partie H "Barre de saisie"): a system menu with
/// Photos, Appareil photo when the iPhone has a camera, then the
/// disappearing delays, which this menu took over from the hourglass. The
/// ephemeral banner above the field stays the only sign that a delay is on.
/// "Fichier" joins in partie F, between the camera and the divider.
struct AttachMenu: View {
    @Bindable var model: ConversationModel
    let onPhotos: () -> Void
    /// nil without a camera: the row is hidden, never dead.
    let onCamera: (() -> Void)?
    @State private var customizing = false
    @Environment(\.locale) private var locale

    var body: some View {
        Menu {
            Button(action: onPhotos) { Label("Photos", systemImage: "photo.on.rectangle") }
            if let onCamera {
                Button(action: onCamera) { Label("Camera", systemImage: "camera") }
            }
            Divider()
            Menu {
                EphemeralChoices(model: model) { customizing = true }
            } label: {
                Label("Disappearing messages", systemImage: "hourglass")
            }
        } label: {
            Image(systemName: "plus").font(.bSymbol(17, weight: .semibold, maximum: 26))
                .foregroundStyle(Color.fgMuted)
                .frame(width: 44, height: 44)
                .contentShape(.rect)
        }
        .accessibilityLabel(Text("Attach"))
        // The menu took the hourglass's place: the delay on is said here.
        .accessibilityValue(Text(verbatim: Self.delayValue(model.ttl, bundle: .strings(for: locale), locale: locale)))
        .accessibilityIdentifier("composer.attach")
        .sheet(isPresented: $customizing) {
            CustomDelaySheet(initial: model.ttl) { model.ttl = $0.seconds }
        }
    }
}

extension AttachMenu {
    /// "Disappearing messages, 1 hour" while a delay is set; empty without.
    static func delayValue(_ ttl: UInt32?, bundle: Bundle = .main, locale: Locale = .current) -> String {
        guard let ttl else { return "" }
        let delay = EphemeralDelay(seconds: ttl).longLabel(bundle: bundle, locale: locale)
        return String(localized: "Disappearing messages, \(delay)", bundle: bundle, locale: locale)
    }
}

/// The composer's right control: the send arrow, or the microphone when
/// the field is empty once partie E turns voice messages on (plan
/// Decisions "no microphone in C"). Same 44 pt circle, swapped by a fade.
enum ComposerTrailing {
    enum Mode: Equatable { case send, voice }

    /// Off until partie E: no microphone that does nothing.
    static let voiceAvailable = false

    static func mode(draftEmpty: Bool, voiceAvailable: Bool) -> Mode {
        draftEmpty && voiceAvailable ? .voice : .send
    }
}

/// The two circles of `ComposerTrailing`, one at a time.
struct ComposerTrailingControl: View {
    let mode: ComposerTrailing.Mode
    let canSend: Bool
    let onSend: () -> Void

    var body: some View {
        ZStack {
            switch mode {
            case .send: sendButton.transition(.opacity)
            case .voice: voiceButton.transition(.opacity)
            }
        }
        .barkingAnimation(Motion.feedback, value: mode)
    }

    private var sendButton: some View {
        Button(action: onSend) {
            // Disabled is a slot, never a translucent purple (U-3).
            Image(systemName: "arrow.up").font(.bSymbol(17, weight: .semibold, maximum: 26))
                .foregroundStyle(canSend ? Color.white : Color.fgDisabled)
                .frame(width: 44, height: 44)
                .background(canSend ? Color.accentFill : Color.fillDisabled, in: .circle)
                .overlay { if !canSend { Circle().strokeBorder(Color.borderDisabled, lineWidth: 1) } }
        }
        .disabled(!canSend)
        .accessibilityLabel(Text("Send"))
    }

    /// Partie E gives it its gesture; never shown before.
    private var voiceButton: some View {
        Image(systemName: "mic").font(.bSymbol(17, weight: .semibold, maximum: 26))
            .foregroundStyle(Color.white)
            .frame(width: 44, height: 44)
            .background(Color.accentFill, in: .circle)
            .accessibilityLabel(Text("Voice message"))
    }
}
