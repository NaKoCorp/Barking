import Foundation

/// Sizes as the attachment bubbles say them (plan, Decisions "units"):
/// binary, `KB`/`MB` in English and `Ko`/`Mo` in French, the locale's
/// decimal separator. Up to 1023 KiB whole KiB rounded up (at least 1);
/// under 10 MiB one decimal; above, whole. The done side of a progress is
/// rounded down, from 0, and reads the total only once all is done.
enum ByteText {
    private static let kib: UInt64 = 1 << 10
    private static let mib: UInt64 = 1 << 20

    /// "1 KB", "2.3 MB", "48 MB".
    static func size(_ bytes: UInt64, bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch amounts(done: bytes, total: bytes, locale: locale) {
        case .kilo(_, let total): String(localized: "\(total) KB", bundle: bundle, locale: locale)
        case .mega(_, let total): String(localized: "\(total) MB", bundle: bundle, locale: locale)
        }
    }

    /// "2.3 megabytes", "1 kilobyte": the units spelled out, for VoiceOver.
    static func spoken(_ bytes: UInt64, bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch amounts(done: bytes, total: bytes, locale: locale) {
        case .kilo(_, let total): String(localized: "\(total) kilobytes", bundle: bundle, locale: locale)
        case .mega(_, let total): String(localized: "\(total) megabytes", bundle: bundle, locale: locale)
        }
    }

    /// "12 / 48 MB": both sides in the total's unit and precision.
    static func progress(done: UInt64, total: UInt64, bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch amounts(done: done, total: total, locale: locale) {
        case .kilo(let d, let t): String(localized: "\(d) / \(t) KB", bundle: bundle, locale: locale)
        case .mega(let d, let t): String(localized: "\(d) / \(t) MB", bundle: bundle, locale: locale)
        }
    }

    /// "12 of 48 MB", for VoiceOver.
    static func spokenProgress(done: UInt64, total: UInt64, bundle: Bundle = .main, locale: Locale = .current) -> String {
        switch amounts(done: done, total: total, locale: locale) {
        case .kilo(let d, let t): String(localized: "\(d) of \(t) KB", bundle: bundle, locale: locale)
        case .mega(let d, let t): String(localized: "\(d) of \(t) MB", bundle: bundle, locale: locale)
        }
    }

    /// Both sides of an amount in the total's unit: whole KiB, or MiB as
    /// the locale writes them in the total's precision. A size is its own
    /// total, all done.
    private enum Amounts {
        case kilo(done: Int64, total: Int64)
        case mega(done: String, total: String)
    }

    /// The one scale switch (#134) every reading goes through. Above
    /// 1023 KiB a size reads in MiB: rounded up, it would read "1024 KB"
    /// (pre-flight F4).
    private static func amounts(done: UInt64, total: UInt64, locale: Locale) -> Amounts {
        guard total > 1023 * kib else {
            return .kilo(done: Int64(doneKilobytes(done, total)), total: Int64(kilobytes(total)))
        }
        // 9.96 MiB reads "10", not "10.0".
        let decimals = Double(total) / Double(mib) < 9.95 ? 1 : 0
        return .mega(done: doneMegabytes(done, total, decimals, locale), total: megabytes(total, decimals, locale))
    }

    private static func kilobytes(_ bytes: UInt64) -> UInt64 {
        max(1, (bytes + kib - 1) / kib)
    }

    /// The done side in KiB: whole KiB done only (0 before the first),
    /// the total once all of it is.
    private static func doneKilobytes(_ done: UInt64, _ total: UInt64) -> UInt64 {
        done >= total ? kilobytes(total) : done / kib
    }

    /// The done side in MiB, in the total's precision: rounded down, and
    /// a step under the total as shown until all of it is done (a total
    /// of 48.4 MiB reads "48", so 48.3 done reads "47"), the total once
    /// all of it is.
    private static func doneMegabytes(_ done: UInt64, _ total: UInt64, _ decimals: Int, _ locale: Locale) -> String {
        guard done < total else { return megabytes(total, decimals, locale) }
        let step = pow(10, Double(decimals))
        // The formatter rounds the total half to even.
        let shownTotal = (Double(total) / Double(mib) * step).rounded(.toNearestOrEven)
        let units = min((Double(done) / Double(mib) * step).rounded(.down), max(shownTotal - 1, 0))
        return (units / step).formatted(.number.precision(.fractionLength(decimals)).locale(locale))
    }

    private static func megabytes(_ bytes: UInt64, _ decimals: Int, _ locale: Locale) -> String {
        (Double(bytes) / Double(mib)).formatted(.number.precision(.fractionLength(decimals)).locale(locale))
    }
}
