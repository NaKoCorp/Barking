import SwiftUI

/// A voice's waveform (plan Decisions "voice bubble", pre-flight F19): 64
/// bars with 1 pt gaps, at most 192 pt wide, each `2 + v / 15 × 22` pt
/// high. The part played is drawn in `played`, the rest in `rest`. Below
/// 127 pt, where 64 bars of 1 pt no longer fit, it draws 32 (the louder of
/// each pair). Fewer values than bars are right-aligned, the empty slots
/// left blank: the locked row's live meter grows from the right.
/// Decorative: the row or bubble says the duration to VoiceOver.
struct WaveformView: View {
    /// 0…15 each.
    let values: [UInt8]
    /// 0…1: the share drawn in `played`.
    let progress: Double
    let played: Color
    let rest: Color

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
            // Laid out from the right edge: too narrow, the oldest values
            // are the ones cut, and the live meter grows from the right.
            for (i, value) in slots.enumerated() {
                guard let value else { continue }
                let height = 2 + CGFloat(value) / 15 * 22
                let x = size.width - CGFloat(n - i) * (bar + 1) + 1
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
