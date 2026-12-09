import BarkingKit
import SwiftUI

/// What a voice bubble shows (plan Decisions "voice bubble"): the transfer
/// phases win, and a voice plays only once it is `Ready` (or `Sent`, mine)
/// with its file here (pre-flight F17).
enum VoiceBubbleContent: Equatable {
    /// The play button. `durationMs` is the reference's; `unplayed`, the dot.
    case play(durationMs: UInt32?, unplayed: Bool)
    /// Uploading, downloading or to download.
    case transfer(AlbumPhase)
    case failed
    case expired(asksLeft: UInt8)
    case unavailable
    /// Mine, before the core has it.
    case preparing
}

/// A message whose only attachment, or only local item, is a voice (spec
/// partie H "Vocal"): `[44 pt control] [waveform over (duration · dot ·
/// speed)]` in the usual bubble, the caption under it. Below AX1 its
/// height is fixed per text size, so nothing moves between phases: a play
/// failure takes the meta line's slot (C#2). From AX1 the meta line wraps
/// (C#7): a transfer line or an error may grow this one bubble (controller
/// ruling (c)); playing never does. A voice inside a mixed
/// album keeps D's tile in `AlbumBubble`.
/// VoiceOver reads it as one element from the conversation's row: this
/// view gives the label (`VoiceBubble.spoken`), the row its value, hint,
/// actions and the ±5 s adjustment.
struct VoiceBubble: View {
    let info: AttachmentInfo?
    let local: LocalItem?
    let messageId: Int64
    /// The conversation's contact, for chaining its next unplayed voice.
    let contact: String
    let outgoing: Bool
    let phase: AlbumPhase
    let caption: String
    var quote: QuoteLine?
    var highlighted = false
    /// What the last "Ask again" got.
    var askOutcome: AskOutcome?
    var onQuote: () -> Void = {}
    let onAction: (AlbumAction) -> Void

