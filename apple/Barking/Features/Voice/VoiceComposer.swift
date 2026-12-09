import BarkingKit
import SwiftUI

/// The composer's voice recording (spec partie E, spec H "Enregistrement",
/// plan Task 10): the microphone and its gesture, the rows that take the
/// field's place while holding, locked and in review, the hint and the
/// lock above the microphone. The model decides; these views draw it and
/// pass the touches on. Haptics come from the model only.
extension VoiceRecorderModel {
    /// The recorder of one conversation. The engine comes first, and its
    /// `onPreempted` reaches the model through a weak link set once the
    /// model exists: no retain cycle, and a pre-emption before that finds
    /// nothing to stop. `-BarkingUITestFakeMic`: a fake microphone, access
    /// granted (its clock ten times slower with `-BarkingUITestSlowMic`).
    static func make(contact: String, focus: AudioFocus, drafts: VoiceDraftStore,
                     send: @escaping @MainActor (VoiceDraft) async -> Bool) -> VoiceRecorderModel {
        #if BARKING_DEV
        if UITestFlags.fakeMic {
            let origin = Date()
            let engine = UITestFlags.slowMic
                ? FakeMicEngine { origin.addingTimeInterval(Date().timeIntervalSince(origin) / 10) }
                : FakeMicEngine()
            return VoiceRecorderModel(contact: contact, engine: engine, drafts: drafts,
                                      access: { .allowed }, request: { true }, send: send)
        }
        #endif
        let link = RecorderLink()
        let engine = AudioRecorderEngine(focus: focus, onPreempted: { [link] in link.model?.interrupted() })
        let made = VoiceRecorderModel(contact: contact, engine: engine, drafts: drafts, send: send)
        link.model = made
        return made
    }

    /// Holding, locked or in review: a row takes the place of the field,
    /// the "+" and the media icon.
    var showsRow: Bool {
        switch phase {
        case .holding, .locked, .review: true
        case .idle, .denied: false
        }
    }
}

/// The engine's way back to its model, which is made after it.
@MainActor
private final class RecorderLink {
    weak var model: VoiceRecorderModel?
}

/// Where VoiceOver goes as the recording changes (plan Decisions
/// "VoiceOver"): to "Listen again" once stopped. While recording it stays
/// on the microphone, which becomes "Stop recording": nothing is read into
/// the open microphone.
enum VoiceComposerFocus: Hashable {
    case listen
}

extension VoicePlayer {
    /// The draft is going (sent or deleted): it stops playing.
    func stopDraft(_ draft: VoiceDraft) {
        guard let current, current.key == nil, current.url == draft.file else { return }
        stop()
    }
}

// MARK: The right circle

/// The 44 pt microphone, where the send arrow is when the field is empty.
/// Holding it records, sliding left cancels, sliding up locks, lifting
/// sends. With VoiceOver (or `-BarkingUITestVoiceOver`) it is a button with
/// two taps, start and stop; every user also has the default action, so
/// the hold is never the only path (Voice Control, Switch Control, Full
/// Keyboard Access).
struct VoiceMicControl: View {
    let recorder: VoiceRecorderModel
    @Environment(\.accessibilityVoiceOverEnabled) private var voiceOver
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The finger is down; reset by the system when the gesture ends or is
    /// cancelled.
    @GestureState private var touching = false
    /// The model was told of this press and not yet of its end.
    @State private var pressed = false

    var body: some View {
        Group {
            if voiceOver || UITestFlags.voiceOver {
                // The button's own activation is the one path: one
                // double-tap, one `toggle`.
                Button(action: toggle) { circle }
                    .buttonStyle(.plain)
            } else {
                circle
                    .contentShape(.circle)
                    .gesture(press)
                    .accessibilityAddTraits(.isButton)
                    // Voice Control, Switch Control, Full Keyboard Access.
                    .accessibilityAction(.default, toggle)
            }
        }
        .accessibilityLabel(recorder.phase == .locked ? Text("Stop recording") : Text("Record a voice message"))
        .accessibilityIdentifier("composer.mic")
        .onChange(of: touching) { _, down in
            // The system cancelled the gesture (no `onEnded`): that is no
            // release, so nothing is sent; a hold stops into review. A
            // locked recording lost its gesture by design and goes on.
            guard !down, pressed else { return }
            pressed = false
            guard recorder.phase != .locked else { return }
            recorder.leave()
        }
    }

