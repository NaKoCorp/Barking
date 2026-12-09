import AVFoundation
import CoreGraphics
import Foundation
import ImageIO
import os
import UniformTypeIdentifiers

/// What a shared provider becomes (spec partie G, ruling "kinds").
public enum SharedKind: Sendable, Equatable {
    /// A photo, a video or a file, queued for the app to prepare.
    case attachment(AttachmentKind)
    /// A web URL or plain text: the sheet's text field.
    case text
}

/// Why a shared item cannot be sent; its card shows a remove ×.
public enum SharedItemFailure: Sendable, Equatable {
    /// Over `FilePreparer.maxBytes` (200 MB), before or after its copy.
    case tooLarge
    /// No file came from the provider, or its copy failed.
    case unreadable
}

/// One shared photo, video or file, staged in the session folder.
public struct SharedItem: Identifiable, Sendable, Equatable {
    public enum State: Sendable, Equatable {
        /// Not in the session folder yet.
        case copying
        /// Its copy, `session/<id>`, and that copy's size.
        case ready(URL, bytes: UInt64)
        case failed(SharedItemFailure)
    }

    /// Its index among the share's attachment items (0…9): its file is
    /// `session/<id>`.
    public let id: Int
    public let kind: AttachmentKind
    public var state: State
    /// `FileName.clean` of the provider's suggested name, else of its
    /// file's last component; known once copied.
    public let fileName: String?
    /// `FilePreparer`'s MIME rule on `fileName`, else on the provider's type.
    public let mime: String
    /// A photo's or a video's pixel size, orientation applied, read from
    /// its copy (`ShareIntake.pixelSize`); nil for a file, before the copy,
    /// or when unreadable. The queued item carries it, so its "Préparation"
    /// bubble already has its ratio.
    public let pixelSize: CGSize?

    public init(id: Int, kind: AttachmentKind, state: State, fileName: String?, mime: String,
                pixelSize: CGSize? = nil) {
        self.id = id
        self.kind = kind
        self.state = state
        self.fileName = fileName
        self.mime = mime
        self.pixelSize = pixelSize
    }
}

extension SharedItem {
    /// `pixelSize` as `QueuedInput` takes it: whole pixels, (0, 0) when
    /// unknown or for a file.
    public var queuedSize: (width: UInt32, height: UInt32) {
        guard kind != .file, let size = pixelSize else { return (0, 0) }
        func pixels(_ side: CGFloat) -> UInt32 {
            guard side.isFinite, side > 0 else { return 0 }
            return UInt32(min(side.rounded(), CGFloat(UInt32.max)))
        }
        let width = pixels(size.width), height = pixels(size.height)
        return width > 0 && height > 0 ? (width, height) : (0, 0)
    }
}

/// The share extension's intake (spec partie G, rulings "kinds", "text and
/// URLs", "limits", "staging"). `load` classifies the providers at once and
/// keeps the first 10 items; `copy` stages one item into `session/<id>`,
/// checked against 200 MB before (when the provider's file is readable)
/// and after the copy; `text` reads the shared URLs and text; `discard`
/// removes the session folder.
///
/// Files are read with `loadFileRepresentation`, never as data in memory.
/// No log carries a name, a path, a URL or a text: error codes only.
public final class ShareIntake: Sendable {
    /// At most this many items are loaded; the rest are not.
    public static let maxItems = 10

    private static let log = Logger(subsystem: "barking", category: "share-intake")

    private let session: URL

    /// `session`: this share's folder, `<shareInbox>/<UUID>`, created at
    /// the first copy.
    public init(session: URL) {
        self.session = session
    }

    // MARK: Kinds

    /// The item `provider` holds, by its registered types, first match
    /// wins: an image → photo; a movie → video; a file URL → file; a web
    /// URL or plain text → text; any other data → file. Plain text backed
    /// by a file (a `.txt` from Files) is a file, not the message's text.
    public static func kind(for provider: NSItemProvider) -> SharedKind? {
        let types = provider.registeredTypeIdentifiers.compactMap(UTType.init)
        func has(_ type: UTType) -> Bool { types.contains { $0.conforms(to: type) } }
        if has(.image) { return .attachment(.photo) }
        if has(.audiovisualContent) { return .attachment(.video) }
        if has(.fileURL) { return .attachment(.file) }
        if has(.url) || has(.plainText) { return .text }
        if has(.data) { return .attachment(.file) }
        return nil
    }

    // MARK: Load

