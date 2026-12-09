import SwiftUI

/// The composer's "+" (spec partie H "Barre de saisie"): a system menu with
/// Photos, Appareil photo when the iPhone has a camera, Fichier (partie F),
/// then the disappearing delays, which this menu took over from the
/// hourglass. The ephemeral banner above the field stays the only sign that
/// a delay is on.
struct AttachMenu: View {
    @Bindable var model: ConversationModel
    let onPhotos: () -> Void
    /// nil without a camera: the row is hidden, never dead.
    let onCamera: (() -> Void)?
    /// The document picker.
    let onFile: () -> Void
    @State private var customizing = false
    @Environment(\.locale) private var locale

    /// The menu's rows, in order; the delays come after a divider.
    enum Row: Hashable { case photos, camera, file, delays }

    nonisolated static func rows(hasCamera: Bool) -> [Row] {
        hasCamera ? [.photos, .camera, .file, .delays] : [.photos, .file, .delays]
    }

    var body: some View {
        Menu {
            ForEach(Self.rows(hasCamera: onCamera != nil), id: \.self) { row($0) }
        } label: {
            Image(systemName: "plus").font(.bSymbol(17, weight: .semibold, maximum: 26))
                .foregroundStyle(Color.fgMuted)
                .frame(width: 44, height: 44)
                .contentShape(.rect)
        }
        // The rows read top to bottom as `rows` lists them (spec H), even
        // though the menu opens upwards, which the system would reverse.
        .menuOrder(.fixed)
        .accessibilityLabel(Text("Attach"))
        // The menu took the hourglass's place: the delay on is said here.
        .accessibilityValue(Text(verbatim: Self.delayValue(model.ttl, bundle: .strings(for: locale), locale: locale)))
        .accessibilityIdentifier("composer.attach")
        .sheet(isPresented: $customizing) {
            CustomDelaySheet(initial: model.ttl) { model.ttl = $0.seconds }
        }
    }

    @ViewBuilder private func row(_ row: Row) -> some View {
        switch row {
        case .photos:
            Button(action: onPhotos) { Label("Photos", systemImage: "photo.on.rectangle") }
        case .camera:
            if let onCamera {
                Button(action: onCamera) { Label("Camera", systemImage: "camera") }
            }
        case .file:
            Button(action: onFile) { Label("File", systemImage: "doc") }
        case .delays:
            Divider()
            Menu {
                EphemeralChoices(model: model) { customizing = true }
            } label: {
                Label("Disappearing messages", systemImage: "hourglass")
            }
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
/// the field is empty (plan Decisions "no microphone in C", turned on by
/// partie E). Same 44 pt circle, swapped by a fade.
enum ComposerTrailing {
    enum Mode: Equatable { case send, voice }

    /// Partie E: voice messages are on.
    static let voiceAvailable = true

    static func mode(draftEmpty: Bool, voiceAvailable: Bool) -> Mode {
        draftEmpty && voiceAvailable ? .voice : .send
    }
}

/// The circles of `ComposerTrailing`, one at a time: the send arrow, the
/// microphone (with its gesture), and while a voice is locked or in review
/// the arrow that sends it. Without a recorder (previews, the preview
/// sheet) there is no microphone.
struct ComposerTrailingControl: View {
    let mode: ComposerTrailing.Mode
    let canSend: Bool
    let recorder: VoiceRecorderModel?
    let onSend: () -> Void

    init(mode: ComposerTrailing.Mode, canSend: Bool, recorder: VoiceRecorderModel? = nil,
         onSend: @escaping () -> Void) {
        self.mode = mode
        self.canSend = canSend
        self.recorder = recorder
        self.onSend = onSend
    }

    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver

    enum Shown: Equatable { case send, mic, voiceSend }

    /// Holding keeps the microphone under the finger, whatever the field.
    /// With VoiceOver, locked keeps it too, as "Stop recording": the
    /// focused element stays and nothing is read into the open microphone.
    static func shown(phase: VoiceRecorderModel.Phase?, mode: ComposerTrailing.Mode,
                      voiceOver: Bool) -> Shown {
        guard let phase else { return .send }
        switch phase {
        case .holding: return .mic
        case .locked: return voiceOver ? .mic : .voiceSend
        case .review: return .voiceSend
        case .idle, .denied: return mode == .voice ? .mic : .send
        }
    }

    private var shown: Shown {
        Self.shown(phase: recorder?.phase, mode: mode, voiceOver: voiceOver || UITestFlags.voiceOver)
    }

    var body: some View {
        ZStack {
            switch (shown, recorder) {
            case (.mic, let recorder?): VoiceMicControl(recorder: recorder).transition(.opacity)
            case (.voiceSend, let recorder?): VoiceSendButton(recorder: recorder).transition(.opacity)
            default: sendButton.transition(.opacity)
            }
        }
        .barkingAnimation(Motion.feedback, value: shown)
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
}