    private var circle: some View {
        // Locked (the VoiceOver path keeps it then): the stop.
        Image(systemName: recorder.phase == .locked ? "stop.fill" : "mic")
            .font(.bSymbol(17, weight: .semibold, maximum: 26))
            .foregroundStyle(Color.onMedia)
            .frame(width: 44, height: 44)
            .background(Color.accentFill, in: .circle)
            .scaleEffect(Self.scale(phase: recorder.phase, reduceMotion: reduceMotion))
            .barkingAnimation(Motion.feedback, value: recorder.phase == .holding)
    }

    /// The pressed state (H-V21): 1.1 while the finger holds it, 1.0
    /// otherwise; never scaled under Reduce Motion or without animations.
    /// Locked, the finger is gone: 1.0.
    nonisolated static func scale(phase: VoiceRecorderModel.Phase, reduceMotion: Bool,
                                  testsOff: Bool = Motion.testsOff) -> CGFloat {
        phase == .holding && !reduceMotion && !testsOff ? 1.1 : 1
    }

    private var press: some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .global)
            .updating($touching) { _, state, _ in state = true }
            .onChanged { value in
                if !pressed {
                    pressed = true
                    // Runs at once up to its first wait, so the model knows a
                    // start is in flight before the next change or the lift
                    // (pre-flight F5).
                    Task.immediate { await recorder.pressBegan() }
                }
                recorder.dragChanged(value.translation)
            }
            .onEnded { _ in
                guard pressed else { return }
                pressed = false
                recorder.pressEnded()
            }
    }

    private func toggle() {
        Task { await recorder.toggle() }
    }
}

/// The right circle while locked or in review: sends the voice.
struct VoiceSendButton: View {
    let recorder: VoiceRecorderModel
    @Environment(VoicePlayer.self) private var player: VoicePlayer?

    var body: some View {
        Button {
            if case .review(let draft) = recorder.phase { player?.stopDraft(draft) }
            recorder.sendNow()
        } label: {
            Image(systemName: "arrow.up").font(.bSymbol(17, weight: .semibold, maximum: 26))
                .foregroundStyle(Color.onMedia)
                .frame(width: 44, height: 44)
                .background(Color.accentFill, in: .circle)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text("Send"))
        .accessibilityIdentifier("voice.send")
    }
}

// MARK: The rows

/// The row in the field's place for the recorder's phase.
struct VoiceComposerRow: View {
    let recorder: VoiceRecorderModel
    let focus: AccessibilityFocusState<VoiceComposerFocus?>.Binding

    var body: some View {
        switch recorder.phase {
        case .holding: VoiceRecordingRow(recorder: recorder)
        case .locked: VoiceLockedRow(recorder: recorder)
        case .review(let draft): VoiceReviewRow(recorder: recorder, draft: draft, focus: focus)
        case .idle, .denied: EmptyView()
        }
    }
}

/// Holding: `● 0:12   ‹ Slide to cancel`, the words following the finger.
struct VoiceRecordingRow: View {
    let recorder: VoiceRecorderModel
    @Environment(\.locale) private var locale

    var body: some View {
        HStack(spacing: 8) {
            RecordingDot()
            VoiceClock(ms: recorder.elapsedMs)
            Spacer(minLength: 8)
            // Direct manipulation: moved with the finger, never animated.
            Text("‹ Slide to cancel")
                .font(BarkingFont.sans(.footnote, size: 13))
                .foregroundStyle(Color.fgMuted)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
                .offset(x: recorder.cancelOffset)
                .transaction { $0.animation = nil }
        }
        .padding(.horizontal, 16)
        .frame(maxWidth: .infinity, minHeight: 44)
        .background(Color.surfaceAlt, in: .capsule)
        .clipShape(.capsule)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text("Recording"))
        .accessibilityValue(Text(verbatim: DurationText.spoken(ms: recorder.elapsedMs, locale: locale)))
    }
}