    /// The attachment items of `providers`, in order, `.copying`, with ids
    /// 0…9. `overflow`: there were more than 10, and the extra ones are not
    /// loaded. Text providers are not items (`text(from:)` reads them).
    public func load(_ providers: [NSItemProvider]) -> (items: [SharedItem], overflow: Bool) {
        var items: [SharedItem] = []
        var overflow = false
        for provider in providers {
            guard case let .attachment(kind) = Self.kind(for: provider) else { continue }
            guard items.count < Self.maxItems else {
                overflow = true
                break
            }
            let name = provider.suggestedName.flatMap(FileName.clean)
            items.append(SharedItem(id: items.count, kind: kind, state: .copying,
                                    fileName: kind == .file ? name : nil,
                                    mime: Self.mime(name: name, provider: provider, kind: kind)))
        }
        return (items, overflow)
    }

    // MARK: Text

    /// The sheet's prefill: the shared web URLs in order, one per line,
    /// then the shared text. Empty when there is none.
    public func text(from providers: [NSItemProvider]) async -> String {
        var urls: [String] = []
        var texts: [String] = []
        for provider in providers where Self.kind(for: provider) == .text {
            if provider.canLoadObject(ofClass: URL.self), Self.hasWebURL(provider) {
                if let url = await Self.loadURL(provider) { urls.append(url) }
            } else if provider.canLoadObject(ofClass: String.self) {
                if let text = await Self.loadString(provider), !text.isEmpty { texts.append(text) }
            }
        }
        return (urls + texts).joined(separator: "\n")
    }

    private static func hasWebURL(_ provider: NSItemProvider) -> Bool {
        provider.registeredTypeIdentifiers.compactMap(UTType.init).contains { $0.conforms(to: .url) }
    }

    private static func loadURL(_ provider: NSItemProvider) async -> String? {
        await withCheckedContinuation { (continuation: CheckedContinuation<String?, Never>) in
            _ = provider.loadObject(ofClass: URL.self) { url, error in
                if let error { log.error("shared url unreadable: \((error as NSError).code, privacy: .public)") }
                continuation.resume(returning: url.flatMap { $0.isFileURL ? nil : $0.absoluteString })
            }
        }
    }

    private static func loadString(_ provider: NSItemProvider) async -> String? {
        await withCheckedContinuation { (continuation: CheckedContinuation<String?, Never>) in
            _ = provider.loadObject(ofClass: String.self) { text, error in
                if let error { log.error("shared text unreadable: \((error as NSError).code, privacy: .public)") }
                continuation.resume(returning: text)
            }
        }
    }

    // MARK: Copy

    /// `item` staged from `provider` into `session/<id>`: `.ready` with
    /// its name and MIME, or `.failed` with nothing left in the session.
    /// The copy is readable until the first unlock after a restart and
    /// excluded from backups.
    public func copy(_ item: SharedItem, from provider: NSItemProvider) async -> SharedItem {
        let destination = session.appending(path: String(item.id))
        let suggested = provider.suggestedName
        let outcome: Staged
        if let type = Self.fileType(of: provider, kind: item.kind) {
            outcome = await withCheckedContinuation { (continuation: CheckedContinuation<Staged, Never>) in
                _ = provider.loadFileRepresentation(forTypeIdentifier: type) { url, error in
                    guard let url else {
                        if let error { Self.log.error("shared file unreadable: \((error as NSError).code, privacy: .public)") }
                        continuation.resume(returning: .failed(.unreadable))
                        return
                    }
                    continuation.resume(returning: self.stage(url, to: destination, suggested: suggested))
                }
            }
        } else if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
            // Only a file URL: the file is read where it is.
            outcome = await withCheckedContinuation { (continuation: CheckedContinuation<Staged, Never>) in
                provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { loaded, error in
                    guard let url = (loaded as? URL) ?? (loaded as? NSURL).map({ $0 as URL }), url.isFileURL else {
                        if let error { Self.log.error("shared file url unreadable: \((error as NSError).code, privacy: .public)") }
                        continuation.resume(returning: .failed(.unreadable))
                        return
                    }
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    continuation.resume(returning: self.stage(url, to: destination, suggested: suggested))
                }
            }
        } else {
            outcome = .failed(.unreadable)
        }

