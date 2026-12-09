import XCTest
import BarkingKit
@testable import Barking

/// The album's one state, its labels and what VoiceOver says (Review Focus 4).
final class AlbumPhaseTests: XCTestCase {
    private func item(_ phase: AttachmentPhase, size: UInt64 = 1 << 20, done: UInt64 = 0,
                      kind: AttachmentKind? = .photo, asksLeft: UInt8 = 3, durationMs: UInt32? = nil) -> AttachmentInfo {
        AttachmentInfo(index: 0, kind: kind, rawKind: kind == .video ? 2 : 1, phase: phase, size: size, doneBytes: done,
                       mime: kind == .video ? "video/mp4" : "image/jpeg", width: 100, height: 100,
                       durationMs: durationMs, waveform: nil,
                       fileName: nil, blurhash: nil, path: nil, holders: 3, expiresAt: 0, erasedAt: nil,
                       originalBytes: nil, stripped: 0, auto: false, asksLeft: asksLeft)
    }

    private func bundle(_ lang: String) throws -> Bundle {
        let path = try XCTUnwrap(Bundle.main.path(forResource: lang, ofType: "lproj"))
        return try XCTUnwrap(Bundle(path: path))
    }

    private func spoken(_ items: [AttachmentInfo], caption: String = "", _ lang: String) throws -> String {
        AlbumPhase.spoken(items, phase: .of(items, preparing: false), caption: caption,
                          bundle: try bundle(lang), locale: Locale(identifier: lang))
    }

    func testOneUploadingAmongReadySumsItsOwn() {
        let items = [item(.ready), item(.uploading, size: 3_000, done: 1_000), item(.uploading, size: 2_000, done: 500)]
        XCTAssertEqual(AlbumPhase.of(items, preparing: false), .uploading(done: 1_500, total: 5_000))
    }

    /// One item's kind in the kit's words, the one helper the tile, the
    /// viewer's label and its share preview use (Task 11 M2).
    func testOneItemName() {
        XCTAssertEqual(AttachmentKind.video.oneItemName(locale: Locale(identifier: "en")), "Video")
        XCTAssertEqual(AttachmentKind.video.oneItemName(locale: Locale(identifier: "fr")), "Vidéo")
        XCTAssertEqual(AttachmentKind.photo.oneItemName(locale: Locale(identifier: "fr")), "Photo")
    }

    func testPrecedence() {
        XCTAssertEqual(AlbumPhase.of([item(.failed), item(.toDownload)], preparing: false), .failed)
        XCTAssertEqual(AlbumPhase.of([item(.toDownload, size: 10), item(.toDownload, size: 5), item(.expired)], preparing: false),
                       .toDownload(total: 15))
        XCTAssertEqual(AlbumPhase.of([item(.downloading, size: 8, done: 3), item(.failed)], preparing: false),
                       .downloading(done: 3, total: 8))
        XCTAssertEqual(AlbumPhase.of([item(.uploading), item(.downloading)], preparing: false),
                       .uploading(done: 0, total: 1 << 20))
        XCTAssertEqual(AlbumPhase.of([item(.expired, asksLeft: 2), item(.ready)], preparing: false), .expired(asksLeft: 2))
        XCTAssertEqual(AlbumPhase.of([item(.expired, asksLeft: 2), item(.expired, asksLeft: 1)], preparing: false),
                       .expired(asksLeft: 1))
    }

    func testPreparingWinsOverAnything() {
        XCTAssertEqual(AlbumPhase.of([item(.failed), item(.uploading)], preparing: true), .preparing(progress: nil))
        XCTAssertEqual(AlbumPhase.of([], preparing: true), .preparing(progress: nil))
    }

    /// A shared item the app has not prepared yet (partie G): the core's
    /// `Preparing` gives the album's "Préparation", whatever the others are.
    func testCorePreparingWins() throws {
        XCTAssertEqual(AlbumPhase.of([item(.preparing), item(.uploading)], preparing: false), .preparing(progress: nil))
        XCTAssertEqual(AlbumPhase.of([item(.unavailable), item(.preparing)], preparing: false), .preparing(progress: nil))
        let fr = try bundle("fr")
        XCTAssertEqual(AlbumPhase.of([item(.preparing)], preparing: false).label(bundle: fr, locale: Locale(identifier: "fr")),
                       "Préparation")
    }