    @Environment(VoicePlayer.self) private var player: VoicePlayer?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.locale) private var locale
    /// The meta line's height at this text size below AX1: the same in
    /// every phase.
    @ScaledMetric(relativeTo: .caption) private var metaHeight: CGFloat = 18
    @State private var waveWidth: CGFloat = 0
    /// Where the finger is while it scrubs the current voice (0…1); the
    /// voice moves there when it lifts.
    @GestureState private var scrub: Double?
    /// Where the drag classified as a scrub started: it commits on its end
    /// even if it drifted vertical (T11). A cancelled drag's start never
    /// matches the next drag's.
    @State private var scrubStart: CGPoint?

    /// The control, 8 pt, then the waveform at its widest.
    static let maxContentWidth: CGFloat = 44 + 8 + WaveformView.maxWidth

    /// The meta line's widest: beside the control below AX1, under it (the
    /// bubble's whole width) from AX1.
    static func metaWidth(wraps: Bool) -> CGFloat {
        wraps ? maxContentWidth : maxContentWidth - 44 - 8
    }

    var body: some View {
        let shape = Bubble.shape(outgoing: outgoing)
        VStack(alignment: .leading, spacing: 8) {
            if let quote {
                if quote.available {
                    QuoteView(line: quote, outgoing: outgoing).onTapGesture(perform: onQuote)
                } else {
                    QuoteView(line: quote, outgoing: outgoing)
                }
            }
            row
            if !caption.isEmpty {
                // `body-large`, the chat text's role; the row's value says it.
                Text(caption).font(.bBodyLarge)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityHidden(true)
            }
        }
        .frame(maxWidth: Self.maxContentWidth, alignment: .leading)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .foregroundStyle(outgoing ? Color.onMedia : Color.fg)
        .background(outgoing ? Color.accentFill : Color.surfaceCard, in: shape)
        .overlay(shape.stroke(outgoing ? Color.clear : Color.border, lineWidth: 1))
        .overlay {
            shape.stroke(outgoing ? Color.fg : Color.accent, lineWidth: 3).opacity(highlighted ? 1 : 0)
                .animation(highlighted ? nil : Motion.gated(Motion.highlight, reduceMotion: reduceMotion),
                           value: highlighted)
                .allowsHitTesting(false)
        }
        .contentShape(.contextMenuPreview, shape)
    }

    // MARK: The row

    private var key: VoiceKey? { Self.key(info, messageId: messageId) }

    private var content: VoiceBubbleContent {
        Self.content(info: info, local: local, phase: phase, player: player, key: key, outgoing: outgoing)
    }

    private var current: Bool { Self.isCurrent(player: player, key: key) }
    private var playing: Bool { current && player?.playing == true }
    private var failed: Bool { Self.playFailed(player: player, key: key) }
    /// From `accessibility1`, the meta line wraps (C#7), as a file's does.
    private var wraps: Bool { dynamicTypeSize >= .accessibility1 }

    /// The file's duration once the player loaded it, else the reference's.
    private var durationMs: UInt32? {
        Self.shown(durationMs: info?.durationMs ?? local?.durationMs,
                   fileMs: current ? player?.loadedMs : nil)
    }

    private var row: some View {
        let content = content
        let strings = Bundle.strings(for: locale)
        let spoken = Self.spoken(content: content, durationMs: durationMs, current: current, playing: playing,
                                 positionMs: 0, rate: player?.rate ?? .normal, askOutcome: askOutcome,
                                 bundle: strings, locale: locale)
        // Two rows in every phase (`rows`): the waveform and the meta slot,
        // which says a play failure in place of the meta. Below AX1 the
        // slot is one line of fixed height beside the control, the error
        // included. From AX1 it goes under the control, the bubble's whole
        // width (`metaWidth`), so a word like « télécharger » fits whole,
        // and takes the lines it needs: a transfer line or a failure may
        // grow this one bubble (controller ruling (c)).
        return VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 8) {
                ZStack {
                    control(content)
                        .id(Self.identifier(content))
                        .transition(.opacity)
                }
                .frame(width: 44, height: 44)
                .barkingAnimation(Motion.feedback, value: Self.identifier(content))
                // One element: the row's actions stand for these controls.
                .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    waveform(content)
                    if !wraps { metaSlot(content, strings: strings) }
                }
                .accessibilityHidden(true)
            }
            if wraps {
                metaSlot(content, strings: strings).accessibilityHidden(true)
            }
        }
        .opacity(content == .unavailable ? 0.5 : 1)
        .contentShape(.rect)
        .onTapGesture { tapped(content) }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: spoken.label))
    }

    /// The meta line, or the play failure in its place, in `MetaLine`.
    private func metaSlot(_ content: VoiceBubbleContent, strings: Bundle) -> some View {
        Group {
            if Self.rows(content, failed: failed).contains(.meta(.error)) {
                Text(verbatim: Self.errorText(bundle: strings, locale: locale)).font(.attachmentWords)
                    .foregroundStyle(outgoing ? Color.onMedia : Color.warnFg)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                meta(content, strings: strings)
            }
        }
        .modifier(MetaLine(wraps: wraps, height: metaHeight))
    }

    /// A tap on the bubble: its transfer's action, or, after a play failure,
    /// another try.
    private func tapped(_ content: VoiceBubbleContent) {
        if case .play = content {
            if failed { toggle() }
        } else if let action = Self.tapAction(content, askOutcome: askOutcome) {
            onAction(action)
        }
    }

    private func toggle() {
        guard let player, let info, let track = Self.track(info: info, messageId: messageId, contact: contact,
                                                           outgoing: outgoing)
        else { return }
        // Async: the player waits for the session (pre-flight F5).
        Task { await player.toggle(track) }
    }

    // MARK: The control slot

    @ViewBuilder private func control(_ content: VoiceBubbleContent) -> some View {
        switch content {
        case .play:
            circleButton(playing ? "pause.fill" : "play.fill", label: playing ? "Pause" : "Play") { toggle() }
                .disabled(player == nil)
        case .transfer(.uploading(let done, let total)), .transfer(.downloading(let done, let total)):
            // Sized to the 44 pt slot (an album's ring is 48 on its photo);
            // neutral, on the bubble's own fill (H-V6).
            Ring(fraction: total > 0 ? min(1, Double(done) / Double(total)) : 0, diameter: 44,
                 style: .neutral(outgoing: outgoing)) {
                Button { onAction(.cancel) } label: {
                    Image(systemName: "xmark").font(.bSymbol(17, weight: .semibold, maximum: 26))
                        .frame(width: 44, height: 44)
                        .contentShape(.circle)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("Cancel"))
            }
        case .transfer:
            circleButton("arrow.down", label: "Download") { onAction(.download) }
        case .preparing:
            PreparingRing(diameter: 44, style: .neutral(outgoing: outgoing))
        case .failed:
            Button { onAction(.retry) } label: {
                Image(systemName: "arrow.clockwise").font(.bSymbol(17, weight: .semibold, maximum: 26))
                    .foregroundStyle(Color.warnFg)
                    .frame(width: 44, height: 44)
                    .background(Color.warnBg, in: .circle)
                    .overlay(Circle().stroke(Color.warnBorder, lineWidth: 1))
                    .contentShape(.circle)
            }
            .buttonStyle(.plain)
        case .expired, .unavailable:
            // Nothing to play: the glyph stays, dimmed, where it always is.
            glyph("play.fill").opacity(0.4)
        }
    }

    /// `play.fill` and its kin: `onMedia` on `accentFill` in an incoming
    /// bubble, `accentFill` on `onMedia` in an outgoing one.
    private func glyph(_ symbol: String) -> some View {
        Image(systemName: symbol).font(.bSymbol(17, weight: .semibold, maximum: 26))
            .foregroundStyle(outgoing ? Color.accentFill : Color.onMedia)
            .frame(width: 44, height: 44)
            .background(outgoing ? Color.onMedia : Color.accentFill, in: .circle)
    }

    private func circleButton(_ symbol: String, label: LocalizedStringKey,
                              action: @escaping () -> Void) -> some View {
        Button(action: action) {
            glyph(symbol).contentShape(.circle)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(label))
    }

    // MARK: The waveform and its line

    private func waveform(_ content: VoiceBubbleContent) -> some View {
        let progress: Double = scrub ?? {
            guard current, let player, player.loadedMs > 0 else { return 0 }
            return min(1, Double(player.positionMs) / Double(player.loadedMs))
        }()
        let mask: GestureMask = current ? .all : .subviews
        return WaveformView(values: Self.values(info, local), progress: progress,
                            style: .bubble(outgoing: outgoing))
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { waveWidth = $0 }
            .contentShape(.rect)
            // On the current voice, a tap moves it there…
            .gesture(SpatialTapGesture().onEnded { tap in seek(to: Self.seekFraction(x: tap.location.x,
                                                                                       width: waveWidth)) },
                     including: mask)
            // …and a sideways drag scrubs, the bars following the finger. A
            // mostly vertical drag is left to the scroll.
            .simultaneousGesture(DragGesture(minimumDistance: 8)
                .updating($scrub) { drag, state, _ in
                    guard state != nil || Self.scrubs(drag.translation) else { return }
                    state = Self.seekFraction(x: drag.location.x, width: waveWidth)
                }
                .onChanged { drag in
                    if scrubStart != drag.startLocation, Self.scrubs(drag.translation) {
                        scrubStart = drag.startLocation
                    }
                }
                .onEnded { drag in
                    let commits = Self.commits(drag.translation, start: drag.startLocation, scrubStart: scrubStart)
                    scrubStart = nil
                    guard commits else { return }
                    seek(to: Self.seekFraction(x: drag.location.x, width: waveWidth))
                }, including: mask)
    }

    private func seek(to fraction: Double) {
        guard let player, current else { return }
        player.seek(toMs: Self.seekMs(fraction: fraction, durationMs: player.loadedMs))
    }

    @ViewBuilder private func meta(_ content: VoiceBubbleContent, strings: Bundle) -> some View {
        let muted = outgoing ? Color.onMedia : Color.fgMuted
        // From `accessibility1` an expired voice's two pieces stack: side
        // by side, "Expired" and "Ask again" were cut (C#7). The play line
        // (clock, dot, speed) stays one row, so playing moves nothing.
        let line = Self.stacks(content, wraps: wraps) ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
                                                      : AnyLayout(HStackLayout(spacing: 6))
        line {
            switch content {
            case .play(_, let unplayed):
                Text(verbatim: clock).font(.bMeta).monospacedDigit()
                if unplayed {
                    Circle().fill(outgoing ? Color.onMedia : Color.accent).frame(width: 6, height: 6)
                }
                Spacer(minLength: 0)
                if current, let player { speedButton(player, color: muted) }
            case .transfer(.uploading(let done, let total)), .transfer(.downloading(let done, let total)):
                // The duration first, so two voices going up differ (H-V14).
                Text(verbatim: Self.transferMeta(durationMs: durationMs, done: done, total: total, bundle: strings,
                                                 locale: locale))
                    .font(.bMeta).monospacedDigit()
            case .transfer(let transfer):
                AlbumOverlay.tapToDownload(transfer, bundle: strings, locale: locale)
            case .preparing:
                Text("Preparing").font(.attachmentWords)
            case .failed:
                Text("Retry").font(.attachmentWords).foregroundStyle(outgoing ? Color.onMedia : Color.warnFg)
            case .expired(let asksLeft):
                Text("Expired").font(.attachmentWords)
                if AlbumBubble.canAsk(asksLeft: asksLeft, outcome: askOutcome) {
                    Button { onAction(.askAgain) } label: {
                        Text("Ask again").font(BarkingFont.sans(.footnote, size: 13, weight: .semibold))
                            .foregroundStyle(outgoing ? Color.onMedia : Color.accent)
                            .frame(minHeight: 44)
                            .contentShape(.rect)
                    }
                    .buttonStyle(.plain)
                    // A 44 pt target that does not make the line taller.
                    .padding(.vertical, -13)
                } else {
                    Text(AlbumOverlay.asked(askOutcome, asksLeft: asksLeft)).font(.attachmentWords)
                }
            case .unavailable:
                Text("No longer available").font(.attachmentWords)
            }
        }
        .foregroundStyle(muted)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// The time left while it is the current voice, the total otherwise
    /// (none when neither the reference nor the file says it).
    private var clock: String {
        if current, let player, player.loadedMs > 0 {
            return VoiceText.remaining(durationMs: player.loadedMs, positionMs: player.positionMs)
        }
        return durationMs.map { DurationText.clock(ms: $0) } ?? ""
    }

    /// "1×", "1,5×", "2×": a 44 pt target on the current voice only.
    private func speedButton(_ player: VoicePlayer, color: Color) -> some View {
        Button { player.cycleRate() } label: {
            Text(verbatim: player.rate.label(locale: locale)).font(.bMeta).monospacedDigit()
                .padding(.horizontal, 6)
                .overlay(Capsule().stroke(color, lineWidth: 1))
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(.rect)
        }
        .buttonStyle(.plain)
        // A 44 pt target that does not make the line taller.
        .padding(.vertical, -13)
    }
}