/// Locked: `[trash]  ● 0:12 ▁▃▅  [stop]`, the send in the right circle.
struct VoiceLockedRow: View {
    let recorder: VoiceRecorderModel
    @Environment(\.locale) private var locale

    var body: some View {
        HStack(spacing: 4) {
            VoiceRowButton(symbol: "trash", label: Text("Delete"), color: .fgMuted, id: "voice.delete") {
                recorder.deleteDraft()
            }
            HStack(spacing: 8) {
                RecordingDot()
                VoiceClock(ms: recorder.elapsedMs)
                Spacer(minLength: 0)
                // The last 48 meter values, right-aligned.
                WaveformView(values: recorder.levels, progress: 0, style: .neutral)
            }
            .padding(.horizontal, 12)
            .frame(maxWidth: .infinity, minHeight: 44)
            .background(Color.surfaceAlt, in: .capsule)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text("Recording"))
            .accessibilityValue(Text(verbatim: DurationText.spoken(ms: recorder.elapsedMs, locale: locale)))
            // Quiet, as the trash: only the send is filled (H-V12).
            VoiceRowButton(symbol: "stop.fill", label: Text("Stop recording"), color: .fgMuted, id: "voice.stop") {
                recorder.stopToReview()
            }
        }
    }
}

/// After stop: `[trash]  [▶] waveform 0:12`, the send in the right circle.
/// The draft plays through the app's `VoicePlayer`, never marked nor
/// chained (`key == nil`). From AX3 the duration goes under the waveform.
struct VoiceReviewRow: View {
    let recorder: VoiceRecorderModel
    let draft: VoiceDraft
    let focus: AccessibilityFocusState<VoiceComposerFocus?>.Binding
    @Environment(VoicePlayer.self) private var player: VoicePlayer?
    @Environment(\.dynamicTypeSize) private var dynamicType
    @Environment(\.locale) private var locale
    /// The draft's waveform, read from its file; flat until then.
    @State private var values: [UInt8] = []

    private var track: VoiceTrack {
        VoiceTrack(key: nil, contact: nil, url: draft.file, durationMs: draft.durationMs, incoming: false)
    }

    private var isCurrent: Bool {
        guard let current = player?.current else { return false }
        return current.key == nil && current.url == draft.file
    }

    private var isPlaying: Bool { isCurrent && player?.playing == true }

    private var progress: Double {
        guard isCurrent, let player, draft.durationMs > 0 else { return 0 }
        return min(1, Double(player.positionMs) / Double(draft.durationMs))
    }

    private var duration: String {
        guard isCurrent, let player else { return DurationText.clock(ms: draft.durationMs) }
        return VoiceText.remaining(durationMs: draft.durationMs, positionMs: player.positionMs)
    }

    var body: some View {
        HStack(spacing: 4) {
            VoiceRowButton(symbol: "trash", label: Text("Delete"), color: .fgMuted, id: "voice.delete") {
                player?.stopDraft(draft)
                recorder.deleteDraft()
            }
            HStack(spacing: 4) {
                VoiceRowButton(symbol: isPlaying ? "pause.fill" : "play.fill",
                               label: isPlaying ? Text("Pause") : Text("Listen again"),
                               color: .accent, id: "voice.listen") {
                    guard let player else { return }
                    let shown = track
                    // Async: the player waits for the session (F5).
                    Task { await player.toggle(shown) }
                }
                .disabled(player == nil)
                .accessibilityValue(Text(verbatim: DurationText.spoken(ms: draft.durationMs, locale: locale)))
                .accessibilityFocused(focus, equals: .listen)
                waveformAndDuration
            }
            .padding(.trailing, 12)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .background(Color.surfaceAlt, in: RoundedRectangle(cornerRadius: 22))
        }
        .task(id: draft.id) {
            values = (try? await VoiceWaveform.compute(draft.file)) ?? []
        }
    }

