import BarkingKit
import CoreGraphics
import Foundation
import ImageIO
import Observation
import UIKit

/// A video's meta line under the preview's large item, and the figures in
/// it (data, in Fira); the rest is words.
struct VideoMeta: Equatable {
    let text: String
    let figures: [String]

    /// The line with its figures in `.bMeta` and its words in the sans
    /// footnote role (C-D-T8), as `AlbumOverlay.tapToDownload` does.
    var styled: AttributedString {
        var styled = AttributedString(text)
        styled.font = .attachmentWords
        var from = styled.startIndex
        for figure in figures {
            guard let range = styled[from...].range(of: figure) else { continue }
            styled[range].font = .bMeta
            from = range.upperBound
        }
        return styled
    }
}

/// The preview sheet before an album is sent (spec partie H "Écran d'aperçu
/// avant envoi"): the photos and videos chosen, in order, up to `maxItems`,
/// the one shown large, the caption. It prepares nothing itself: each item
/// goes to `AttachmentSender` as it is added, and its state and a video's
/// probe are read from there. In file mode (plan partie F, Decisions
/// "preview sheet, file mode"), it holds one file and nothing else.
@MainActor @Observable
final class SendPreviewModel {
    /// Photos and videos in one send (`MAX_ALBUM`).
    static let maxItems = 10

    private let sender: AttachmentSender
    /// What a picked document says of itself before any copy.
    @ObservationIgnored private let peek: @Sendable (URL) -> FilePeek
    /// The items added, in order: their ids in the sender, kinds, source
    /// sizes (zero for a movie: its probe gives it), files and, for a
    /// document, its peek.
    private var entries: [(id: UUID, kind: AttachmentKind, size: CGSize, source: URL?, file: FilePeek?)] = []
    /// Documents refused before any copy (over 200 MB by their peek): never
    /// handed to the sender (P9).
    private var refused: [UUID: PreparationFailure] = [:]
    /// The photo shown large: an index into `items`.
    var current = 0
    var caption = ""
    /// Some photos picked could not be handed over by the system.
    var someNotLoaded = false
    /// Each compressed video's size, read once when first shown (review
    /// M1): the sheet asks on every pass.
    @ObservationIgnored private var outputBytes: [UUID: UInt64] = [:]
    /// Sent or given up: nothing more is added (a pick still loading
    /// gives its files up).
    private(set) var closed = false

    init(sender: AttachmentSender, peek: @escaping @Sendable (URL) -> FilePeek = FilePreparer.peek) {
        self.sender = sender
        self.peek = peek
    }

    /// The items, each with its preparation as the sender has it; a
    /// video's size is its probe's output size, zero until it is probed.
    var items: [PreviewItem] {
        entries.map {
            let probe = sender.probe(of: $0.id)
            let size = $0.kind == .video
                ? probe.map { CGSize(width: Int($0.width), height: Int($0.height)) } ?? .zero
                : $0.size
            let state = refused[$0.id].map { .failed($0) }
                ?? sender.state(of: $0.id) ?? .failed(.unreadable($0.kind))
            return PreviewItem(id: $0.id, kind: $0.kind, size: size, source: $0.source, state: state, probe: probe,
                               file: $0.file)
        }
    }

    var remaining: Int { Self.maxItems - entries.count }
    /// It holds a file: it goes alone, and the sheet shows it as a card.
    var holdsFile: Bool { entries.contains { $0.kind == .file } }
    var canAdd: Bool { remaining > 0 && !holdsFile }
    var captionBytes: Int { caption.utf8.count }
    var showsCounter: Bool { captionBytes >= ConversationModel.counterFrom }
    /// One item at least that can go, no video still waiting for its probe
    /// (its bubble takes its size from it), no file over 200 MB by its peek
    /// (OQ5), and a caption that fits.
    var canSend: Bool {
        let items = items
        let unprobed = items.contains { $0.kind == .video && $0.probe == nil && !$0.state.isFailed }
        let overLimit = items.contains { ($0.file?.bytes ?? 0) > FilePreparer.maxBytes }
        return items.contains { !$0.state.isFailed } && !unprobed && !overLimit
            && captionBytes <= ConversationModel.maxBytes
    }

