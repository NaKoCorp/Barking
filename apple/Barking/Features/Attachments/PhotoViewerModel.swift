import BarkingKit
import Foundation
import Observation

/// The full screen viewer of an album (spec partie H "Plein écran", plan
/// Decisions "viewer zoom"): the photos and videos it pages through, the page shown,
/// whether its bars are hidden, when a swipe down closes it. Built from the
/// message as it was when a photo was tapped.
@MainActor @Observable
final class PhotoViewerModel: Identifiable {
    /// One photo or video whose file is here.
    struct Page: Equatable, Identifiable {
        let id: String
        let messageId: Int64
        /// Position in the album: the `index` of the calls on it.
        let index: UInt8
        /// The complete file (a `path`, never a received head).
        let path: String
        /// Allowlisted: `image/jpeg`, `image/gif`, `video/mp4` or
        /// `video/quicktime`, whatever the message said.
        let mime: String
        let width: UInt16
        let height: UInt16
        /// `.photo` or `.video`.
        let kind: AttachmentKind
        /// A video's length, for its page.
        let durationMs: UInt32?

        var animated: Bool { mime == "image/gif" }

        /// What a received MIME is saved, shared and played as: a video's
        /// through `VideoPoster`'s allowlist (else `video/mp4`), a photo's
        /// a GIF or else a JPEG (what `PhotoPreparer` makes).
        static func mime(_ mime: String, kind: AttachmentKind) -> String {
            if kind == .video { return VideoPoster.mimes.contains(mime) ? mime : "video/mp4" }
            return mime == "image/gif" ? mime : "image/jpeg"
        }
    }

    /// The message shown: its details, its reply.
    let messageId: Int64
    /// The message's photos and videos with a file (`Ready`, or mine kept),
    /// in album order.
    let pages: [Page]
    /// The page shown.
    var current: Int
    /// The bars were hidden by a tap (never under VoiceOver).
    var barsHidden = false
    /// Who sent it: the contact's name, or "You".
    let sender: String
    let date: Date
    /// A disappearing message: neither saved nor shared.
    let ephemeral: Bool
    /// The app's language, for the count and the spoken labels.
    var language: (bundle: Bundle, locale: Locale) = (.main, .current)

    /// A swipe down closes past this many points, or this fast (points per second).
    static let dismissDistance: CGFloat = 120
    static let dismissVelocity: CGFloat = 800

    /// `start`: the tapped item's position in `item.attachments`.
    init(item: ConversationModel.Item, start: Int, senderName: String) {
        var pages: [Page] = []
        var startPage = 0
        for (position, info) in item.attachments.enumerated() {
            // As a cell that opens (`AlbumBubble.CellContent.opens`).
            guard let kind = info.kind, kind == .photo || kind == .video, info.phase != .unavailable,
                  let path = info.path else { continue }
            if position <= start { startPage = pages.count }
            pages.append(Page(id: "\(item.id)-\(info.index)", messageId: item.id, index: info.index, path: path,
                              mime: Page.mime(info.mime, kind: kind), width: info.width, height: info.height,
                              kind: kind, durationMs: kind == .video ? info.durationMs : nil))
        }
        messageId = item.id
        self.pages = pages
        current = startPage
        sender = senderName
        date = item.at
        ephemeral = item.ttl != nil
    }

    /// A single tap: the bars hide or come back; under VoiceOver they stay.
    func toggleBars(voiceOver: Bool) {
        guard !voiceOver else { return }
        barsHidden.toggle()
    }

    /// The black behind a page pulled down by `translation` points: from 1
    /// to 0.4 at 180 points.
    func dismissOpacity(translation: CGFloat) -> Double {
        1 - Double(min(max(translation, 0) / 300, 0.6))
    }

    /// A swipe down released: it closes the viewer when far or fast enough,
    /// never while zoomed (the drag then pans the photo).
    func shouldDismiss(translation: CGFloat, velocity: CGFloat, zoomed: Bool) -> Bool {
        !zoomed && (translation > Self.dismissDistance || velocity > Self.dismissVelocity)
    }

    /// What one drag on the pages is, decided at its first move and kept
    /// to its end: a pull down (the swipe to close), or anything else
    /// (paging, a pinch, a pan of a zoomed photo).
    enum Drag: Equatable {
        case undecided, pull, other
    }

    /// The drag's kind after a move to `translation`. Mostly vertical and
    /// downward at its first move: a pull; else never one. `blocked` (the
    /// photo zoomed or being pinched) ends a pull for good.
    nonisolated static func drag(_ kind: Drag, translation: CGSize, blocked: Bool) -> Drag {
        if blocked { return .other }
        guard kind == .undecided else { return kind }
        let down = translation.height
        return down > 0 && abs(down) > abs(translation.width) ? .pull : .other
    }

    /// Plan Decisions: an ephemeral's copy would outlive its erasure.
    var canSave: Bool { !ephemeral }
    var canShare: Bool { !ephemeral }

    /// "2 of 5" over an album; empty for a single photo.
    var title: String {
        guard pages.count > 1 else { return "" }
        return String(localized: "\(current + 1) of \(pages.count)", bundle: language.bundle,
                      locale: language.locale)
    }

    /// What VoiceOver says of a page: "Photo 2 of 5", "Video 2 of 5", or
    /// "Photo" or "Video" alone.
    func spokenLabel(page: Int) -> String {
        let video = pages.indices.contains(page) && pages[page].kind == .video
        guard pages.count > 1 else {
            guard video else { return String(localized: "Photo", bundle: language.bundle, locale: language.locale) }
            // The kit's word, as the bubble's tile and the notification say it.
            return AttachmentKind.video.oneItemName(locale: language.locale)
        }
        return video
            ? String(localized: "Video \(page + 1) of \(pages.count)", bundle: language.bundle, locale: language.locale)
            : String(localized: "Photo \(page + 1) of \(pages.count)", bundle: language.bundle, locale: language.locale)
    }

    /// The VoiceOver action that turns `step` pages from `page`, named
    /// after the page it lands on ("Next video", "Previous photo"); nil
    /// past either end.
    func turnName(from page: Int, by step: Int) -> String? {
        let target = page + step
        guard step != 0, pages.indices.contains(target) else { return nil }
        let (bundle, locale) = language
        return switch (pages[target].kind == .video, step > 0) {
        case (true, true): String(localized: "Next video", bundle: bundle, locale: locale)
        case (true, false): String(localized: "Previous video", bundle: bundle, locale: locale)
        case (false, true): String(localized: "Next photo", bundle: bundle, locale: locale)
        case (false, false): String(localized: "Previous photo", bundle: bundle, locale: locale)
        }
    }

    func next() { current = min(current + 1, max(pages.count - 1, 0)) }
    func previous() { current = max(current - 1, 0) }

    /// The page is on screen or next to it: only these are decoded.
    func isNear(_ page: Int) -> Bool { abs(page - current) <= 1 }
}