// MARK: The model (pure; tests read it)

extension VoiceBubble {
    /// The message's lone voice: its local item while it is prepared, else
    /// its one attachment. Nil when it is not a voice alone.
    static func lone(attachments: [AttachmentInfo], preparing: [LocalItem]?)
        -> (info: AttachmentInfo?, local: LocalItem?)? {
        if let preparing {
            guard preparing.count == 1, let only = preparing.first, only.kind == .voice else { return nil }
            return (nil, only)
        }
        guard attachments.count == 1, let only = attachments.first, only.kind == .voice else { return nil }
        return (only, nil)
    }

    /// The voice's place for the player; nil before the core has it.
    static func key(_ info: AttachmentInfo?, messageId: Int64) -> VoiceKey? {
        info.map { VoiceKey(messageId: messageId, index: $0.index) }
    }

    /// Transfer phases win; `.play` iff the album is ready (Ready, or Sent
    /// for mine) and its file is here (F17: my uploading voice has its file
    /// but shows the ring). The dot iff the player still has it unplayed
    /// and it is not mine.
    static func content(info: AttachmentInfo?, local: LocalItem?, phase: AlbumPhase, player: VoicePlayer?,
                        key: VoiceKey?, outgoing: Bool) -> VoiceBubbleContent {
        if local != nil { return .preparing }
        switch phase {
        case .preparing: return .preparing
        case .uploading, .downloading, .toDownload: return .transfer(phase)
        case .failed: return .failed
        case .expired(let asksLeft): return .expired(asksLeft: asksLeft)
        case .unavailable: return .unavailable
        case .ready:
            guard let info, info.path != nil else { return .unavailable }
            let unplayed: Bool = if let player, let key { player.isUnplayed(info, key: key) } else { info.unplayed }
            return .play(durationMs: info.durationMs, unplayed: unplayed && !outgoing)
        }
    }

