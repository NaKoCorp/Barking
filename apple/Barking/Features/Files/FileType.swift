import BarkingKit
import UniformTypeIdentifiers

/// What a file is, from its name's extension only (plan partie F, Decisions
/// "MIME", "opening" and "symbols"). A received MIME is untrusted: it only
/// picks the icon of a name with no extension.
enum FileType {
    /// The type of `component`'s extension (`FileName.parts`), nil without one.
    static func type(of component: String) -> UTType? {
        FileName.parts(component).ext.flatMap { UTType(filenameExtension: $0) }
    }

    /// The SF Symbol of a file named `name`: the first matching row wins,
    /// web content first so the icon says what a tap does. With no
    /// extension, the MIME's type gives the symbol.
    static func symbol(name: String?, mime: String) -> String {
        let ext = name.flatMap { FileName.parts($0).ext }
        let type = ext.flatMap { UTType(filenameExtension: $0) } ?? (ext == nil ? UTType(mimeType: mime) : nil)
        guard let type else { return "doc" }
        if isWebContent(type) { return "chevron.left.forwardslash.chevron.right" }
        let rows: [(UTType, String)] = [
            (.pdf, "doc.richtext"),
            (.image, "photo"),
            (.movie, "film"),
            (.audio, "waveform"),
            (.archive, "doc.zipper"),
            (.spreadsheet, "tablecells"),
            (.presentation, "rectangle.on.rectangle"),
            (.text, "doc.text"),
        ]
        return rows.first { type.conforms(to: $0.0) }?.1 ?? "doc"
    }

    /// The extension of `name`, uppercased (`"PDF"`), nil when it has none.
    static func extensionLabel(_ name: String?) -> String? {
        name.flatMap { FileName.parts($0).ext }?.uppercased()
    }

    /// Whether `component` is web content, which opens the share sheet
    /// instead of Quick Look (Decisions "opening").
    static func isWebContent(_ component: String) -> Bool {
        type(of: component).map(isWebContent) ?? false
    }

    /// Whether a file named `name` with `mime` is web content: its export
    /// component's extension or its MIME says so (T2 ruling). A tap then
    /// shares it, and its icon says so; a lying MIME can only send a file
    /// to the share sheet, never into Quick Look.
    static func isWeb(name: String?, mime: String) -> Bool {
        isWebContent(FileName.exportComponent(name, mime: mime))
            || UTType(mimeType: mime.lowercased()).map(isWebContent) ?? false
    }

    private static func isWebContent(_ type: UTType) -> Bool {
        [UTType.html, .xml, .svg, .webArchive].contains { type.conforms(to: $0) }
    }
}
