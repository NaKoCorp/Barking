import BarkingKit
import Foundation
import Observation

/// The full screen viewer of an album (spec partie H "Plein écran", plan
/// Decisions "viewer zoom"): the photos it pages through, the page shown,
/// whether its bars are hidden, when a swipe down closes it. Built from the
/// message as it was when a photo was tapped.
@MainActor @Observable
final class PhotoViewerModel: Identifiable {
    /// One photo whose file is here.
    struct Page: Equatable, Identifiable {
        let id: String
        let messageId: Int64
        /// Position in the album: the `index` of the calls on it.
        let index: UInt8
        let path: String
        let mime: String
        let width: UInt16
        let height: UInt16

        var animated: Bool { mime == "image/gif" }
    }

    /// The message shown: its details, its reply.
    let messageId: Int64
    /// The message's photos with a file (`Ready`, or mine kept), in album order.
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
            guard info.kind == .photo, info.phase != .unavailable, let path = info.path else { continue }
            if position <= start { startPage = pages.count }
            pages.append(Page(id: "\(item.id)-\(info.index)", messageId: item.id, index: info.index, path: path,
                              mime: info.mime, width: info.width, height: info.height))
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

    /// What VoiceOver says of a page: "Photo 2 of 5", or "Photo" alone.
    func spokenLabel(page: Int) -> String {
        guard pages.count > 1 else { return String(localized: "Photo", bundle: language.bundle, locale: language.locale) }
        return String(localized: "Photo \(page + 1) of \(pages.count)", bundle: language.bundle,
                      locale: language.locale)
    }

    func next() { current = min(current + 1, max(pages.count - 1, 0)) }
    func previous() { current = max(current - 1, 0) }

    /// The page is on screen or next to it: only these are decoded.
    func isNear(_ page: Int) -> Bool { abs(page - current) <= 1 }
}