    /// The 64 bars: the reference's, or the local item's; flat when missing
    /// or not 32 bytes (`VoiceWaveform.unpack`).
    static func values(_ info: AttachmentInfo?, _ local: LocalItem?) -> [UInt8] {
        VoiceWaveform.unpack(info?.waveform ?? local?.waveform)
    }

    /// The file's duration once the player loaded it, else the reference's.
    static func shown(durationMs: UInt32?, fileMs: UInt32?) -> UInt32? {
        if let fileMs, fileMs > 0 { return fileMs }
        return durationMs
    }

    /// What the player plays: `info.path` only, never a path made from
    /// its MIME. Nil without a file.
    static func track(info: AttachmentInfo, messageId: Int64, contact: String, outgoing: Bool) -> VoiceTrack? {
        guard let path = info.path else { return nil }
        return VoiceTrack(key: VoiceKey(messageId: messageId, index: info.index), contact: contact,
                          url: URL(fileURLWithPath: path), durationMs: info.durationMs, incoming: !outgoing)
    }

    @MainActor static func isCurrent(player: VoicePlayer?, key: VoiceKey?) -> Bool {
        guard let key, let current = player?.current else { return false }
        return current.key == key
    }

    /// The player could not play this voice: `errorText` (« Lecture
    /// impossible ») in the meta slot until a tap tries again; VoiceOver
    /// says the long form, « Impossible de lire ce message vocal ».
    @MainActor static func playFailed(player: VoicePlayer?, key: VoiceKey?) -> Bool {
        guard let key, let failed = player?.failed else { return false }
        return failed == key
    }

