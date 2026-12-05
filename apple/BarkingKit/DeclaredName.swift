import Foundation

/// The name a requester declares for themselves, shown in quotes wherever
/// they are not a contact yet: it is what they say, not a verified identity.
public enum DeclaredName {
    /// The language `bundle` shows its strings in: the quotes must match the
    /// text around them. Not `Bundle.main`: in the notification extension it
    /// has no .lproj, while the strings come from BarkingKit's bundle. A
    /// bundle that is itself one `.lproj` (tests) is that language.
    public static func textLocale(_ bundle: Bundle = Bundle(for: NotificationContent.Marker.self)) -> Locale {
        if bundle.bundleURL.pathExtension == "lproj" {
            return Locale(identifier: bundle.bundleURL.deletingPathExtension().lastPathComponent)
        }
        return Locale(identifier: bundle.preferredLocalizations.first ?? "en")
    }

    /// What a declared name may not carry on one line of text: the bidi
    /// controls (they would reorder what surrounds the name). Cc and Cf are
    /// stripped too, but the zero-width joiner and the variation selectors
    /// stay: `display_name_ok` allows them, they build emoji sequences.
    private static let bidiControls: Set<Unicode.Scalar> = [
        "\u{200E}", "\u{200F}", "\u{202A}", "\u{202B}", "\u{202C}", "\u{202D}", "\u{202E}",
        "\u{2066}", "\u{2067}", "\u{2068}", "\u{2069}",
    ]
    private static let emojiJoiners: Set<Unicode.Scalar> = ["\u{200D}", "\u{FE0E}", "\u{FE0F}"]

    /// `name` as one line of plain text: line breaks become a space, Cc and Cf
    /// (bidi controls included) go, the locale's quotation marks become `'`
    /// so the name cannot close its own quotes.
    private static func neutralized(_ name: String, locale: Locale) -> String {
        var scalars = String.UnicodeScalarView()
        var previous: Unicode.Scalar?
        for u in name.unicodeScalars {
            defer { previous = u }
            switch u {
            case "\n" where previous == "\r":
                continue  // "\r\n" is one line break
            case "\n", "\r", "\u{2028}", "\u{2029}":
                scalars.append(" ")
            case _ where bidiControls.contains(u):
                continue
            case _ where emojiJoiners.contains(u):
                scalars.append(u)
            case _ where u.properties.generalCategory == .control || u.properties.generalCategory == .format:
                continue
            default:
                scalars.append(u)
            }
        }
        var text = String(scalars)
        for quote in [locale.quotationBeginDelimiter, locale.quotationEndDelimiter] {
            if let quote, !quote.isEmpty { text = text.replacingOccurrences(of: quote, with: "'", options: .literal) }
        }
        text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        // Only joiners and selectors left: nothing to read, same as empty.
        return text.unicodeScalars.allSatisfy { emojiJoiners.contains($0) } ? "" : text
    }

    /// `name` between the locale's quotation marks (“Léa”, « Léa » with
    /// no-break spaces as in the app's French strings), as one line and
    /// isolated (U+2068 ... U+2069) so that it cannot reorder the text
    /// around it. No name, or nothing left once neutralized: the first 8
    /// characters of `fingerprint`, quoted too. The default locale is the
    /// language of BarkingKit's strings.
    public static func quoted(_ name: String, fingerprint: String, locale: Locale = textLocale()) -> String {
        let cleaned = neutralized(name, locale: locale)
        let shown = cleaned.isEmpty ? String(fingerprint.prefix(8)) : cleaned
        let open = locale.quotationBeginDelimiter ?? "“"
        let close = locale.quotationEndDelimiter ?? "”"
        let isolated = "\u{2068}\(shown)\u{2069}"
        if locale.language.languageCode == .french {
            return "\(open)\u{00A0}\(isolated)\u{00A0}\(close)"
        }
        return "\(open)\(isolated)\(close)"
    }
}
