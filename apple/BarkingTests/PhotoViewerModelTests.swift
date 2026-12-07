import XCTest
@testable import Barking
@testable import BarkingKit

/// The full screen viewer's rules (spec partie H "Plein écran", plan
/// Decisions "viewer zoom"): which items it pages through, when its bars
/// hide, when a swipe down closes it, what an ephemeral allows.
@MainActor
final class PhotoViewerModelTests: XCTestCase {
    private func info(_ index: UInt8, _ phase: AttachmentPhase, path: String? = nil,
                      mime: String = "image/jpeg") -> AttachmentInfo {
        AttachmentInfo(index: index, kind: .photo, rawKind: 1, phase: phase, size: 1 << 20, doneBytes: 0,
                       mime: mime, width: 400, height: 300, durationMs: nil, waveform: nil,
                       fileName: nil, blurhash: nil, path: path, holders: 3, expiresAt: 0, erasedAt: nil,
                       originalBytes: nil, stripped: 0, auto: false, asksLeft: 3)
    }

    private func item(_ attachments: [AttachmentInfo], ttl: UInt32? = nil) -> ConversationModel.Item {
        var item = ConversationModel.Item(id: 7, outgoing: false, text: "", at: Date(timeIntervalSince1970: 1_000),
                                          attachments: attachments)
        item.ttl = ttl
        return item
    }

    private func album(_ count: Int, ttl: UInt32? = nil) -> ConversationModel.Item {
        item((0..<count).map { info(UInt8($0), .ready, path: "/p/\($0).jpg") }, ttl: ttl)
    }

    func testPagesAreReadyItemsInOrder() {
        let item = item([info(0, .ready, path: "/p/a.jpg"), info(1, .toDownload),
                         info(2, .ready, path: "/p/c.gif", mime: "image/gif")])
        let model = PhotoViewerModel(item: item, start: 2, senderName: "Ana")
        XCTAssertEqual(model.pages.map(\.index), [0, 2])
        XCTAssertEqual(model.pages.map(\.path), ["/p/a.jpg", "/p/c.gif"])
        XCTAssertEqual(model.pages.map(\.messageId), [7, 7])
        XCTAssertEqual(model.pages[1].mime, "image/gif")
        XCTAssertEqual(model.current, 1, "the third item is the second page")
        XCTAssertEqual(PhotoViewerModel(item: item, start: 0, senderName: "Ana").current, 0)
        XCTAssertEqual(model.sender, "Ana")
        XCTAssertEqual(model.date, Date(timeIntervalSince1970: 1_000))
        // An unavailable item keeps no file to show.
        let gone = self.item([info(0, .unavailable, path: "/p/a.jpg"), info(1, .ready, path: "/p/b.jpg")])
        XCTAssertEqual(PhotoViewerModel(item: gone, start: 1, senderName: "Ana").pages.map(\.index), [1])
    }

    /// Under VoiceOver the bars never hide: no control is ever out of reach.
    func testBarsStayUnderVoiceOver() {
        let model = PhotoViewerModel(item: album(3), start: 0, senderName: "Ana")
        XCTAssertFalse(model.barsHidden)
        model.toggleBars(voiceOver: true)
        XCTAssertFalse(model.barsHidden)
        model.toggleBars(voiceOver: false)
        XCTAssertTrue(model.barsHidden)
        model.toggleBars(voiceOver: false)
        XCTAssertFalse(model.barsHidden)
    }

    func testDismissRules() {
        let model = PhotoViewerModel(item: album(1), start: 0, senderName: "Ana")
        XCTAssertTrue(model.shouldDismiss(translation: 130, velocity: 0, zoomed: false))
        XCTAssertTrue(model.shouldDismiss(translation: 60, velocity: 900, zoomed: false))
        XCTAssertFalse(model.shouldDismiss(translation: 200, velocity: 0, zoomed: true), "zoomed: a pan")
        XCTAssertFalse(model.shouldDismiss(translation: 100, velocity: 500, zoomed: false))
        XCTAssertEqual(model.dismissOpacity(translation: 150), 0.5, accuracy: 0.0001)
        XCTAssertEqual(model.dismissOpacity(translation: 0), 1)
        XCTAssertEqual(model.dismissOpacity(translation: 900), 0.4, accuracy: 0.0001, "never below 0.4")
        XCTAssertEqual(model.dismissOpacity(translation: -80), 1, "a drag upward does not fade")
    }

