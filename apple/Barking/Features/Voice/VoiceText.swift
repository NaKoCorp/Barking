import Foundation

/// A voice message's playback speed (spec partie H): 1×, 1,5×, 2×, in
/// that order, the speed button cycling through them.
enum VoiceRate: Double, CaseIterable {
    case normal = 1, fast = 1.5, faster = 2

    /// The speed after this one; after 2× comes 1× again.
    var next: VoiceRate {
        let all = Self.allCases
        let at = all.firstIndex(of: self) ?? all.startIndex
        return all[(at + 1) % all.count]
    }

    /// "1×", "1.5×" / "1,5×", "2×": the number in `locale`, at most one
    /// decimal, then "×".
    func label(locale: Locale) -> String {
        rawValue.formatted(.number.precision(.fractionLength(0...1)).locale(locale)) + "×"
    }
}

/// What a voice message says, to VoiceOver and on its bubble.
enum VoiceText {
    private static let comma = ", "

    /// "Message vocal, 42 secondes, non écouté". The duration is spoken in
    /// words, not as "0:42", so VoiceOver does not read it as a time (a
    /// recorded deviation from spec H's literal example, pre-flight F22).
    /// No duration (a modified client's reference): "Message vocal, non
    /// écouté".
    static func spokenLabel(durationMs: UInt32?, unplayed: Bool, bundle: Bundle = .main,
                            locale: Locale = .current) -> String {
        var parts = [String(localized: "Voice message", bundle: bundle, locale: locale)]
        if let durationMs { parts.append(DurationText.spoken(ms: durationMs, locale: locale)) }
        if unplayed { parts.append(String(localized: "not played", bundle: bundle, locale: locale)) }
        return parts.joined(separator: comma)
    }

    /// The bubble's VoiceOver value while it is the current voice: "en
    /// lecture", or "en pause, 12 secondes" (the position in words).
    static func spokenPlayback(playing: Bool, positionMs: UInt32, bundle: Bundle = .main,
                               locale: Locale = .current) -> String {
        guard !playing else { return String(localized: "playing", bundle: bundle, locale: locale) }
        let position = DurationText.spoken(ms: positionMs, locale: locale)
        return String(localized: "paused, \(position)", bundle: bundle, locale: locale)
    }

    /// The time left on the clock ("0:29"), rounded down as
    /// `DurationText.clock` does; never below "0:00".
    static func remaining(durationMs: UInt32, positionMs: UInt32) -> String {
        DurationText.clock(ms: durationMs > positionMs ? durationMs - positionMs : 0)
    }
}
