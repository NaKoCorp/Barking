import SwiftUI
import XCTest
@testable import Barking
@testable import BarkingKit

/// What an album's bubble does on a tap, on VoiceOver's double-tap and in
/// its actions, phase by phase; how large a cell's photo is decoded; what
/// VoiceOver says of it.
@MainActor
final class AlbumBubbleTests: XCTestCase {
    private func item(_ phase: AttachmentPhase, path: String? = nil) -> AttachmentInfo {
        AttachmentInfo(index: 0, kind: .photo, rawKind: 1, phase: phase, size: 1 << 20, doneBytes: 0,
                       mime: "image/jpeg", width: 400, height: 300, durationMs: nil, waveform: nil,
                       fileName: nil, blurhash: nil, path: path, holders: 3, expiresAt: 0, erasedAt: nil,
                       originalBytes: nil, stripped: 0, auto: false, asksLeft: 3)
    }

    private func video(_ phase: AttachmentPhase, path: String? = nil, head: String? = nil) -> AttachmentInfo {
        var info = AttachmentInfo(index: 0, kind: .video, rawKind: 2, phase: phase, size: 9 << 20, doneBytes: 0,
                                  mime: "video/mp4", width: 1280, height: 720, durationMs: 62_000, waveform: nil,
                                  fileName: nil, blurhash: "LEHV6nWB2yk8pyo0adR*.7kCMdnj", path: path, holders: 3,
                                  expiresAt: 0, erasedAt: nil, originalBytes: nil, stripped: 0, auto: false,
                                  asksLeft: 3)
        info.headPath = head
        return info
    }

    private func localPhoto(_ width: UInt16, _ height: UInt16) -> LocalItem {
        LocalItem(id: UUID(), kind: .photo, width: width, height: height, blurhash: nil, durationMs: nil, progress: nil)
    }

    private let every: [AlbumPhase] = [.preparing(progress: nil), .uploading(done: 1, total: 2),
                                       .downloading(done: 1, total: 2), .failed, .toDownload(total: 2),
                                       .expired(asksLeft: 2), .expired(asksLeft: 0), .ready, .unavailable]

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

    func testSpokenAlbum() {
        let en = Locale(identifier: "en")
        let strings = Bundle.strings(for: en)
        let mine = ConversationModel.Item(id: 1, outgoing: true, text: "Plage", at: .now,
                                          attachments: [item(.sent), item(.sent)])
        XCTAssertEqual(ConversationView.spokenAlbum(mine, bundle: strings, locale: en),
                       "2 photos, 2.0 megabytes, sent, Plage")
        let preparing = ConversationModel.Item(
            id: -1, outgoing: true, text: "Plage", at: .now,
            preparing: [localPhoto(4, 3), localPhoto(3, 4)])
        XCTAssertEqual(ConversationView.spokenAlbum(preparing, bundle: strings, locale: en), "2 photos, preparing, Plage")
        let one = ConversationModel.Item(id: -2, outgoing: true, text: "", at: .now,
                                         preparing: [localPhoto(4, 3)])
        XCTAssertEqual(ConversationView.spokenAlbum(one, bundle: strings, locale: en), "Photo, preparing")
        XCTAssertNil(ConversationView.spokenAlbum(ConversationModel.Item(id: 3, outgoing: false, text: "hi", at: .now)))
    }

