import Foundation
import SwiftUI

/// A video's duration and a compression's progress as the bubbles say
/// them (plan, Task 5): "1:02" on a badge, "1 minute, 2 seconds" for
/// VoiceOver, a whole percent that reads 100 only once done.
enum DurationText {
    /// "m:ss" under an hour, "h:mm:ss" from an hour; seconds rounded down.
    static func clock(ms: UInt32) -> String {
        let seconds = Int(ms / 1000)
        let (hours, minutes, rest) = (seconds / 3600, seconds % 3600 / 60, seconds % 60)
        return hours > 0
            ? String(format: "%d:%02d:%02d", hours, minutes, rest)
            : String(format: "%d:%02d", minutes, rest)
    }

    /// "1 minute, 2 seconds", "1 minute et 2 secondes": the whole seconds,
    /// spelled out in `locale`.
    static func spoken(ms: UInt32, locale: Locale) -> String {
        Duration.seconds(Int64(ms / 1000))
            .formatted(.units(allowed: [.hours, .minutes, .seconds], width: .wide).locale(locale))
    }

    /// "42%", "42 %": the whole percent done, rounded down.
    static func percent(_ fraction: Double, locale: Locale) -> String {
        (Double(wholePercent(fraction)) / 100).formatted(.percent.precision(.fractionLength(0)).locale(locale))
    }

    /// The whole percent done, 0 to 100, rounded down: 100 only once done.
    static func wholePercent(_ fraction: Double) -> Int {
        // 0.29 × 100 is 28.999…: a hair over before rounding down.
        Int((min(max(fraction, 0), 1) * 100 + 1e-9).rounded(.down))
    }
}

/// A video's duration on its picture (plan Decisions "albums mixing photos
/// and videos", F13): "1:02" in `.bTag`, `onMedia` on a scrim tag, 6 x 2
/// padding, `inset` from the corner the caller aligns it to (4 pt on a
/// preview thumbnail, 8 pt on a bubble's cell). Hidden from VoiceOver: the
/// item says its duration.
struct DurationBadge: View {
    let ms: UInt32
    let inset: CGFloat

    var body: some View {
        Text(verbatim: DurationText.clock(ms: ms))
            .font(.bTag).monospacedDigit()
            .foregroundStyle(Color.onMedia)
            .lineLimit(1).minimumScaleFactor(0.5)
            .dynamicTypeSize(...DynamicTypeSize.accessibility2)
            .padding(.horizontal, 6).padding(.vertical, 2)
            .background(Color.scrim, in: RoundedRectangle(cornerRadius: Radius.tag))
            .padding(inset)
            .accessibilityHidden(true)
            .allowsHitTesting(false)
    }
}