    /// A row of the column beside the control.
    enum Row: Equatable {
        case waveform
        case meta(MetaSlot)
    }

    /// The column beside the control: the waveform and the meta slot in
    /// every phase. A play failure (only a playable voice has one) takes
    /// the meta slot; no row is added, so below AX1 the bubble keeps its
    /// height (C#2).
    static func rows(_ content: VoiceBubbleContent, failed: Bool) -> [Row] {
        let error = if case .play = content { failed } else { false }
        return [.waveform, .meta(error ? .error : .state)]
    }

    /// The meta's pieces stack (from `accessibility1`) only for an expired
    /// voice, "Expired" over "Ask again". Every other state keeps one row:
    /// the play line's dot and speed never add one (review Important 1).
    static func stacks(_ content: VoiceBubbleContent, wraps: Bool) -> Bool {
        guard wraps, case .expired = content else { return false }
        return true
    }

    /// "Couldn’t play" (« Lecture impossible »), in the meta slot: the
    /// long form did not fit one line at xxxLarge in French (controller
    /// ruling, round 2). VoiceOver keeps the long form, in the row's value.
    static func errorText(bundle: Bundle, locale: Locale) -> String {
        String(localized: "Couldn’t play", bundle: bundle, locale: locale)
    }

    /// The meta while it goes up or down: "0:42 · 12 / 48 KB", the
    /// duration first (H-V14); the progress alone without a duration.
    static func transferMeta(durationMs: UInt32?, done: UInt64, total: UInt64, bundle: Bundle,
                             locale: Locale) -> String {
        let progress = ByteText.progress(done: done, total: total, bundle: bundle, locale: locale)
        guard let durationMs else { return progress }
        return "\(DurationText.clock(ms: durationMs)) · \(progress)"
    }