    @ViewBuilder private var waveformAndDuration: some View {
        // Next to ▶, as in a bubble (H-V11).
        let waveform = WaveformView(values: values.isEmpty ? Self.flat : values, progress: progress,
                                    style: .neutral, leading: true)
        let clock = Text(verbatim: duration).font(.bMeta).monospacedDigit().foregroundStyle(Color.fgMuted)
            .lineLimit(1)
            .accessibilityHidden(true)
        if dynamicType >= .accessibility3 {
            VStack(alignment: .leading, spacing: 2) {
                waveform
                clock
            }
            .padding(.vertical, 6)
        } else {
            HStack(spacing: 8) {
                waveform
                clock.layoutPriority(1)
            }
        }
    }

    private static let flat = [UInt8](repeating: 0, count: WaveformView.count)
}

/// A 44 × 44 pt symbol button of the rows.
private struct VoiceRowButton: View {
    let symbol: String
    let label: Text
    let color: Color
    let id: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol).font(.bSymbol(17, weight: .semibold, maximum: 26))
                .foregroundStyle(color)
                .frame(width: 44, height: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityIdentifier(id)
    }
}

/// The recording's length, in Fira.
private struct VoiceClock: View {
    let ms: UInt32

    var body: some View {
        Text(verbatim: DurationText.clock(ms: ms))
            .font(.bMeta).monospacedDigit()
            .foregroundStyle(Color.fg)
            .lineLimit(1)
            .fixedSize()
    }
}

/// The red dot of a live recording: the one pulse of the app (spec H),
/// opacity 1 ↔ 0.4 over 1 s; steady under Reduce Motion.
struct RecordingDot: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var dim = false
    /// 8 pt at the default size, growing with the clock beside it.
    @ScaledMetric(relativeTo: .caption) private var size: CGFloat = 8

    var body: some View {
        Circle().fill(Color.danger)
            .frame(width: size, height: size)
            .opacity(dim ? 0.4 : 1)
            .onAppear { pulse(!reduceMotion) }
            .onChange(of: reduceMotion) { _, reduced in pulse(!reduced) }
            .accessibilityHidden(true)
    }

    private func pulse(_ on: Bool) {
        guard on, !UITestFlags.noAnimations else {
            var steady = Transaction()
            steady.disablesAnimations = true
            withTransaction(steady) { dim = false }
            return
        }
        withAnimation(.easeInOut(duration: 1).repeatForever(autoreverses: true)) { dim = true }
    }
}

// MARK: Above the microphone

/// "Hold to record" after a short press, above the microphone for 2 s.
/// Announced to VoiceOver by the composer; on screen it stays a plain
/// text (UI tests read it). It never shows on the VoiceOver path, where
/// the microphone takes two taps.
struct VoiceHint: View {
    var body: some View {
        Text("Hold to record")
            .font(BarkingFont.sans(.footnote, size: 13))
            .foregroundStyle(Color.fg)
            .padding(.horizontal, 12).padding(.vertical, 8)
            .background(Color.surfaceAlt, in: RoundedRectangle(cornerRadius: Radius.chip))
            .overlay { RoundedRectangle(cornerRadius: Radius.chip).strokeBorder(Color.border, lineWidth: 1) }
            .accessibilityIdentifier("voice.hint")
    }
}

/// The lock over a chevron, above the microphone while holding: slide up
/// to lock. Never shown on the VoiceOver path.
struct VoiceLockAffordance: View {
    var body: some View {
        VStack(spacing: 2) {
            Image(systemName: "lock")
            Image(systemName: "chevron.up")
        }
        .font(.bSymbol(13, weight: .semibold, maximum: 20))
        .foregroundStyle(Color.fgMuted)
        .padding(.vertical, 8)
        .frame(width: 32)
        .background(Color.surfaceCard, in: .capsule)
        .overlay { Capsule().strokeBorder(Color.border, lineWidth: 1) }
        .accessibilityHidden(true)
    }
}