    func testSentCountsAsReady() {
        XCTAssertEqual(AlbumPhase.of([item(.sent), item(.sent)], preparing: false), .ready)
    }

    func testUnavailableAmongReadyIsADimmedCell() {
        let items = [item(.ready), item(.unavailable)]
        let phase = AlbumPhase.of(items, preparing: false)
        XCTAssertEqual(phase, .ready)
        XCTAssertFalse(AlbumPhase.cellDimmed(items[0], in: phase))
        XCTAssertTrue(AlbumPhase.cellDimmed(items[1], in: phase))
    }

    func testAllUnavailableIsTheAlbumsState() {
        let items = [item(.unavailable), item(.unavailable)]
        let phase = AlbumPhase.of(items, preparing: false)
        XCTAssertEqual(phase, .unavailable)
        XCTAssertFalse(AlbumPhase.cellDimmed(items[0], in: phase), "the overlay says it, no cell is dimmed")
    }

    func testMovesExactlyForTheFourCases() {
        XCTAssertTrue(AlbumPhase.preparing(progress: nil).moves)
        XCTAssertTrue(AlbumPhase.uploading(done: 0, total: 1).moves)
        XCTAssertTrue(AlbumPhase.downloading(done: 0, total: 1).moves)
        XCTAssertTrue(AlbumPhase.toDownload(total: 1).moves)
        XCTAssertFalse(AlbumPhase.failed.moves)
        XCTAssertFalse(AlbumPhase.expired(asksLeft: 1).moves)
        XCTAssertFalse(AlbumPhase.ready.moves)
        XCTAssertFalse(AlbumPhase.unavailable.moves)
    }

    func testLabels() throws {
        let fr = try bundle("fr"), loc = Locale(identifier: "fr")
        XCTAssertEqual(AlbumPhase.preparing(progress: nil).label(bundle: fr, locale: loc), "Préparation")
        XCTAssertEqual(AlbumPhase.uploading(done: 12 << 20, total: 48 << 20).label(bundle: fr, locale: loc), "12 / 48 Mo")
        XCTAssertEqual(AlbumPhase.toDownload(total: 2_411_725).label(bundle: fr, locale: loc),
                       "Toucher pour télécharger · 2,3 Mo")
        XCTAssertEqual(AlbumPhase.failed.label(bundle: fr, locale: loc), "Réessayer")
        XCTAssertEqual(AlbumPhase.expired(asksLeft: 3).label(bundle: fr, locale: loc), "Expiré")
        XCTAssertEqual(AlbumPhase.unavailable.label(bundle: fr, locale: loc), "Plus disponible")
        XCTAssertNil(AlbumPhase.ready.label(bundle: fr, locale: loc))
        let en = try bundle("en"), eloc = Locale(identifier: "en")
        XCTAssertEqual(AlbumPhase.toDownload(total: 2_411_725).label(bundle: en, locale: eloc), "Tap to download · 2.3 MB")
        XCTAssertEqual(AlbumPhase.preparing(progress: nil).label(bundle: en, locale: eloc), "Preparing")
    }

    func testSpokenAlbum() throws {
        let three = [item(.ready), item(.ready), item(.unavailable)]
        XCTAssertEqual(try spoken(three, caption: "Plage", "fr"), "3 photos, 2,0 mégaoctets, téléchargées, 1 plus disponible, Plage")
        XCTAssertEqual(try spoken([item(.ready, size: 2_411_725)], "fr"), "Photo, 2,3 mégaoctets, téléchargée")
        XCTAssertEqual(try spoken([item(.ready, size: 2_411_725)], "en"), "Photo, 2.3 megabytes, downloaded")
    }

