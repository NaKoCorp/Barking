import BarkingKit
import Foundation

/// The one state an album's bubble shows (plan, Decisions "one transfer
/// overlay per album"), whatever its items' own phases are.
enum AlbumPhase: Equatable {
    /// My album before the core has it, or a shared album the app has not
    /// prepared yet (an item `.preparing`, partie G); `progress` is its
    /// videos' compression (nil when no video weighs).
    case preparing(progress: Double?)
    case uploading(done: UInt64, total: UInt64)
    case downloading(done: UInt64, total: UInt64)
    case failed
    case toDownload(total: UInt64)
    case expired(asksLeft: UInt8)
    case ready
    /// Every item is gone: one unavailable item among others is a dimmed
    /// cell, not an album state.
    case unavailable

    /// Precedence: preparing (mine, or any item `.preparing`), uploading, downloading, failed, toDownload,
    /// expired, ready, unavailable (all items). `Sent` counts as ready; the
    /// totals sum the items in the winning phase.
    static func of(_ items: [AttachmentInfo], preparing: Bool) -> AlbumPhase {
        if preparing { return .preparing(progress: nil) }
        func with(_ phases: AttachmentPhase...) -> [AttachmentInfo] { items.filter { phases.contains($0.phase) } }
        if !with(.preparing).isEmpty { return .preparing(progress: nil) }
        let uploading = with(.uploading)
        if !uploading.isEmpty { return .uploading(done: sum(uploading, \.doneBytes), total: sum(uploading, \.size)) }
        let downloading = with(.downloading)
        if !downloading.isEmpty { return .downloading(done: sum(downloading, \.doneBytes), total: sum(downloading, \.size)) }
        if !with(.failed).isEmpty { return .failed }
        let toDownload = with(.toDownload)
        if !toDownload.isEmpty { return .toDownload(total: sum(toDownload, \.size)) }
        let expired = with(.expired)
        if !expired.isEmpty { return .expired(asksLeft: expired.map(\.asksLeft).min() ?? 0) }
        if items.isEmpty || !with(.ready, .sent).isEmpty { return .ready }
        return .unavailable
    }

    /// My album while its items are prepared (plan, Decisions "compression
    /// progress and cancel"): the progress weighted by duration over its
    /// videos. A video without a progress failed and is left out; photos
    /// never weigh. No video weighs: no progress.
    static func preparing(_ items: [LocalItem]) -> AlbumPhase {
        let weighing = items.compactMap { item -> (weight: Double, progress: Double)? in
            guard item.kind == .video, let progress = item.progress else { return nil }
            // A video of no length still counts, as the least.
            return (Double(max(item.durationMs ?? 0, 1)), progress)
        }
        guard !weighing.isEmpty else { return .preparing(progress: nil) }
        let total = weighing.reduce(0) { $0 + $1.weight }
        let done = weighing.reduce(0) { $0 + $1.weight * min(max($1.progress, 0), 1) }
        return .preparing(progress: done / total)
    }

    private static func sum(_ items: [AttachmentInfo], _ value: KeyPath<AttachmentInfo, UInt64>) -> UInt64 {
        items.reduce(0) { $0 + $1[keyPath: value] }
    }

    /// The overlay's state can still change by itself: the conversation
    /// reloads these albums on a transfers change.
    var moves: Bool {
        switch self {
        case .preparing, .uploading, .downloading, .toDownload: true
        case .failed, .expired, .ready, .unavailable: false
        }
    }

    /// The overlay's text; nil when the photos show (`ready`).
    func label(bundle: Bundle = .main, locale: Locale = .current) -> String? {
        switch self {
        case .preparing(nil): String(localized: "Preparing", bundle: bundle, locale: locale)
        case .preparing(let progress?):
            String(localized: "Preparing · \(DurationText.percent(progress, locale: locale))", bundle: bundle, locale: locale)
        case .uploading(let done, let total), .downloading(let done, let total):
            ByteText.progress(done: done, total: total, bundle: bundle, locale: locale)
        case .toDownload(let total):
            String(localized: "Tap to download · \(ByteText.size(total, bundle: bundle, locale: locale))",
                   bundle: bundle, locale: locale)
        case .failed: String(localized: "Retry", bundle: bundle, locale: locale)
        case .expired: String(localized: "Expired", bundle: bundle, locale: locale)
        case .unavailable: String(localized: "No longer available", bundle: bundle, locale: locale)
        case .ready: nil
        }
    }

    /// My album's items not sent yet: one queued (`.preparing`), one uploading, or one whose upload
    /// failed while my file is still here. The core records the delivery
    /// when it seals the album, so until then there is none (the bubble's
    /// meta, the delete confirmation and the message sheet ask this).
    static func awaitsUpload(_ items: [AttachmentInfo]) -> Bool {
        items.contains { $0.phase == .preparing || $0.phase == .uploading || ($0.phase == .failed && $0.path != nil) }
    }

    /// A shared album the app has not prepared yet (partie G): an item
    /// `.preparing`. Its "Préparation" offers the album's cancel (C-T10),
    /// which erases its message; my own album of photos being prepared
    /// offers none.
    static func queued(_ items: [AttachmentInfo]) -> Bool {
        items.contains { $0.phase == .preparing }
    }

