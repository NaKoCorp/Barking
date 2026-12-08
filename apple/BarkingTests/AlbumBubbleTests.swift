import XCTest
@testable import Barking
@testable import BarkingKit

/// What an album's bubble does on a tap, on VoiceOver's double-tap and in
/// its actions, phase by phase; how large a cell's photo is decoded; what
/// VoiceOver says of it.
final class AlbumBubbleTests: XCTestCase {
    private func item(_ phase: AttachmentPhase, path: String? = nil) -> AttachmentInfo {
        AttachmentInfo(index: 0, kind: .photo, rawKind: 1, phase: phase, size: 1 << 20, doneBytes: 0,
                       mime: "image/jpeg", width: 400, height: 300, durationMs: nil, waveform: nil,
                       fileName: nil, blurhash: nil, path: path, holders: 3, expiresAt: 0, erasedAt: nil,
                       originalBytes: nil, stripped: 0, auto: false, asksLeft: 3)
    }

    private let every: [AlbumPhase] = [.preparing, .uploading(done: 1, total: 2), .downloading(done: 1, total: 2),
                                       .failed, .toDownload(total: 2), .expired(asksLeft: 2), .expired(asksLeft: 0),
                                       .ready, .unavailable]

    func testTapAction() {
        let expected: [AlbumAction?] = [nil, nil, nil, .retry, .download, .askAgain, nil, nil, nil]
        XCTAssertEqual(every.map { AlbumBubble.tapAction($0, askOutcome: nil) }, expected)
        XCTAssertNil(AlbumBubble.tapAction(.expired(asksLeft: 2), askOutcome: .tooSoon), "asked already")
    }

    func testActions() {
        let expected: [[AlbumAction]] = [[], [.cancel], [.cancel], [.retry], [.download], [.askAgain], [], [], []]
        XCTAssertEqual(every.map { AlbumBubble.actions($0, askOutcome: nil) }, expected)
        XCTAssertEqual(AlbumBubble.actions(.expired(asksLeft: 2), askOutcome: .sent), [])
    }

    /// Never a cancel: a running transfer stops only by its named action.
    func testDoubleTapNeverCancels() {
        let ready = [item(.ready), item(.ready, path: "/p/b.jpg")]
        let expected: [AlbumBubble.DoubleTap?] = [nil, nil, nil, .retry, .download, .askAgain, nil, .open(1), nil]
        XCTAssertEqual(every.map { AlbumBubble.doubleTap(items: ready, preparing: nil, phase: $0, askOutcome: nil) },
                       expected)
        XCTAssertNil(AlbumBubble.doubleTap(items: [item(.ready)], preparing: nil, phase: .ready, askOutcome: nil),
                     "no photo here to open")
        XCTAssertEqual(AlbumBubble.DoubleTap.download.action, .download)
        XCTAssertNil(AlbumBubble.DoubleTap.open(0).action)
    }

    /// The long side needed to cover the cell, in pixels, within 2048.
    func testCellPixels() {
        // A 4:3 photo in a 100 pt square at 3x: 100 pt tall, 133.3 wide.
        XCTAssertEqual(AlbumBubble.cellPixels(ratio: 4.0 / 3, cell: CGSize(width: 100, height: 100), scale: 3), 400)
        // A portrait 3:4 in the same square: 133.3 pt tall.
        XCTAssertEqual(AlbumBubble.cellPixels(ratio: 0.75, cell: CGSize(width: 100, height: 100), scale: 3), 400)
        // A panorama 4:1 in a wide cell: 280 x 140 covers at 140 tall, 560 wide.
        XCTAssertEqual(AlbumBubble.cellPixels(ratio: 4, cell: CGSize(width: 280, height: 140), scale: 3), 1680)
        XCTAssertEqual(AlbumBubble.cellPixels(ratio: 8, cell: CGSize(width: 280, height: 140), scale: 3), 2048)
        XCTAssertEqual(AlbumBubble.cellPixels(ratio: 1, cell: .zero, scale: 3), 0, "not laid out yet")
        XCTAssertEqual(AlbumBubble.cellPixels(ratio: .nan, cell: CGSize(width: 10, height: 10), scale: 3), 0)
    }

