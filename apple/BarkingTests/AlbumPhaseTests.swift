import XCTest
import BarkingKit
@testable import Barking

/// The album's one state, its labels and what VoiceOver says (Review Focus 4).
final class AlbumPhaseTests: XCTestCase {
    private func item(_ phase: AttachmentPhase, size: UInt64 = 1 << 20, done: UInt64 = 0,
                      kind: AttachmentKind? = .photo, asksLeft: UInt8 = 3) -> AttachmentInfo {
        AttachmentInfo(index: 0, kind: kind, rawKind: 1, phase: phase, size: size, doneBytes: done,
                       mime: "image/jpeg", width: 100, height: 100, durationMs: nil, waveform: nil,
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
        XCTAssertEqual(AlbumPhase.of([item(.failed), item(.uploading)], preparing: true), .preparing)
        XCTAssertEqual(AlbumPhase.of([], preparing: true), .preparing)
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
        XCTAssertTrue(AlbumPhase.preparing.moves)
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
        XCTAssertEqual(AlbumPhase.preparing.label(bundle: fr, locale: loc), "Préparation")
        XCTAssertEqual(AlbumPhase.uploading(done: 12 << 20, total: 48 << 20).label(bundle: fr, locale: loc), "12 / 48 Mo")
        XCTAssertEqual(AlbumPhase.toDownload(total: 2_411_725).label(bundle: fr, locale: loc),
                       "Toucher pour télécharger · 2,3 Mo")
        XCTAssertEqual(AlbumPhase.failed.label(bundle: fr, locale: loc), "Réessayer")
        XCTAssertEqual(AlbumPhase.expired(asksLeft: 3).label(bundle: fr, locale: loc), "Expiré")
        XCTAssertEqual(AlbumPhase.unavailable.label(bundle: fr, locale: loc), "Plus disponible")
        XCTAssertNil(AlbumPhase.ready.label(bundle: fr, locale: loc))
        let en = try bundle("en"), eloc = Locale(identifier: "en")
        XCTAssertEqual(AlbumPhase.toDownload(total: 2_411_725).label(bundle: en, locale: eloc), "Tap to download · 2.3 MB")
        XCTAssertEqual(AlbumPhase.preparing.label(bundle: en, locale: eloc), "Preparing")
    }

    func testSpokenAlbum() throws {
        let three = [item(.ready), item(.ready), item(.unavailable)]
        XCTAssertEqual(try spoken(three, caption: "Plage", "fr"), "3 photos, téléchargées, 1 plus disponible, Plage")
        XCTAssertEqual(try spoken([item(.ready, size: 2_411_725)], "fr"), "Photo, 2,3 Mo, téléchargée")
        XCTAssertEqual(try spoken([item(.ready, size: 2_411_725)], "en"), "Photo, 2.3 MB, downloaded")
    }

    func testSpokenStates() throws {
        XCTAssertEqual(try spoken([item(.uploading, size: 48 << 20, done: 12 << 20)], "fr"),
                       "Photo, 48 Mo, envoi, 12 sur 48 Mo")
        XCTAssertEqual(try spoken([item(.toDownload, size: 2_411_725), item(.toDownload)], "en"),
                       "2 photos, to download")
        XCTAssertEqual(try spoken([item(.failed)], "fr").hasSuffix("échec"), true)
        XCTAssertEqual(try spoken([item(.expired), item(.expired)], "fr"), "2 photos, expirées")
        XCTAssertEqual(try spoken([item(.unavailable), item(.unavailable)], "en"), "2 photos, no longer available")
        XCTAssertEqual(try spoken([item(.ready), item(.unavailable), item(.unavailable)], "en"),
                       "3 photos, downloaded, 2 no longer available")
    }

    /// My own album, sent: "sent", never "downloaded".
    func testSpokenOutgoingSaysSent() throws {
        func mine(_ items: [AttachmentInfo], _ lang: String) throws -> String {
            AlbumPhase.spoken(items, phase: .of(items, preparing: false), caption: "", outgoing: true,
                              bundle: try bundle(lang), locale: Locale(identifier: lang))
        }
        XCTAssertEqual(try mine([item(.sent), item(.sent)], "fr"), "2 photos, envoyées")
        XCTAssertEqual(try mine([item(.sent, size: 2_411_725)], "fr"), "Photo, 2,3 Mo, envoyée")
        XCTAssertEqual(try mine([item(.sent), item(.ready)], "en"), "2 photos, sent")
    }
}