    /// Adds picked files, in order, as many as there is room for: an image
    /// as a photo, a movie as a video; a file past the limit is given up at
    /// once.
    func add(_ files: [PickedFile]) {
        let first = entries.count
        for file in files {
            let source: PreviewSource = switch file {
            case .image(let url): .file(url)
            case .movie(let url): .movie(url)
            }
            guard canAdd, !closed else {
                AttachmentSender.removePickedCopy(source)
                continue
            }
            if case .image(let url) = file {
                append(source, size: Self.pixelSize(of: url))
            } else {
                append(source, size: .zero)
            }
        }
        show(from: first)
    }

    /// Adds the camera's movie, a copy of ours (`CameraCapture`).
    func add(movie: URL) {
        add([.movie(movie)])
    }

    /// Adds the camera's photo.
    func add(camera image: UIImage, metadata: [String: Any]?) {
        guard canAdd, !closed else { return }
        let first = entries.count
        // `size` is in points, already upright.
        append(.camera(image, metadata: metadata),
               size: CGSize(width: image.size.width * image.scale, height: image.size.height * image.scale))
        show(from: first)
    }

    /// Adds a document picked in place, only into an empty, open sheet: it
    /// then goes alone. Over 200 MB by its peek, it is failed at once and
    /// never copied; otherwise the sender copies it.
    func add(document url: URL) {
        guard entries.isEmpty, !closed else { return }
        let id = UUID()
        let file = peek(url)
        entries.append((id, .file, .zero, url, file))
        if let bytes = file.bytes, bytes > FilePreparer.maxBytes {
            refused[id] = .tooLarge(.file)
        } else {
            sender.enqueue(.document(url), id: id, size: .zero)
        }
        current = 0
    }

    private func append(_ source: PreviewSource, size: CGSize) {
        let id = UUID()
        entries.append((id, source.kind, size, source.url, nil))
        sender.enqueue(source, id: id, size: size)
    }

    /// The first item just added is the one shown.
    private func show(from first: Int) {
        if first < entries.count { current = first }
    }

    /// Takes item `id` out; the one shown before it is shown if it was the
    /// current one.
    func remove(_ id: UUID) {
        guard let index = entries.firstIndex(where: { $0.id == id }) else { return }
        entries.remove(at: index)
        outputBytes[id] = nil
        refused[id] = nil
        sender.discard(id)
        if index < current || (index == current && current > 0) { current -= 1 }
        current = min(max(0, current), max(0, entries.count - 1))
    }

    /// The sheet closed without sending: every item is given up.
    func discardAll() {
        closed = true
        for entry in entries { sender.discard(entry.id) }
        entries = []
        refused = [:]
        outputBytes = [:]
        current = 0
    }

    /// Hands the album over for `AttachmentSender.send`: the items that did
    /// not fail, in order, with the caption. The model is closed then, so
    /// that the sheet going away gives nothing of it up.
    func album(contact: String, replyTo: Int64?, ttlSecs: UInt32?) -> PendingAlbum {
        let album = PendingAlbum(id: UUID(), contact: contact, items: items.filter { !$0.state.isFailed },
                                 caption: caption.trimmingCharacters(in: .whitespacesAndNewlines),
                                 replyTo: replyTo, ttlSecs: ttlSecs)
        // The failed ones stay with the sender only as states: forgotten.
        for entry in entries where !album.items.contains(where: { $0.id == entry.id }) { sender.discard(entry.id) }
        closed = true
        entries = []
        refused = [:]
        outputBytes = [:]
        current = 0
        return album
    }

    /// The line under a file's name (plan Decisions "preview sheet, file
    /// mode"): "PDF · 2.3 MB", its extension and size as figures; the size
    /// alone without an extension; the copy's size once it is made. Nil
    /// for other kinds, and when neither is known.
    func fileMeta(of item: PreviewItem, bundle: Bundle = .main, locale: Locale = .current) -> VideoMeta? {
        Self.fileMeta(of: item, bundle: bundle, locale: locale)
    }