    @MainActor
    func testSpokenAlbum() {
        let en = Locale(identifier: "en")
        let strings = Bundle.strings(for: en)
        let mine = ConversationModel.Item(id: 1, outgoing: true, text: "Plage", at: .now,
                                          attachments: [item(.sent), item(.sent)])
        XCTAssertEqual(ConversationView.spokenAlbum(mine, bundle: strings, locale: en), "2 photos, sent, Plage")
        let preparing = ConversationModel.Item(
            id: -1, outgoing: true, text: "Plage", at: .now,
            preparing: [LocalPhoto(id: UUID(), width: 4, height: 3, blurhash: nil),
                        LocalPhoto(id: UUID(), width: 3, height: 4, blurhash: nil)])
        XCTAssertEqual(ConversationView.spokenAlbum(preparing, bundle: strings, locale: en), "2 photos, preparing, Plage")
        let one = ConversationModel.Item(id: -2, outgoing: true, text: "", at: .now,
                                         preparing: [LocalPhoto(id: UUID(), width: 4, height: 3, blurhash: nil)])
        XCTAssertEqual(ConversationView.spokenAlbum(one, bundle: strings, locale: en), "Photo, preparing")
        XCTAssertNil(ConversationView.spokenAlbum(ConversationModel.Item(id: 3, outgoing: false, text: "hi", at: .now)))
    }

    /// My album still uploading has no delivery record yet: it is not said
    /// "Sent from another of your devices", only its time; one synced from
    /// another device (to download) still is.
    @MainActor
    func testSpokenAlbumNotUploadedIsNotSentElsewhere() {
        let en = Locale(identifier: "en")
        let strings = Bundle.strings(for: en)
        let utc = TimeZone(identifier: "UTC")!
        let at = Date(timeIntervalSince1970: 1_700_000_000)
        let time = at.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: en, timeZone: utc))
        let elsewhere = BubbleMeta.sentElsewhere(bundle: strings, locale: en)
        func spoken(_ item: ConversationModel.Item) -> String {
            ConversationView.spoken(item, now: at, bundle: strings, locale: en, timeZone: utc)
        }
        let uploading = ConversationModel.Item(id: 1, outgoing: true, text: "Plage", at: at,
                                               attachments: [item(.uploading, path: "/p/a.jpg")])
        XCTAssertEqual(spoken(uploading), time)
        let failedUpload = ConversationModel.Item(id: 2, outgoing: true, text: "", at: at,
                                                  attachments: [item(.failed, path: "/p/a.jpg")])
        XCTAssertEqual(spoken(failedUpload), time)
        let preparing = ConversationModel.Item(id: -1, outgoing: true, text: "", at: at,
                                               preparing: [LocalPhoto(id: UUID(), width: 4, height: 3, blurhash: nil)])
        XCTAssertEqual(spoken(preparing), time)
        let synced = ConversationModel.Item(id: 3, outgoing: true, text: "", at: at, attachments: [item(.toDownload)])
        XCTAssertEqual(spoken(synced), elsewhere)
        let failedDownload = ConversationModel.Item(id: 4, outgoing: true, text: "", at: at, attachments: [item(.failed)])
        XCTAssertEqual(spoken(failedDownload), elsewhere)
    }

    /// Deleting my album before it went (preparing, uploading, an upload
    /// that failed with my file here) asks as for a message still on this
    /// iPhone, never "sent from another of your devices"; one synced from
    /// another device still is.
    @MainActor
    func testDeleteConfirmationOfAnAlbumNotSentYet() {
        let at = Date(timeIntervalSince1970: 1_700_000_000)
        let uploading = ConversationModel.Item(id: 1, outgoing: true, text: "Plage", at: at,
                                               attachments: [item(.uploading, path: "/p/a.jpg")])
        XCTAssertEqual(DeleteConfirmation(uploading), .pending)
        let failedUpload = ConversationModel.Item(id: 2, outgoing: true, text: "", at: at,
                                                  attachments: [item(.failed, path: "/p/a.jpg")])
        XCTAssertEqual(DeleteConfirmation(failedUpload), .pending)
        let preparing = ConversationModel.Item(id: -1, outgoing: true, text: "", at: at,
                                               preparing: [LocalPhoto(id: UUID(), width: 4, height: 3, blurhash: nil)])
        XCTAssertEqual(DeleteConfirmation(preparing), .pending)
        let synced = ConversationModel.Item(id: 3, outgoing: true, text: "", at: at, attachments: [item(.toDownload)])
        XCTAssertEqual(DeleteConfirmation(synced), .sentElsewhere)
        let theirs = ConversationModel.Item(id: 4, outgoing: false, text: "", at: at, attachments: [item(.ready)])
        XCTAssertEqual(DeleteConfirmation(theirs), .receivedMessage)
    }
}