    /// Where a finger at `x` on a waveform `width` wide is, 0…1.
    static func seekFraction(x: CGFloat, width: CGFloat) -> Double {
        guard width > 0 else { return 0 }
        return min(max(Double(x / width), 0), 1)
    }

    /// The position at `fraction` of a voice of `durationMs`.
    static func seekMs(fraction: Double, durationMs: UInt32) -> UInt32 {
        UInt32((min(max(fraction, 0), 1) * Double(durationMs)).rounded())
    }

    /// A drag scrubs when it goes more sideways than up or down; otherwise
    /// it is the list's scroll.
    static func scrubs(_ translation: CGSize) -> Bool {
        abs(translation.width) > abs(translation.height)
    }

    /// A drag ends in a seek when it was classified as a scrub on the way
    /// (`scrubStart` is its start), wherever it ended, or when it ends
    /// sideways (T11).
    static func commits(_ translation: CGSize, start: CGPoint, scrubStart: CGPoint?) -> Bool {
        scrubStart == start || scrubs(translation)
    }

    /// VoiceOver's adjustment: `by` ms from `positionMs`, within the voice.
    static func adjusted(positionMs: UInt32, by delta: Int64, durationMs: UInt32) -> UInt32 {
        UInt32(min(max(Int64(positionMs) + delta, 0), Int64(durationMs)))
    }

    /// The bubble's own tap: download, retry or ask again; never a cancel
    /// (that one has its own button).
    static func tapAction(_ content: VoiceBubbleContent, askOutcome: AskOutcome?) -> AlbumAction? {
        switch content {
        case .transfer(let phase): AlbumBubble.tapAction(phase, askOutcome: askOutcome)
        case .failed: .retry
        case .expired(let asksLeft): AlbumBubble.tapAction(.expired(asksLeft: asksLeft), askOutcome: askOutcome)
        case .play, .unavailable, .preparing: nil
        }
    }

    /// What VoiceOver offers on the bubble.
    enum Action: Equatable {
        /// Play or pause.
        case toggle
        /// The next speed.
        case speed
        case album(AlbumAction)
    }

    /// The named actions: play or pause, and the speed on the current
    /// voice; else the album's transfer actions (cancel a named action
    /// only, C-T10).
    static func actions(_ content: VoiceBubbleContent, current: Bool, askOutcome: AskOutcome?) -> [Action] {
        switch content {
        case .play: current ? [.toggle, .speed] : [.toggle]
        case .transfer(let phase): AlbumBubble.actions(phase, askOutcome: askOutcome).map { .album($0) }
        case .failed: [.album(.retry)]
        case .expired(let asksLeft):
            AlbumBubble.actions(.expired(asksLeft: asksLeft), askOutcome: askOutcome).map { .album($0) }
        case .unavailable, .preparing: []
        }
    }