    /// Decided at the first move and kept: a sideways drag never becomes a
    /// pull, and a pinch or a zoom ends a pull for good.
    func testDragKindIsLockedAtItsFirstMove() {
        typealias M = PhotoViewerModel
        XCTAssertEqual(M.drag(.undecided, translation: CGSize(width: 3, height: 20), blocked: false), .pull)
        XCTAssertEqual(M.drag(.undecided, translation: CGSize(width: 20, height: 5), blocked: false), .other)
        XCTAssertEqual(M.drag(.undecided, translation: CGSize(width: 0, height: -20), blocked: false), .other,
                       "upward")
        XCTAssertEqual(M.drag(.other, translation: CGSize(width: 0, height: 200), blocked: false), .other,
                       "started sideways: never a pull")
        XCTAssertEqual(M.drag(.pull, translation: CGSize(width: 80, height: 40), blocked: false), .pull,
                       "a pull stays one when it drifts sideways")
        XCTAssertEqual(M.drag(.pull, translation: CGSize(width: 0, height: 60), blocked: true), .other,
                       "a pinch began: the pull ends")
        XCTAssertEqual(M.drag(.undecided, translation: CGSize(width: 0, height: 60), blocked: true), .other)
    }

    /// Plan Decisions: the copy would outlive the erasure.
    func testEphemeralCannotSaveOrShare() {
        let ephemeral = PhotoViewerModel(item: album(2, ttl: 3600), start: 0, senderName: "Ana")
        XCTAssertTrue(ephemeral.ephemeral)
        XCTAssertFalse(ephemeral.canSave)
        XCTAssertFalse(ephemeral.canShare)
        let plain = PhotoViewerModel(item: album(2), start: 0, senderName: "Ana")
        XCTAssertFalse(plain.ephemeral)
        XCTAssertTrue(plain.canSave)
        XCTAssertTrue(plain.canShare)
    }

    func testTitle() {
        let model = PhotoViewerModel(item: album(5), start: 1, senderName: "Ana")
        model.language = (Bundle.strings(for: Locale(identifier: "en")), Locale(identifier: "en"))
        XCTAssertEqual(model.title, "2 of 5")
        model.language = (Bundle.strings(for: Locale(identifier: "fr")), Locale(identifier: "fr"))
        XCTAssertEqual(model.title, "2 sur 5")
        XCTAssertEqual(PhotoViewerModel(item: album(1), start: 0, senderName: "Ana").title, "", "one photo: no count")
    }

    /// "Photo 2 of 5", one photo "Photo"; paging stays within the album.
    func testPagingAndSpokenLabel() {
        let model = PhotoViewerModel(item: album(3), start: 2, senderName: "Ana")
        model.language = (Bundle.strings(for: Locale(identifier: "fr")), Locale(identifier: "fr"))
        XCTAssertEqual(model.spokenLabel(page: 1), "Photo 2 sur 3")
        model.next()
        XCTAssertEqual(model.current, 2, "the last page stays")
        model.previous()
        model.previous()
        model.previous()
        XCTAssertEqual(model.current, 0, "the first page stays")
        XCTAssertTrue(model.isNear(1))
        XCTAssertFalse(model.isNear(2), "decoded only on screen and next to it")
        let one = PhotoViewerModel(item: album(1), start: 0, senderName: "Ana")
        one.language = (Bundle.strings(for: Locale(identifier: "fr")), Locale(identifier: "fr"))
        XCTAssertEqual(one.spokenLabel(page: 0), "Photo")
    }

    /// The shared copy's name (plan Decisions "share"): POSIX digits, no colon.
    func testExportName() {
        let date = Date(timeIntervalSince1970: 1_796_652_189)
        XCTAssertEqual(ExportedPhoto.fileName(mime: "image/jpeg", date: date, timeZone: TimeZone(identifier: "UTC")!),
                       "Barking 2026-12-07 14.03.09.jpg")
        XCTAssertEqual(ExportedPhoto.fileName(mime: "image/gif", date: date, timeZone: TimeZone(identifier: "UTC")!),
                       "Barking 2026-12-07 14.03.09.gif")
    }
}