    /// `fileMeta(of:bundle:locale:)`, for the card that draws it.
    nonisolated static func fileMeta(of item: PreviewItem, bundle: Bundle = .main,
                                     locale: Locale = .current) -> VideoMeta? {
        guard item.kind == .file else { return nil }
        var name = item.file?.name
        var bytes = item.file?.bytes
        if case .ready(.file(let file)) = item.state {
            name = file.fileName
            bytes = file.bytes
        }
        let figures = [FileType.extensionLabel(name), bytes.map { ByteText.size($0, bundle: bundle, locale: locale) }]
            .compactMap { $0 }
        guard !figures.isEmpty else { return nil }
        return VideoMeta(text: figures.joined(separator: " · "), figures: figures)
    }

    /// The name a file's card shows: its copy's once made, else its peek's;
    /// nil when it has none (the card then says "File").
    nonisolated static func fileName(of item: PreviewItem) -> String? {
        if case .ready(.file(let file)) = item.state { return file.fileName }
        return item.file?.name
    }

    /// The line under a video shown large (plan Decisions "preview sheet
    /// for a video"): "1:42 · about 12 MB once compressed" from its probe,
    /// "1:42 · 12 MB" once compressed, the duration alone once failed; nil
    /// for a photo and for a video not probed yet.
    func meta(of item: PreviewItem, bundle: Bundle = .main, locale: Locale = .current) -> String? {
        videoMeta(of: item, bundle: bundle, locale: locale)?.text
    }

    /// The meta line and its figures (the duration, the size), which the
    /// sheet sets in Fira while the words stay in the sans role (C-D-T8).
    func videoMeta(of item: PreviewItem, bundle: Bundle = .main, locale: Locale = .current) -> VideoMeta? {
        guard item.kind == .video else { return nil }
        switch item.state {
        case .ready(.video(let video)):
            let clock = DurationText.clock(ms: video.durationMs)
            guard let bytes = outputSize(of: item.id, at: video.url) else { return VideoMeta(text: clock, figures: [clock]) }
            let size = ByteText.size(bytes, bundle: bundle, locale: locale)
            return VideoMeta(text: "\(clock) · \(size)", figures: [clock, size])
        case .preparing:
            guard let probe = item.probe else { return nil }
            let clock = DurationText.clock(ms: probe.durationMs)
            let size = ByteText.size(probe.estimatedBytes, bundle: bundle, locale: locale)
            return VideoMeta(text: String(localized: "\(clock) · about \(size) once compressed", bundle: bundle,
                                          locale: locale),
                             figures: [clock, size])
        case .ready(.photo), .ready(.voice), .ready(.file), .failed:
            return item.probe.map {
                let clock = DurationText.clock(ms: $0.durationMs)
                return VideoMeta(text: clock, figures: [clock])
            }
        }
    }

    /// The compressed file of video `id`, its size kept once read.
    private func outputSize(of id: UUID, at url: URL) -> UInt64? {
        if let bytes = outputBytes[id] { return bytes }
        guard let size = (try? FileManager.default.attributesOfItem(atPath: url.path))?[.size] as? NSNumber
        else { return nil }
        outputBytes[id] = size.uint64Value
        return size.uint64Value
    }

    /// The file's pixel size as shown, orientation applied (5 to 8 turn it a
    /// quarter); zero when ImageIO cannot read it (its preparation fails).
    nonisolated static func pixelSize(of url: URL) -> CGSize {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary),
              CGImageSourceGetCount(source) > 0,
              let properties = CGImageSourceCopyPropertiesAtIndex(source, CGImageSourceGetPrimaryImageIndex(source), nil)
                as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.doubleValue,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.doubleValue
        else { return .zero }
        let orientation = (properties[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
        return (5...8).contains(orientation) ? CGSize(width: height, height: width) : CGSize(width: width, height: height)
    }
}