    /// VoiceOver's double-tap: play or pause, else the bubble's tap. Never
    /// a cancel.
    static func defaultAction(_ content: VoiceBubbleContent, askOutcome: AskOutcome?) -> Action? {
        if case .play = content { return .toggle }
        return tapAction(content, askOutcome: askOutcome).map { .album($0) }
    }

    /// The double-tap's hint; nil when it does nothing.
    static func hint(_ content: VoiceBubbleContent, askOutcome: AskOutcome?) -> LocalizedStringKey? {
        switch defaultAction(content, askOutcome: askOutcome) {
        case .toggle?: "Double-tap to listen"
        case .album(.download)?: AlbumBubble.DoubleTap.download.hint
        case .album(.retry)?: AlbumBubble.DoubleTap.retry.hint
        case .album(.askAgain)?: AlbumBubble.DoubleTap.askAgain.hint
        case .album(.cancel)?, .speed?, nil: nil
        }
    }

    /// An action's name, as VoiceOver says it.
    static func name(_ action: Action, playing: Bool, rate: VoiceRate, bundle: Bundle, locale: Locale) -> String {
        switch action {
        case .toggle: playing ? String(localized: "Pause", bundle: bundle, locale: locale)
            : String(localized: "Play", bundle: bundle, locale: locale)
        case .speed: String(localized: "Speed \(rate.label(locale: locale))", bundle: bundle, locale: locale)
        case .album(.download): String(localized: "Download", bundle: bundle, locale: locale)
        case .album(.cancel): String(localized: "Cancel", bundle: bundle, locale: locale)
        case .album(.retry): String(localized: "Retry", bundle: bundle, locale: locale)
        case .album(.askAgain): String(localized: "Ask again", bundle: bundle, locale: locale)
        }
    }

    /// What VoiceOver says of the bubble (pre-flight F18; precedent
    /// `AlbumPhase.spoken`). Label: "Message vocal, 42 secondes, non
    /// écouté", the duration in words (F22). Value: the transfer state, or
    /// "en lecture" / "en pause, 12 secondes" on the current voice. Actions:
    /// their names, in the order the row offers them.
    static func spoken(content: VoiceBubbleContent, durationMs: UInt32?, current: Bool, playing: Bool,
                       positionMs: UInt32, rate: VoiceRate, askOutcome: AskOutcome? = nil,
                       bundle: Bundle, locale: Locale) -> (label: String, value: String, actions: [String]) {
        let unplayed = if case .play(_, true) = content { true } else { false }
        let label = VoiceText.spokenLabel(durationMs: durationMs, unplayed: unplayed, bundle: bundle, locale: locale)
        let value: String = switch content {
        case .play: current ? VoiceText.spokenPlayback(playing: playing, positionMs: positionMs, bundle: bundle,
                                                       locale: locale) : ""
        case .transfer(let phase): state(phase, bundle: bundle, locale: locale)
        case .failed: state(.failed, bundle: bundle, locale: locale)
        case .expired(let asksLeft): state(.expired(asksLeft: asksLeft), bundle: bundle, locale: locale)
        case .unavailable: state(.unavailable, bundle: bundle, locale: locale)
        case .preparing: state(.preparing(progress: nil), bundle: bundle, locale: locale)
        }
        let names = actions(content, current: current, askOutcome: askOutcome).map {
            name($0, playing: playing, rate: rate, bundle: bundle, locale: locale)
        }
        return (label, value, names)
    }

    private static func state(_ phase: AlbumPhase, bundle: Bundle, locale: Locale) -> String {
        AlbumPhase.state(phase, count: 1, mixed: false, outgoing: false, bundle: bundle, locale: locale)
    }

