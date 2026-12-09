import SwiftUI

/// The waveform's two colours (plan Decisions "voice waveform colours",
/// H-V4, H-V11). The unplayed part reads at 3:1 on its ground in both
/// themes (`DesignSystemTests.testWaveformRestContrast`).
enum WaveformStyle: Equatable {
    /// In a voice bubble, on its fill.
    case bubble(outgoing: Bool)
    /// On a neutral surface: the composer's locked and review rows. The
    /// incoming bubble's colours.
    case neutral

    /// `accent`, not `accentFill`: on the dark card `accentFill` is under
    /// 3:1 (C#12, accepted). `onMedia` on an outgoing bubble.
    var played: Color {
        switch self {
        case .bubble(outgoing: true): .onMedia
        case .bubble(outgoing: false), .neutral: .accent
        }
    }

    /// `fgMuted` at 0.65 (controller ruling, review Important 2: at full
    /// opacity the played part was 1.12:1 from it in dark); `onMedia` at
    /// 0.6 on `accentFill`. Each ≥ 3:1 on its ground, and played ≥ 1.5:1
    /// from rest.
    var rest: Color {
        switch self {
        case .bubble(outgoing: true): Color.onMedia.opacity(0.6)
        case .bubble(outgoing: false), .neutral: Color.fgMuted.opacity(0.65)
        }
    }
}

/// A voice's waveform (plan Decisions "voice bubble", pre-flight F19): 64
/// bars with 1 pt gaps, at most 192 pt wide, each `2 + v / 15 × 22` pt
/// high. The part played is drawn in the style's `played`, the rest in its
/// `rest`. Below 127 pt, where 64 bars of 1 pt no longer fit, it draws 32
/// (the louder of each pair). Fewer values than bars are right-aligned,
/// the empty slots left blank: the locked row's live meter grows from the
/// right. `leading` draws the bars from the left edge instead (review,
/// next to its play button, H-V11).
/// Decorative: the row or bubble says the duration to VoiceOver.
struct WaveformView: View {
    /// 0…15 each.
    let values: [UInt8]
    /// 0…1: the share drawn in `played`.
    let progress: Double
    let style: WaveformStyle
    /// From the left edge, else from the right (the live meter).
    var leading = false

    static let maxWidth: CGFloat = 192
    static let height: CGFloat = 24
    static let count = 64
    /// Under this width, 64 bars of 1 pt and their 63 gaps overflow.
    static let fullWidth: CGFloat = 127

    /// `max(1, floor((width − (bars − 1)) / bars))`, the width at most
    /// 192 pt: `(width − 63) / 64` for 64 bars.
    static func barWidth(available: CGFloat, bars: Int = count) -> CGFloat {
        let width = min(available, maxWidth)
        return max(1, ((width - CGFloat(bars - 1)) / CGFloat(bars)).rounded(.down))
    }

    /// 64, or 32 below 127 pt.
    static func bars(available: CGFloat) -> Int {
        available < fullWidth ? count / 2 : count
    }

    /// What each of `bars` slots draws, right-aligned: nil for an empty
    /// slot. With 32 bars, each slot is the louder of a pair of the 64.
    static func slots(_ values: [UInt8], bars: Int) -> [UInt8?] {
        let shown = values.suffix(count).map { min($0, 15) }
        let full: [UInt8?] = Array(repeating: nil, count: count - shown.count) + shown.map { Optional($0) }
        guard bars < count else { return full }
        return stride(from: 0, to: count, by: 2).map { i -> UInt8? in
            guard full[i] != nil || full[i + 1] != nil else { return nil }
            return max(full[i] ?? 0, full[i + 1] ?? 0)
        }
    }

    var body: some View {
        Canvas { context, size in
            let n = Self.bars(available: size.width)
            let bar = Self.barWidth(available: size.width, bars: n)
            let slots = Self.slots(values, bars: n)
            let playedUpTo = Int((min(max(progress, 0), 1) * Double(n)).rounded())
            let (played, rest) = (style.played, style.rest)
            // Laid out from the right edge: too narrow, the oldest values
            // are the ones cut, and the live meter grows from the right.
            // `leading`: the drawn block starts at the left edge.
            let shift = leading ? max(0, size.width - CGFloat(n) * (bar + 1) + 1) : 0
            for (i, value) in slots.enumerated() {
                guard let value else { continue }
                let height = 2 + CGFloat(value) / 15 * 22
                let x = size.width - CGFloat(n - i) * (bar + 1) + 1 - shift
                guard x >= 0 else { continue }
                let rect = CGRect(x: x, y: (size.height - height) / 2, width: bar, height: height)
                context.fill(Path(roundedRect: rect, cornerRadius: bar / 2),
                             with: .color(i < playedUpTo ? played : rest))
            }
        }
        .frame(maxWidth: Self.maxWidth)
        .frame(height: Self.height)
        .accessibilityHidden(true)
    }
}