    func testSpokenStates() throws {
        XCTAssertEqual(try spoken([item(.uploading, size: 48 << 20, done: 12 << 20)], "fr"),
                       "Photo, 48 mégaoctets, envoi, 12 sur 48 Mo")
        XCTAssertEqual(try spoken([item(.toDownload, size: 2_411_725), item(.toDownload)], "en"),
                       "2 photos, 3.3 megabytes, to download")
        XCTAssertEqual(try spoken([item(.failed)], "fr").hasSuffix("échec"), true)
        XCTAssertEqual(try spoken([item(.expired), item(.expired)], "fr"), "2 photos, 2,0 mégaoctets, expirées")
        // Nothing left to have: no size is said (M8).
        XCTAssertEqual(try spoken([item(.unavailable), item(.unavailable)], "en"), "2 photos, no longer available")
        XCTAssertEqual(try spoken([item(.ready), item(.unavailable), item(.unavailable)], "en"),
                       "3 photos, 1.0 megabytes, downloaded, 2 no longer available")
    }

    /// My own album, sent: "sent", never "downloaded".
    func testSpokenOutgoingSaysSent() throws {
        func mine(_ items: [AttachmentInfo], _ lang: String) throws -> String {
            AlbumPhase.spoken(items, phase: .of(items, preparing: false), caption: "", outgoing: true,
                              bundle: try bundle(lang), locale: Locale(identifier: lang))
        }
        XCTAssertEqual(try mine([item(.sent), item(.sent)], "fr"), "2 photos, 2,0 mégaoctets, envoyées")
        XCTAssertEqual(try mine([item(.sent, size: 2_411_725)], "fr"), "Photo, 2,3 mégaoctets, envoyée")
        XCTAssertEqual(try mine([item(.sent), item(.ready)], "en"), "2 photos, 2.0 megabytes, sent")
    }

    // MARK: Videos (plan, Task 5)

    private func local(_ kind: AttachmentKind, durationMs: UInt32? = nil, progress: Double? = nil) -> LocalItem {
        LocalItem(id: UUID(), kind: kind, width: 16, height: 9, blurhash: nil, durationMs: durationMs, progress: progress)
    }

    private func progress(_ phase: AlbumPhase) -> Double? {
        guard case .preparing(let progress) = phase else { return nil }
        return progress
    }

    /// Review Focus 5: weighted by duration over the videos; photos never weigh.
    func testPreparingWeighsVideosByDuration() throws {
        let items = [local(.video, durationMs: 10_000, progress: 0.5), local(.video, durationMs: 30_000, progress: 0.1),
                     local(.photo)]
        XCTAssertEqual(try XCTUnwrap(progress(AlbumPhase.preparing(items))), 0.2, accuracy: 1e-9)
        XCTAssertEqual(AlbumPhase.preparing([local(.photo), local(.photo)]), .preparing(progress: nil))
        XCTAssertEqual(AlbumPhase.preparing([]), .preparing(progress: nil))
    }

    /// F11: a video without a progress failed; it is left out.
    func testAFailedVideoIsLeftOut() throws {
        let items = [local(.video, durationMs: 10_000, progress: 0.5), local(.video, durationMs: 30_000, progress: 0.1),
                     local(.photo), local(.video, durationMs: 60_000)]
        XCTAssertEqual(try XCTUnwrap(progress(AlbumPhase.preparing(items))), 0.2, accuracy: 1e-9)
        XCTAssertEqual(AlbumPhase.preparing([local(.video, durationMs: 60_000), local(.photo)]), .preparing(progress: nil))
    }

    func testPreparingMovesAndSaysItsPercent() throws {
        XCTAssertTrue(AlbumPhase.preparing(progress: 0.42).moves)
        let fr = try bundle("fr"), loc = Locale(identifier: "fr")
        let en = try bundle("en"), eloc = Locale(identifier: "en")
        XCTAssertEqual(AlbumPhase.preparing(progress: 0.42).label(bundle: en, locale: eloc), "Preparing · 42%")
        XCTAssertEqual(AlbumPhase.preparing(progress: 0.42).label(bundle: fr, locale: loc),
                       "Préparation · \(DurationText.percent(0.42, locale: loc))")
        XCTAssertEqual(AlbumPhase.spoken([item(.ready)], phase: .preparing(progress: 0.42), caption: "",
                                         bundle: en, locale: eloc), "Photo, 1.0 megabytes, preparing, 42%")
        XCTAssertEqual(AlbumPhase.spoken([item(.ready)], phase: .preparing(progress: 0.42), caption: "",
                                         bundle: fr, locale: loc),
                       "Photo, 1,0 mégaoctets, préparation, \(DurationText.percent(0.42, locale: loc))")
        XCTAssertEqual(AlbumPhase.spoken([item(.ready)], phase: .preparing(progress: nil), caption: "",
                                       bundle: en, locale: eloc), "Photo, 1.0 megabytes, preparing")
    }