    /// The bubble's state for UI tests (`voiceBubble.<name>`).
    static func identifier(_ content: VoiceBubbleContent) -> String {
        let name = switch content {
        case .play: "play"
        case .transfer(.uploading): "uploading"
        case .transfer(.downloading): "downloading"
        case .transfer: "toDownload"
        case .failed: "failed"
        case .expired: "expired"
        case .unavailable: "unavailable"
        case .preparing: "preparing"
        }
        return "voiceBubble.\(name)"
    }
}

#if DEBUG
/// Voices for the previews: no core, no file.
enum VoicePreviewItems {
    static let waveform = VoiceWaveform.pack([2, 4, 7, 10, 12, 9, 6, 8, 11, 14, 15, 12, 9, 7, 5, 4, 6, 9, 12, 13,
                                              10, 8, 6, 4, 3, 5, 8, 11, 13, 15, 14, 11, 8, 6, 4, 3, 2, 4, 6, 9,
                                              11, 12, 10, 8, 6, 5, 7, 9, 12, 14, 13, 10, 7, 5, 3, 2, 3, 5, 7, 6,
                                              4, 3, 2, 1])

    static func info(_ phase: AttachmentPhase, unplayed: Bool = false, size: UInt64 = 168_000,
                     done: UInt64 = 0) -> AttachmentInfo {
        let hasFile = phase == .ready || phase == .sent || phase == .uploading
        return AttachmentInfo(index: 0, kind: .voice, rawKind: 3, phase: phase, size: size, doneBytes: done,
                              mime: "audio/mp4", width: 0, height: 0, durationMs: 42_000, waveform: waveform,
                              fileName: nil, blurhash: nil, path: hasFile ? "/tmp/preview-voice.m4a" : nil,
                              holders: 3, expiresAt: 0, erasedAt: nil, originalBytes: nil, stripped: 0, auto: true,
                              asksLeft: 3, unplayed: unplayed)
    }
}

private struct VoicePreviewRow: View {
    let info: AttachmentInfo?
    var local: LocalItem?
    var outgoing = false
    var caption = ""

    var body: some View {
        VoiceBubble(info: info, local: local, messageId: 1, contact: "preview", outgoing: outgoing,
                    phase: local != nil ? .preparing(progress: nil) : .of(info.map { [$0] } ?? [], preparing: false),
                    caption: caption, onAction: { _ in })
            .bubbleRow(outgoing: outgoing)
    }
}

#Preview("Voice, incoming") {
    PreviewMatrix {
        VoicePreviewRow(info: VoicePreviewItems.info(.ready, unplayed: true))
        VoicePreviewRow(info: VoicePreviewItems.info(.ready), caption: "Écoute ça")
        VoicePreviewRow(info: VoicePreviewItems.info(.toDownload))
        VoicePreviewRow(info: VoicePreviewItems.info(.downloading, done: 60_000))
        VoicePreviewRow(info: VoicePreviewItems.info(.failed))
        VoicePreviewRow(info: VoicePreviewItems.info(.expired))
        VoicePreviewRow(info: VoicePreviewItems.info(.unavailable))
    }
}

#Preview("Voice, outgoing") {
    PreviewMatrix {
        VoicePreviewRow(info: nil, local: LocalItem(id: UUID(), kind: .voice, width: 0, height: 0, blurhash: nil,
                                                    durationMs: 42_000, progress: nil,
                                                    waveform: VoicePreviewItems.waveform), outgoing: true)
        VoicePreviewRow(info: VoicePreviewItems.info(.uploading, done: 40_000), outgoing: true)
        VoicePreviewRow(info: VoicePreviewItems.info(.sent), outgoing: true)
        VoicePreviewRow(info: VoicePreviewItems.info(.failed), outgoing: true)
        VoicePreviewRow(info: VoicePreviewItems.info(.sent).with(path: nil), outgoing: true)
    }
}

private extension AttachmentInfo {
    func with(path: String?) -> AttachmentInfo {
        var copy = self
        copy.path = path
        return copy
    }
}
#endif
