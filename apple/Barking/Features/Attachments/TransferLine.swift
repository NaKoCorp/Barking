import BarkingKit
import Foundation

/// The transfer signature (spec partie H "Direction"): `2,3 Mo · 3 nœuds ·
/// expire le 14/12`, then `reçu · supprimé des nœuds`, in Fira Code under a
/// media or in its details, plus what the sender's phone removed and the
/// sizes before and after compression. It shows what the core gives: a
/// holder count can include nodes already erased during a partial erasure.
enum TransferLine {
    private static let dot = " · "
    private static let comma = ", "

    /// The section's title in the details: "Photo", "3 photos", "Video",
    /// "2 items" for photos and videos, "Voice message" for a voice alone,
    /// "File" for a file alone, in the kit's words (pre-flight F21);
    /// "Attachments" for anything else.
    static func title(_ items: [AttachmentInfo], bundle: Bundle = .main, locale: Locale = .current) -> String {
        let kinds = items.compactMap(\.kind)
        guard let first = kinds.first, kinds.count == items.count,
              kinds == [.voice] || kinds == [.file] || kinds.allSatisfy({ $0 == .photo || $0 == .video }) else {
            return String(localized: "Attachments", bundle: bundle, locale: locale)
        }
        let preview = AttachmentPreview(kind: first, count: UInt8(clamping: kinds.count), mixed: Set(kinds).count > 1)
        return NotificationContent.attachmentText(preview, caption: "", bundle: NotificationContent.strings(for: locale))
    }

    /// Size, nodes, expiry; or what became of it. Sizes add up; the nodes
    /// are the most any item still held has; the expiry is the first of
    /// them. Once the nodes hold nothing, a file kept on this device (`path`)
    /// reads as its size alone (plus "removed from the nodes" if erased);
    /// "No longer available" only when no copy is left anywhere.
    static func signature(_ items: [AttachmentInfo], outgoing: Bool, now: Date, bundle: Bundle = .main,
                          locale: Locale = .current, timeZone: TimeZone = .current) -> String {
        line(items, outgoing: outgoing, now: now, spoken: false, bundle: bundle, locale: locale, timeZone: timeZone)
    }

    /// The same line as words for VoiceOver: "2,3 mégaoctets, 3 nœuds,
    /// expire le 14 décembre".
    static func spokenSignature(_ items: [AttachmentInfo], outgoing: Bool, now: Date, bundle: Bundle = .main,
                                locale: Locale = .current, timeZone: TimeZone = .current) -> String {
        line(items, outgoing: outgoing, now: now, spoken: true, bundle: bundle, locale: locale, timeZone: timeZone)
    }

    /// "Removed: GPS, device model, date" from the `stripped` bits (the
    /// core's `STRIPPED_*`); nil when nothing was removed.
    static func metadata(_ stripped: UInt8, bundle: Bundle = .main, locale: Locale = .current) -> String? {
        var names: [String] = []
        if stripped & 1 != 0 { names.append(String(localized: "GPS", bundle: bundle, locale: locale)) }
        if stripped & 2 != 0 { names.append(String(localized: "device model", bundle: bundle, locale: locale)) }
        if stripped & 4 != 0 { names.append(String(localized: "date (removed metadata)", bundle: bundle, locale: locale)) }
        guard !names.isEmpty else { return nil }
        let list = names.joined(separator: comma)
        return String(localized: "Removed: \(list)", bundle: bundle, locale: locale)
    }

    /// "4.1 MB before compression · 1.2 MB sent": the signature's
    /// separator, as the line above it (H-V19).
    static func sizes(original: UInt64, sent: UInt64, bundle: Bundle = .main, locale: Locale = .current) -> String {
        let (before, after) = (ByteText.size(original, bundle: bundle, locale: locale),
                               ByteText.size(sent, bundle: bundle, locale: locale))
        return String(localized: "\(before) before compression · \(after) sent", bundle: bundle, locale: locale)
    }

    /// `sizes` with the units spelled out, for VoiceOver, and a comma as
    /// the spoken signature has.
    static func spokenSizes(original: UInt64, sent: UInt64, bundle: Bundle = .main, locale: Locale = .current) -> String {
        let (before, after) = (ByteText.spoken(original, bundle: bundle, locale: locale),
                               ByteText.spoken(sent, bundle: bundle, locale: locale))
        return String(localized: "\(before) before compression, \(after) sent", bundle: bundle, locale: locale)
    }

    private static func line(_ items: [AttachmentInfo], outgoing: Bool, now: Date, spoken: Bool, bundle: Bundle,
                             locale: Locale, timeZone: TimeZone) -> String {
        let separator = spoken ? comma : dot
        if outgoing, !items.isEmpty, items.allSatisfy({ $0.erasedAt != nil }) {
            return spoken
                ? String(localized: "received, removed from the nodes", bundle: bundle, locale: locale)
                : String(localized: "received · removed from the nodes", bundle: bundle, locale: locale)
        }
        let bytes = items.reduce(0) { $0 + $1.size }
        let size = spoken ? ByteText.spoken(bytes, bundle: bundle, locale: locale)
                          : ByteText.size(bytes, bundle: bundle, locale: locale)
        // Still on the nodes: the items they hold and have not dropped.
        let held = items.filter { $0.holders > 0 && Date(timeIntervalSince1970: TimeInterval($0.expiresAt)) > now }
        if let first = held.map(\.expiresAt).min() {
            let nodes = String(localized: "\(Int(held.map(\.holders).max() ?? 0)) nodes", bundle: bundle, locale: locale)
            let day = day(Date(timeIntervalSince1970: TimeInterval(first)), spoken: spoken, locale: locale, timeZone: timeZone)
            let expires = String(localized: "expires \(day)", bundle: bundle, locale: locale)
            return [size, nodes, expires].joined(separator: separator)
        }
        // Not on the nodes any more: a copy on this device is still there.
        guard items.contains(where: { $0.path != nil }) else {
            return String(localized: "No longer available", bundle: bundle, locale: locale)
        }
        guard items.contains(where: { $0.erasedAt != nil }) else { return size }
        return [size, String(localized: "removed from the nodes", bundle: bundle, locale: locale)].joined(separator: separator)
    }

    /// The locale's short numeric day and month, no year ("14/12", "12/14");
    /// spelled out for VoiceOver ("14 décembre").
    private static func day(_ date: Date, spoken: Bool, locale: Locale, timeZone: TimeZone) -> String {
        var style = Date.FormatStyle(locale: locale, timeZone: timeZone).day()
        style = spoken ? style.month(.wide) : style.month(.defaultDigits)
        style.timeZone = timeZone
        return date.formatted(style)
    }
}