    /// My album still uploading has no delivery record yet: it is not said
    /// "Sent from another of your devices", only its time; one synced from
    /// another device (to download) still is.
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
                                               preparing: [localPhoto(4, 3)])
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
    func testDeleteConfirmationOfAnAlbumNotSentYet() {
        let at = Date(timeIntervalSince1970: 1_700_000_000)
        let uploading = ConversationModel.Item(id: 1, outgoing: true, text: "Plage", at: at,
                                               attachments: [item(.uploading, path: "/p/a.jpg")])
        XCTAssertEqual(DeleteConfirmation(uploading), .pending)
        let failedUpload = ConversationModel.Item(id: 2, outgoing: true, text: "", at: at,
                                                  attachments: [item(.failed, path: "/p/a.jpg")])
        XCTAssertEqual(DeleteConfirmation(failedUpload), .pending)
        let preparing = ConversationModel.Item(id: -1, outgoing: true, text: "", at: at,
                                               preparing: [localPhoto(4, 3)])
        XCTAssertEqual(DeleteConfirmation(preparing), .pending)
        let synced = ConversationModel.Item(id: 3, outgoing: true, text: "", at: at, attachments: [item(.toDownload)])
        XCTAssertEqual(DeleteConfirmation(synced), .sentElsewhere)
        let theirs = ConversationModel.Item(id: 4, outgoing: false, text: "", at: at, attachments: [item(.ready)])
        XCTAssertEqual(DeleteConfirmation(theirs), .receivedMessage)
    }

    // MARK: Video cells

    /// While it downloads, a video's poster comes from its head; it cannot
    /// open yet. Ready, it plays, and its load key changes even when the
    /// file is the same, so a poster that failed on the head is tried again.
    func testVideoCellPosterFromHeadThenPlaysOnceReady() throws {
        let downloading = AlbumBubble.cells(items: [video(.downloading, head: "/f/v")], preparing: nil,
                                            phase: .downloading(done: 1, total: 2))
        let head = try XCTUnwrap(downloading.first)
        XCTAssertEqual(head.posterPath, "/f/v")
        XCTAssertEqual(head.mime, "video/mp4")
        XCTAssertEqual(head.durationMs, 62_000)
        XCTAssertFalse(head.opens)
        XCTAssertFalse(head.plays)
        XCTAssertFalse(head.ready)
        let ready = try XCTUnwrap(AlbumBubble.cells(items: [video(.ready, path: "/f/v", head: nil)], preparing: nil,
                                                    phase: .ready).first)
        XCTAssertEqual(ready.posterPath, "/f/v")
        XCTAssertTrue(ready.opens)
        XCTAssertTrue(ready.plays)
        XCTAssertTrue(ready.ready)
        XCTAssertNotEqual(head.load(pixels: 300), ready.load(pixels: 300), "readiness is in the load key")
        XCTAssertEqual(ready.load(pixels: 300).path, "/f/v")
        XCTAssertEqual(AlbumBubble.doubleTap(items: [video(.ready, path: "/f/v")], preparing: nil, phase: .ready,
                                             askOutcome: nil), .play(0))
    }

    /// A shared item the app has not prepared yet (partie G): its picture
    /// comes from its source, 240 px at most, and it never opens (the
    /// source is not what will be sent).
    func testCorePreparingCellsShowTheSourceSmall() throws {
        let phase = AlbumPhase.of([item(.preparing, path: "/s/photo")], preparing: false)
        let photo = try XCTUnwrap(AlbumBubble.cells(items: [item(.preparing, path: "/s/photo")], preparing: nil,
                                                    phase: phase).first)
        XCTAssertNil(photo.path)
        XCTAssertFalse(photo.opens)
        XCTAssertFalse(photo.ready)
        XCTAssertEqual(photo.load(pixels: 900).path, "/s/photo")
        XCTAssertEqual(photo.load(pixels: 900).pixels, AlbumBubble.preparingPixels)
        XCTAssertEqual(photo.load(pixels: 100).pixels, 100)
        XCTAssertEqual(AlbumBubble.preparingPixels, 240)
        let clip = try XCTUnwrap(AlbumBubble.cells(items: [video(.preparing, path: "/s/clip")], preparing: nil,
                                                   phase: phase).first)
        XCTAssertEqual(clip.posterPath, "/s/clip")
        XCTAssertFalse(clip.plays)
        XCTAssertEqual(clip.load(pixels: 900).pixels, 240)
    }

    /// Not downloaded: no poster yet, and a tap downloads it.
    func testVideoToDownloadHasNoPosterAndDownloads() throws {
        let phase = AlbumPhase.toDownload(total: 9 << 20)
        let cell = try XCTUnwrap(AlbumBubble.cells(items: [video(.toDownload)], preparing: nil, phase: phase).first)
        XCTAssertNil(cell.posterPath)
        XCTAssertFalse(cell.plays)
        XCTAssertEqual(AlbumBubble.tapAction(phase, askOutcome: nil), .download)
    }

    /// Seven items, photos and videos: four cells, the fourth "+3", where no
    /// badge shows.
    func testMixedAlbumOverflowCellHasNoBadge() {
        let items = (0..<7).map { $0 % 2 == 0 ? video(.ready, path: "/f/\($0)") : item(.ready, path: "/p/\($0)") }
        let cells = AlbumBubble.cells(items: items, preparing: nil, phase: .ready)
        XCTAssertEqual(AlbumBubble.shown(cells).count, 4)
        XCTAssertEqual(AlbumBubble.overflow(cells), 3)
        XCTAssertEqual(cells[3].kind, .photo)
        let videoFourth = [item(.ready), item(.ready), item(.ready), video(.ready, path: "/f/v"), item(.ready)]
        let fourth = AlbumBubble.cells(items: videoFourth, preparing: nil, phase: .ready)
        XCTAssertFalse(AlbumBubble.showsBadge(fourth[3], overflow: AlbumBubble.overflow(fourth), phase: .ready),
                       "under +1")
        XCTAssertTrue(AlbumBubble.showsBadge(fourth[3], overflow: 0, phase: .ready))
        XCTAssertFalse(AlbumBubble.showsBadge(fourth[0], overflow: 0, phase: .ready), "a photo has none")
    }

    /// H-V3: a video's duration shows whenever it is known, whatever the
    /// album's state, except under "+N", on a dimmed cell and on an album
    /// no longer available.
    func testDurationBadgeInEveryState() {
        let shown: [AlbumPhase] = [.toDownload(total: 2), .downloading(done: 1, total: 2), .uploading(done: 1, total: 2),
                                   .failed, .ready, .preparing(progress: 0.4), .expired(asksLeft: 2)]
        for phase in shown {
            let cell = AlbumBubble.cells(items: [video(.toDownload)], preparing: nil, phase: phase)[0]
            XCTAssertTrue(AlbumBubble.showsBadge(cell, overflow: 0, phase: phase), "\(phase)")
            XCTAssertFalse(AlbumBubble.showsBadge(cell, overflow: 2, phase: phase), "under +N, \(phase)")
        }
        let gone = AlbumBubble.cells(items: [video(.unavailable)], preparing: nil, phase: .unavailable)[0]
        XCTAssertFalse(AlbumBubble.showsBadge(gone, overflow: 0, phase: .unavailable))
        let dimmed = AlbumBubble.cells(items: [item(.ready), video(.unavailable)], preparing: nil, phase: .ready)[1]
        XCTAssertTrue(dimmed.dimmed)
        XCTAssertFalse(AlbumBubble.showsBadge(dimmed, overflow: 0, phase: .ready), "a dimmed cell")
        var unknown = video(.ready, path: "/f/v")
        unknown.durationMs = nil
        let noLength = AlbumBubble.cells(items: [unknown], preparing: nil, phase: .ready)[0]
        XCTAssertFalse(AlbumBubble.showsBadge(noLength, overflow: 0, phase: .ready), "no duration known")
    }

    /// I1: from AX1 the overlay fills a one-row grid down to its corner,
    /// so the badge shows on a ready album only; below AX1, in every state.
    func testDurationBadgeOnlyWhenReadyAtAccessibilitySizes() {
        let toDownload = AlbumBubble.cells(items: [video(.toDownload)], preparing: nil, phase: .toDownload(total: 2))[0]
        XCTAssertFalse(AlbumBubble.showsBadge(toDownload, overflow: 0, phase: .toDownload(total: 2),
                                              accessibilitySize: true))
        XCTAssertFalse(AlbumBubble.showsBadge(toDownload, overflow: 0, phase: .downloading(done: 1, total: 2),
                                              accessibilitySize: true))
        XCTAssertTrue(AlbumBubble.showsBadge(toDownload, overflow: 0, phase: .toDownload(total: 2),
                                             accessibilitySize: false))
        let ready = AlbumBubble.cells(items: [video(.ready, path: "/f/v")], preparing: nil, phase: .ready)[0]
        XCTAssertTrue(AlbumBubble.showsBadge(ready, overflow: 0, phase: .ready, accessibilitySize: true))
    }

    /// H-V5: the soft veil covers the whole grid under the centred overlay
    /// while the album is prepared, sent, offered or downloaded, so the
    /// overlay never sits on a gap; one cell has no gap and no veil.
    func testGridVeilOnlyForOverlayStatesWithSeveralCells() {
        let veiled: [AlbumPhase] = [.preparing(progress: nil), .preparing(progress: 0.4), .uploading(done: 1, total: 2),
                                    .toDownload(total: 2), .downloading(done: 1, total: 2)]
        for phase in veiled {
            XCTAssertTrue(AlbumBubble.veils(phase, cells: 2), "\(phase)")
            XCTAssertTrue(AlbumBubble.veils(phase, cells: 7), "\(phase)")
            XCTAssertFalse(AlbumBubble.veils(phase, cells: 1), "one cell, \(phase)")
        }
        for phase in [AlbumPhase.failed, .expired(asksLeft: 2), .ready, .unavailable] {
            XCTAssertFalse(AlbumBubble.veils(phase, cells: 3), "\(phase)")
        }
    }

    /// H-V16: the gaps take the bubble's own fill.
    func testGapsTakeTheBubblesFill() {
        XCTAssertEqual(AlbumBubble.gapFill(outgoing: true), Color.accentFill)
        XCTAssertEqual(AlbumBubble.gapFill(outgoing: false), Color.surfaceCard)
    }

    /// My one video being prepared reads as a received one does: its kind,
    /// duration and size (the probe's estimate), then its state (Task 9 M2).
    func testLocalSingleVideoSpeaksDurationAndSize() {
        let video = ConversationModel.Item(
            id: -1, outgoing: true, text: "Plage", at: .now,
            preparing: [LocalItem(id: UUID(), kind: .video, width: 1280, height: 720, blurhash: nil,
                                  durationMs: 62_000, progress: 0.4, estimatedBytes: 10_276_044)])
        for (lang, kind, about, state) in [("en", "Video", "about 9.8 megabytes", "preparing, 40%"),
                                           ("fr", "Vidéo", "environ 9,8 mégaoctets", "préparation, 40")] {
            let locale = Locale(identifier: lang)
            let said = ConversationView.spokenAlbum(video, bundle: Bundle.strings(for: locale), locale: locale) ?? ""
            let duration = DurationText.spoken(ms: 62_000, locale: locale)
            XCTAssertTrue(said.normalisingSpaces.hasPrefix("\(kind), \(duration.normalisingSpaces), \(about), \(state)"),
                          said)
            XCTAssertTrue(said.hasSuffix(", Plage"), said)
        }
        // Not probed yet: no duration nor size to say.
        let unprobed = ConversationModel.Item(
            id: -2, outgoing: true, text: "", at: .now,
            preparing: [LocalItem(id: UUID(), kind: .video, width: 0, height: 0, blurhash: nil,
                                  durationMs: nil, progress: 0)])
        let en = Locale(identifier: "en")
        XCTAssertEqual(ConversationView.spokenAlbum(unprobed, bundle: Bundle.strings(for: en), locale: en),
                       "Video, preparing, 0%")
    }

    /// My album of a video and a photo reads "2 items", not "2 photos" (F26).
    func testLocalMixedAlbumReadsItems() {
        let local = ConversationModel.Item(
            id: -1, outgoing: true, text: "", at: .now,
            preparing: [LocalItem(id: UUID(), kind: .video, width: 1280, height: 720, blurhash: nil,
                                  durationMs: 20_000, progress: 0.4),
                        localPhoto(4, 3)])
        XCTAssertEqual(local.attachmentText(bundle: Bundle.strings(for: Locale(identifier: "en")),
                                            locale: Locale(identifier: "en")), "2 items")
        XCTAssertEqual(local.attachmentText(bundle: Bundle.strings(for: Locale(identifier: "fr")),
                                            locale: Locale(identifier: "fr")), "2 éléments")
        let en = Locale(identifier: "en")
        XCTAssertEqual(ConversationView.spokenAlbum(local, bundle: Bundle.strings(for: en), locale: en),
                       "2 items, 1 photo, 1 video, preparing, 40%")
    }

    /// My album of a video and a photo still prepared says its mix, as a
    /// sent one does (M8); its total is unknown until prepared.
    func testLocalMixedAlbumSaysItsMix() {
        let local = ConversationModel.Item(
            id: -1, outgoing: true, text: "", at: .now,
            preparing: [LocalItem(id: UUID(), kind: .video, width: 1280, height: 720, blurhash: nil,
                                  durationMs: 20_000, progress: 0.4),
                        localPhoto(4, 3), localPhoto(3, 4)])
        let en = Locale(identifier: "en")
        XCTAssertEqual(ConversationView.spokenAlbum(local, bundle: Bundle.strings(for: en), locale: en),
                       "3 items, 2 photos, 1 video, preparing, 40%")
    }

    /// While a video compresses, cancel is offered as a named action; a
    /// photos-only preparation cannot be cancelled.
    func testPreparingActions() {
        XCTAssertEqual(AlbumBubble.actions(.preparing(progress: 0.4), askOutcome: nil), [.cancel])
        XCTAssertEqual(AlbumBubble.actions(.preparing(progress: nil), askOutcome: nil), [])
        XCTAssertNil(AlbumBubble.tapAction(.preparing(progress: 0.4), askOutcome: nil), "a tap never cancels")
        XCTAssertNil(AlbumBubble.doubleTap(items: [], preparing: [localPhoto(4, 3)], phase: .preparing(progress: 0.4),
                                           askOutcome: nil))
    }

    /// A shared album the app has not prepared yet (partie G) is cancelled
    /// as the album's cancel (C-T10): a named action and the overlay's
    /// button; my own album of photos being prepared keeps none.
    func testQueuedAlbumCancels() {
        let queued = [item(.preparing, path: "/s/0"), item(.preparing, path: "/s/1")]
        XCTAssertTrue(AlbumPhase.queued(queued))
        XCTAssertFalse(AlbumPhase.queued([item(.uploading)]))
        XCTAssertFalse(AlbumPhase.queued([]))
        XCTAssertEqual(AlbumBubble.actions(.preparing(progress: nil), askOutcome: nil, queued: true), [.cancel])
        XCTAssertEqual(AlbumBubble.actions(.preparing(progress: nil), askOutcome: nil, queued: false), [])
        XCTAssertEqual(AlbumBubble.actions(.preparing(progress: 0.4), askOutcome: nil, queued: false), [.cancel])
        XCTAssertNil(AlbumBubble.tapAction(.preparing(progress: nil), askOutcome: nil), "a tap never cancels")
        XCTAssertTrue(AlbumOverlay.cancels(.preparing(progress: nil), queued: true))
        XCTAssertFalse(AlbumOverlay.cancels(.preparing(progress: nil), queued: false))
    }

    func testPlayHint() {
        XCTAssertEqual(AlbumBubble.DoubleTap.play(2).hint, "Double-tap to play the video")
        XCTAssertNil(AlbumBubble.DoubleTap.play(2).action)
    }

    /// C#8: the play glyph is semibold and capped, in its fixed circle.
    func testPlayButtonSymbolSizes() {
        XCTAssertEqual(PlayButton.symbol(diameter: 44).size, 18)
        XCTAssertEqual(PlayButton.symbol(diameter: 44).maximum, 26)
        XCTAssertEqual(PlayButton.symbol(diameter: 64).size, 26)
        XCTAssertEqual(PlayButton.symbol(diameter: 64).maximum, 34)
    }
}

private extension String {
    /// French puts no-break spaces in numbers and before "%": plain ones here.
    var normalisingSpaces: String {
        replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " ")
    }
}