    func testSpokenVideoSaysItsDuration() throws {
        let video = [item(.ready, size: 10_276_045, kind: .video, durationMs: 62_000)]
        XCTAssertEqual(try spoken(video, "en"), "Video, 1 minute, 2 seconds, 9.8 megabytes, downloaded")
        let duration = DurationText.spoken(ms: 62_000, locale: Locale(identifier: "fr"))
        XCTAssertEqual(try spoken(video, "fr"), "Vidéo, \(duration), 9,8 mégaoctets, téléchargée")
        XCTAssertEqual(try spoken([item(.ready, size: 10_276_045, kind: .video)], "en"), "Video, 9.8 megabytes, downloaded",
                       "no duration, no badge and nothing said")
        let two = [item(.ready, kind: .video, durationMs: 1_000), item(.ready, kind: .video, durationMs: 2_000)]
        XCTAssertEqual(try spoken(two, "fr"), "2 vidéos, 2,0 mégaoctets, téléchargées")
    }

    func testSpokenMixedAlbumSaysItems() throws {
        let mixed = [item(.ready), item(.ready, kind: .video, durationMs: 5_000), item(.ready)]
        XCTAssertEqual(try spoken(mixed, "fr"), "3 éléments, 2 photos, 1 vidéo, 3,0 mégaoctets, téléchargés")
        XCTAssertEqual(try spoken(mixed, "en"), "3 items, 2 photos, 1 video, 3.0 megabytes, downloaded")
        let sent = [item(.sent), item(.sent, kind: .video), item(.sent)]
        func mine(_ lang: String) throws -> String {
            AlbumPhase.spoken(sent, phase: .of(sent, preparing: false), caption: "", outgoing: true,
                              bundle: try bundle(lang), locale: Locale(identifier: lang))
        }
        XCTAssertEqual(try mine("fr"), "3 éléments, 2 photos, 1 vidéo, 3,0 mégaoctets, envoyés")
        XCTAssertEqual(try mine("en"), "3 items, 2 photos, 1 video, 3.0 megabytes, sent")
        let expired = [item(.expired), item(.expired, kind: .video)]
        XCTAssertEqual(try spoken(expired, "fr"), "2 éléments, 1 photo, 1 vidéo, 2,0 mégaoctets, expirés")
        XCTAssertEqual(try spoken(expired, "en"), "2 items, 1 photo, 1 video, 2.0 megabytes, expired")
    }

    /// H-V13: an album says its count, its mix of photos and videos, its
    /// total size (spelled out, `ByteText.spoken`), its state and its
    /// caption; one item keeps its kind and its size.
    func testAlbumSpokenLabel() throws {
        let fr = try bundle("fr"), loc = Locale(identifier: "fr")
        let mb = { (tenths: UInt64) in tenths * (1 << 20) / 10 }
        let album = [item(.sent, size: mb(15)), item(.sent, size: mb(16), kind: .video, durationMs: 9_000),
                     item(.sent, size: mb(15))]
        XCTAssertEqual(AlbumPhase.spoken(album, phase: .of(album, preparing: false), caption: "Plage", outgoing: true,
                                         bundle: fr, locale: loc),
                       "3 éléments, 2 photos, 1 vidéo, 4,6 mégaoctets, envoyés, Plage")
        XCTAssertEqual(try spoken([item(.ready, size: 2_411_725)], "fr"), "Photo, 2,3 mégaoctets, téléchargée")
        XCTAssertEqual(try spoken([item(.ready, size: 2_411_725)], "fr"),
                       "Photo, \(ByteText.spoken(2_411_725, bundle: fr, locale: loc)), téléchargée", "ByteText.spoken")
        // No size known: none said.
        XCTAssertEqual(try spoken([item(.toDownload, size: 0), item(.toDownload, size: 0)], "fr"), "2 photos, à télécharger")
        XCTAssertEqual(try spoken([item(.toDownload, size: 0)], "fr"), "Photo, à télécharger")
    }
}
