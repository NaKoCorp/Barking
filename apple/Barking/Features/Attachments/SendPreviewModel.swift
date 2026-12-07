import BarkingKit
import CoreGraphics
import Foundation
import ImageIO
import Observation
import UIKit

/// The preview sheet before an album is sent (spec partie H "Écran d'aperçu
/// avant envoi"): the photos chosen, in order, up to `maxItems`, the one
/// shown large, the caption. It prepares nothing itself: each photo goes to
/// `AttachmentSender` as it is added, and its state is read from there.
@MainActor @Observable
final class SendPreviewModel {
    /// Photos in one send (`MAX_ALBUM`).
    static let maxItems = 10

    private let sender: AttachmentSender
    /// The photos added, in order: their ids in the sender, kinds, source
    /// sizes and files.
    private var entries: [(id: UUID, kind: AttachmentKind, size: CGSize, source: URL?)] = []
    /// The photo shown large: an index into `items`.
    var current = 0
    var caption = ""
    /// Some photos picked could not be handed over by the system.
    var someNotLoaded = false
    /// Sent or given up: nothing more is added (a pick still loading
    /// gives its files up).
    private(set) var closed = false

    init(sender: AttachmentSender) {
        self.sender = sender
    }

    /// The photos, each with its preparation as the sender has it.
    var items: [PreviewItem] {
        entries.map {
            PreviewItem(id: $0.id, kind: $0.kind, size: $0.size, source: $0.source,
                        state: sender.state(of: $0.id) ?? .failed(.unreadable($0.kind)), probe: sender.probe(of: $0.id))
        }
    }

    var remaining: Int { Self.maxItems - entries.count }
    var canAdd: Bool { remaining > 0 }
    var captionBytes: Int { caption.utf8.count }
    var showsCounter: Bool { captionBytes >= ConversationModel.counterFrom }
    /// One photo at least that can go, and a caption that fits.
    var canSend: Bool {
        items.contains { !$0.state.isFailed } && captionBytes <= ConversationModel.maxBytes
    }

    /// Adds picked files, in order, as many as there is room for; a file
    /// past the limit is given up at once.
    func add(_ files: [URL]) {
        let first = entries.count
        for file in files {
            guard canAdd, !closed else {
                AttachmentSender.removePickedCopy(.file(file))
                continue
            }
            append(.file(file), size: Self.pixelSize(of: file))
        }
        show(from: first)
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

    private func append(_ source: PreviewSource, size: CGSize) {
        let id = UUID()
        entries.append((id, source.kind, size, source.url))
        sender.enqueue(source, id: id, size: size)
    }

    /// The first photo just added is the one shown.
    private func show(from first: Int) {
        if first < entries.count { current = first }
    }

    /// Takes photo `id` out; the one shown before it is shown if it was the
    /// current one.
    func remove(_ id: UUID) {
        guard let index = entries.firstIndex(where: { $0.id == id }) else { return }
        entries.remove(at: index)
        sender.discard(id)
        if index < current || (index == current && current > 0) { current -= 1 }
        current = min(max(0, current), max(0, entries.count - 1))
    }

    /// The sheet closed without sending: every photo is given up.
    func discardAll() {
        closed = true
        for entry in entries { sender.discard(entry.id) }
        entries = []
        current = 0
    }

    /// Hands the album over for `AttachmentSender.send`: the photos that did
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
        current = 0
        return album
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
