import Foundation

/// A file's name (plan partie F, Decisions "one name rule" and "no path from
/// a received name, except one confined component"). `clean` runs the core's
/// `clean_file_name` steps, on the same test vectors; the name is never used
/// as a path, except as the one component `exportComponent` returns.
public enum FileName {
    /// `MAX_FILE_NAME_LEN`, the core's limit, in UTF-8 bytes.
    public static let maxBytes = 255
    /// Longest extension kept whole when a long name is cut, in UTF-8 bytes.
    static let maxExtensionBytes = 16

    /// The extension an export copy gets from its MIME when its name has
    /// none. Any other MIME adds nothing.
    public static let mimeExtensions: [String: String] = [
        "application/pdf": "pdf",
        "image/jpeg": "jpg",
        "image/png": "png",
        "image/heic": "heic",
        "text/plain": "txt",
        "video/mp4": "mp4",
        "audio/mp4": "m4a",
    ]

    /// `raw` as a name to send or show, or nil when nothing is left:
    /// 1. every White_Space scalar becomes a space;
    /// 2. the other C0/C1 controls, the bidi and invisible format
    ///    characters and the blank fillers (Hangul fillers, braille blank,
    ///    variation selectors but U+FE0F, tags) are removed (U+200D ZWJ
    ///    stays, for emoji sequences); `/` and `\` become `_`;
    /// 3. runs of spaces become one, the ends are trimmed;
    /// 4. an empty result, `.` or `..` gives nil;
    /// 5. over `maxBytes`, the name is cut on a grapheme boundary: only its
    ///    base when it has an extension (`parts`), else the whole;
    /// 6. after a cut, trailing spaces are trimmed again.
    ///
    /// Steps 1 to 3 work per scalar, as the core does per `char`, never per
    /// `Character`. The result is at most `maxBytes`, and cleaning it again
    /// changes nothing.
    public static func clean(_ raw: String) -> String? {
        var scalars = String.UnicodeScalarView()
        for scalar in raw.unicodeScalars {
            if scalar.properties.isWhitespace {
                if let last = scalars.last, last != " " {
                    scalars.append(" ")
                }
            } else if scalar == "/" || scalar == "\\" {
                // Never a path, even to a receiver that would take it as one.
                scalars.append("_")
            } else if !isRemoved(scalar) {
                scalars.append(scalar)
            }
        }
        while scalars.last == " " {
            scalars.removeLast()
        }
        var name = String(scalars)
        if name.utf8.count > maxBytes {
            name = cut(name)
        }
        return name.isEmpty || name == "." || name == ".." ? nil : name
    }

    /// `name` split at its extension: after the last `.`, which is not the
    /// first scalar, 1 to 16 UTF-8 bytes long. The case is kept; without an
    /// extension, `ext` is nil and `base` is the whole name.
    public static func parts(_ name: String) -> (base: String, ext: String?) {
        guard let dot = extensionDot(name) else { return (name, nil) }
        let scalars = name.unicodeScalars
        return (
            String(scalars[..<dot]),
            String(scalars[scalars.index(after: dot)...])
        )
    }

    /// The one path component an export copy of a file named `name` gets,
    /// in this order:
    /// 1. `clean(name)`; nil gives `File`;
    /// 2. `/`, `\` and `:` become `_`;
    /// 3. `.` or `..` becomes `File`;
    /// 4. a leading `.` becomes `_`;
    /// 5. with no extension, the allowlisted one for `mime` is added, if
    ///    any, the base cut on a grapheme boundary so the whole stays within
    ///    `maxBytes` (a base cut to nothing becomes `File`).
    ///
    /// `mime` is untrusted: it never adds an extension outside
    /// `mimeExtensions`, and never replaces one the name has.
    public static func exportComponent(_ name: String?, mime: String) -> String {
        var component = name.flatMap(clean) ?? "File"
        component = String(component.unicodeScalars.map { scalar -> Character in
            scalar == "/" || scalar == "\\" || scalar == ":" ? "_" : Character(scalar)
        })
        if component == "." || component == ".." {
            component = "File"
        }
        if component.unicodeScalars.first == "." {
            component = "_" + String(component.unicodeScalars.dropFirst())
        }
        guard parts(component).ext == nil,
              let ext = mimeExtensions[mime.lowercased()] else { return component }
        let base = prefix(component, maxBytes: maxBytes - 1 - ext.utf8.count)
        return (base.isEmpty ? "File" : base) + "." + ext
    }

    /// Step 2: a control (other than White_Space, handled first), a bidi or
    /// invisible format character, or a code point that shows as nothing
    /// and could pad a fake extension out of sight. The same list as the
    /// core's `is_removed`: U+FE0F (emoji style) and U+200D ZWJ stay, for
    /// emoji sequences.
    private static func isRemoved(_ scalar: Unicode.Scalar) -> Bool {
        if scalar.properties.generalCategory == .control { return true }
        switch scalar.value {
        case 0x00AD, 0x034F, 0x061C, 0x115F, 0x1160, 0x17B4, 0x17B5,
             0x180B...0x180D, 0x180E, 0x180F,
             0x200B, 0x200C, 0x200E, 0x200F,
             0x202A...0x202E, 0x2060...0x2064, 0x2066...0x206F,
             0x2800, 0x3164, 0xFE00...0xFE0E,
             0xFEFF, 0xFFA0, 0xFFF9...0xFFFB, 0xFFFC,
             0x1BCA0...0x1BCA3, 0x1D173...0x1D17A, 0xE0000...0xE0FFF:
            return true
        default:
            return false
        }
    }

    /// The index of the `.` that starts `name`'s extension, if it has one.
    private static func extensionDot(_ name: String) -> String.UnicodeScalarView.Index? {
        let scalars = name.unicodeScalars
        guard let dot = scalars.lastIndex(of: "."), dot != scalars.startIndex else { return nil }
        let extBytes = name.utf8.distance(from: name.utf8.index(after: dot), to: name.utf8.endIndex)
        return (1...maxExtensionBytes).contains(extBytes) ? dot : nil
    }

    /// Steps 5 and 6 on a cleaned `name` over `maxBytes`.
    private static func cut(_ name: String) -> String {
        let (base, ext) = parts(name)
        guard let ext else { return prefix(name, maxBytes: maxBytes) }
        return prefix(base, maxBytes: maxBytes - 1 - ext.utf8.count) + "." + ext
    }

    /// The longest prefix of `s` of whole graphemes within `maxBytes`, its
    /// trailing spaces trimmed.
    private static func prefix(_ s: String, maxBytes: Int) -> String {
        var out = ""
        var bytes = 0
        for character in s {
            bytes += character.utf8.count
            guard bytes <= maxBytes else { break }
            out.append(character)
        }
        while out.unicodeScalars.last == " " {
            out.unicodeScalars.removeLast()
        }
        return out
    }
}