        switch outcome {
        case let .failed(failure):
            return SharedItem(id: item.id, kind: item.kind, state: .failed(failure),
                              fileName: item.fileName, mime: item.mime)
        case let .ready(url, bytes, name):
            let fileName = item.kind == .file ? name : nil
            let mime = Self.mime(name: name, provider: provider, kind: item.kind)
            return SharedItem(id: item.id, kind: item.kind, state: .ready(url, bytes: bytes), fileName: fileName,
                              mime: mime, pixelSize: await Self.pixelSize(of: url, kind: item.kind, mime: mime))
        }
    }

    // MARK: Pixel size

    /// The pixel size of the staged `url`, as shown (orientation applied):
    /// a photo's from its header (`CGImageSource` properties, nothing
    /// decoded), a video's from its first video track (`naturalSize`
    /// through `preferredTransform`), read as `mime` (the copy has no
    /// extension; `VideoPoster`'s allowlist). Nil for a file, or when
    /// unreadable.
    static func pixelSize(of url: URL, kind: AttachmentKind, mime: String) async -> CGSize? {
        switch kind {
        case .photo: imageSize(of: url)
        case .video: await videoSize(of: url, mime: mime)
        case .file, .voice: nil
        }
    }

    private static func imageSize(of url: URL) -> CGSize? {
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithURL(url as CFURL, options),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, options) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.doubleValue,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.doubleValue,
              width > 0, height > 0
        else { return nil }
        // EXIF orientations 5 to 8 turn the picture a quarter.
        let orientation = (properties[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
        return (5...8).contains(orientation) ? CGSize(width: height, height: width)
                                             : CGSize(width: width, height: height)
    }

    private static func videoSize(of url: URL, mime: String) async -> CGSize? {
        let asset = VideoPoster.asset(url: url, mime: mime)
        do {
            guard let track = try await asset.loadTracks(withMediaType: .video).first else { return nil }
            let (natural, transform) = try await track.load(.naturalSize, .preferredTransform)
            let shown = natural.applying(transform)
            let size = CGSize(width: abs(shown.width).rounded(), height: abs(shown.height).rounded())
            guard size.width > 0, size.height > 0, size.width.isFinite, size.height.isFinite else { return nil }
            return size
        } catch {
            log.info("shared video size unreadable: \((error as NSError).code, privacy: .public)")
            return nil
        }
    }

    /// Removes the session folder and everything staged in it (cancel, or
    /// after a send).
    public func discard() {
        do {
            try FileManager.default.removeItem(at: session)
        } catch let error as CocoaError where error.code == .fileNoSuchFile {
        } catch {
            Self.log.error("share session not removed: \((error as NSError).code, privacy: .public)")
        }
    }

    private enum Staged: Sendable {
        case ready(URL, UInt64, String?)
        case failed(SharedItemFailure)
    }

    /// Copies `source` to `destination`: its size checked before (when
    /// known) and after; protected and out of backups. Nothing is left at
    /// `destination` on a failure.
    private func stage(_ source: URL, to destination: URL, suggested: String?) -> Staged {
        let fm = FileManager.default
        var readable = source
        readable.removeAllCachedResourceValues()
        if let values = try? readable.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey]) {
            if values.isRegularFile == false { return .failed(.unreadable) }
            if let size = values.fileSize, UInt64(size) > FilePreparer.maxBytes { return .failed(.tooLarge) }
        }
        var kept = false
        defer { if !kept { try? fm.removeItem(at: destination) } }
        do {
            try fm.createDirectory(at: session, withIntermediateDirectories: true)
            try SharedPaths.protect(session)
            try? fm.removeItem(at: destination)
            try fm.copyItem(at: source, to: destination)
            var copy = destination
            copy.removeAllCachedResourceValues()
            guard let size = try copy.resourceValues(forKeys: [.fileSizeKey]).fileSize else {
                return .failed(.unreadable)
            }
            guard UInt64(size) <= FilePreparer.maxBytes else { return .failed(.tooLarge) }
            try SharedPaths.protect(copy)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try copy.setResourceValues(values)
            kept = true
            let name = suggested.flatMap(FileName.clean) ?? FileName.clean(source.lastPathComponent)
            return .ready(destination, UInt64(size), name)
        } catch {
            Self.log.error("shared file not staged: \((error as NSError).code, privacy: .public)")
            return .failed(.unreadable)
        }
    }

    // MARK: Types

    /// The registered type to read `kind`'s file as: the first one that
    /// conforms to the kind and is not a URL.
    private static func fileType(of provider: NSItemProvider, kind: AttachmentKind) -> String? {
        let wanted: UTType = switch kind {
        case .photo: .image
        case .video: .audiovisualContent
        case .file, .voice: .data
        }
        return provider.registeredTypeIdentifiers.first { identifier in
            guard let type = UTType(identifier) else { return false }
            return type.conforms(to: wanted) && !type.conforms(to: .url)
        }
    }

    /// `FilePreparer.mime(forName:)` when `name` has an extension, else the
    /// provider's type's preferred MIME under the same rule (at most 64
    /// bytes of printable ASCII), else `application/octet-stream`.
    static func mime(name: String?, provider: NSItemProvider, kind: AttachmentKind) -> String {
        if let name, FileName.parts(name).ext != nil {
            return FilePreparer.mime(forName: name)
        }
        guard let identifier = fileType(of: provider, kind: kind),
              let mime = UTType(identifier)?.preferredMIMEType,
              !mime.isEmpty, mime.utf8.count <= FilePreparer.maxMimeBytes,
              mime.utf8.allSatisfy({ (0x20...0x7E).contains($0) })
        else { return FilePreparer.fallbackMime }
        return mime
    }
}