    /// An unavailable item among others stays in the grid, dimmed.
    static func cellDimmed(_ info: AttachmentInfo, in phase: AlbumPhase) -> Bool {
        info.phase == .unavailable && phase != .unavailable
    }

    /// What VoiceOver says of the bubble (H-V13): the kind, then for one
    /// item a video's duration and its size, for several their mix of
    /// photos and videos (when both are there) and their total size; then
    /// the state always, then the dimmed cells, then the caption. Sizes are
    /// spelled out (`ByteText.spoken`); an unknown size (0) is not said.
    /// My own album, its photos here, reads "sent", not "downloaded".
    static func spoken(_ items: [AttachmentInfo], phase: AlbumPhase, caption: String, outgoing: Bool = false,
                       bundle: Bundle = .main, locale: Locale = .current) -> String {
        var parts = [kinds(items, caption: "", locale: locale)]
        if items.count == 1, let only = items.first, only.kind == .video, let ms = only.durationMs {
            parts.append(DurationText.spoken(ms: ms, locale: locale))
        }
        // Photos and videos together are "items": French agrees with them.
        let mixed = Set(items.map { $0.kind ?? .file }).count > 1
        if mixed { parts.append(contentsOf: mix(items.map(\.kind), bundle: bundle, locale: locale)) }
        // What can still be had: an item no longer available is not counted.
        let total = items.filter { $0.phase != .unavailable }.reduce(UInt64(0)) { $0 + $1.size }
        if total > 0 { parts.append(ByteText.spoken(total, bundle: bundle, locale: locale)) }
        parts.append(state(phase, count: items.count, mixed: mixed, outgoing: outgoing, bundle: bundle, locale: locale))
        let dimmed = items.filter { cellDimmed($0, in: phase) }.count
        if dimmed > 0 { parts.append(String(localized: "\(dimmed) no longer available", bundle: bundle, locale: locale)) }
        if !caption.isEmpty { parts.append(caption) }
        return parts.joined(separator: ", ")
    }

    /// A mixed album's photos and videos, from its items' kinds: "2 photos",
    /// "1 vidéo".
    static func mix(_ kinds: [AttachmentKind?], bundle: Bundle, locale: Locale) -> [String] {
        let photos = kinds.filter { $0 == .photo }.count
        let videos = kinds.filter { $0 == .video }.count
        var parts: [String] = []
        if photos > 0 { parts.append(String(localized: "\(photos) photos", bundle: bundle, locale: locale)) }
        if videos > 0 { parts.append(String(localized: "\(videos) videos", bundle: bundle, locale: locale)) }
        return parts
    }

    private static func kinds(_ items: [AttachmentInfo], caption: String, locale: Locale) -> String {
        // A kind this version does not know reads as a file, as the chats list does.
        let all = items.map { $0.kind ?? .file }
        let preview = AttachmentPreview(kind: all.first ?? .file, count: UInt8(clamping: items.count),
                                        mixed: Set(all).count > 1)
        return NotificationContent.attachmentText(preview, caption: caption, bundle: NotificationContent.strings(for: locale))
    }

    /// The state as VoiceOver says it: "preparing, 42%", "sent", ….
    static func state(_ phase: AlbumPhase, count: Int, mixed: Bool, outgoing: Bool, bundle: Bundle,
                      locale: Locale) -> String {
        switch phase {
        case .preparing(nil): String(localized: "preparing", bundle: bundle, locale: locale)
        case .preparing(let progress?):
            String(localized: "preparing, \(DurationText.percent(progress, locale: locale))", bundle: bundle, locale: locale)
        case .uploading(let done, let total):
            String(localized: "uploading, \(ByteText.spokenProgress(done: done, total: total, bundle: bundle, locale: locale))",
                   bundle: bundle, locale: locale)
        case .downloading(let done, let total):
            String(localized: "downloading, \(ByteText.spokenProgress(done: done, total: total, bundle: bundle, locale: locale))",
                   bundle: bundle, locale: locale)
        case .failed: String(localized: "failed", bundle: bundle, locale: locale)
        case .toDownload: String(localized: "to download", bundle: bundle, locale: locale)
        case .expired where mixed: String(localized: "expired items (\(count))", bundle: bundle, locale: locale)
        case .expired: String(localized: "expired (\(count))", bundle: bundle, locale: locale)
        case .ready where outgoing && mixed: String(localized: "sent items (\(count))", bundle: bundle, locale: locale)
        case .ready where outgoing: String(localized: "sent (\(count))", bundle: bundle, locale: locale)
        case .ready where mixed: String(localized: "downloaded items (\(count))", bundle: bundle, locale: locale)
        case .ready: String(localized: "downloaded (\(count))", bundle: bundle, locale: locale)
        case .unavailable: String(localized: "no longer available", bundle: bundle, locale: locale)
        }
    }
}

extension AttachmentKind {
    /// One item of this kind in the kit's words ("Video", "Vidéo"), as the
    /// notification and the chats list say it.
    func oneItemName(locale: Locale) -> String {
        NotificationContent.attachmentText(AttachmentPreview(kind: self, count: 1, mixed: false), caption: "",
                                           bundle: NotificationContent.strings(for: locale))
    }
}
