import BarkingKit
import XCTest
@testable import Barking

/// The transfer signature in the message details (spec partie H
/// "Direction"): size, nodes, expiry in Fira Code; what was removed; the
/// sizes before and after compression.
final class TransferLineTests: XCTestCase {
    private let paris = TimeZone(identifier: "Europe/Paris")!
    /// 2026-12-07 10:00 in Paris.
    private let now = Date(timeIntervalSince1970: 1_796_634_000)
    /// 2026-12-14 12:00 in Paris.
    private let expires: UInt64 = 1_797_246_000

    private func bundle(_ lang: String) throws -> Bundle {
        let path = try XCTUnwrap(Bundle.main.path(forResource: lang, ofType: "lproj"))
        return try XCTUnwrap(Bundle(path: path))
    }

    private func photo(size: UInt64 = 2_411_725, holders: UInt8 = 3, expiresAt: UInt64? = nil,
                       erasedAt: UInt64? = nil, original: UInt64? = nil, stripped: UInt8 = 0,
                       path: String? = nil) -> AttachmentInfo {
        AttachmentInfo(index: 0, kind: .photo, rawKind: 1, phase: .sent, size: size, doneBytes: size,
                       mime: "image/jpeg", width: 400, height: 300, durationMs: nil, waveform: nil,
                       fileName: nil, blurhash: nil, path: path, holders: holders, expiresAt: expiresAt ?? expires,
                       erasedAt: erasedAt, originalBytes: original, stripped: stripped, auto: false, asksLeft: 3)
    }

    private func signature(_ items: [AttachmentInfo], _ lang: String, outgoing: Bool = false,
                           spoken: Bool = false) throws -> String {
        let (b, l) = (try bundle(lang), Locale(identifier: lang))
        return spoken
            ? TransferLine.spokenSignature(items, outgoing: outgoing, now: now, bundle: b, locale: l, timeZone: paris)
            : TransferLine.signature(items, outgoing: outgoing, now: now, bundle: b, locale: l, timeZone: paris)
    }

    func testSignatureInFrenchAndEnglish() throws {
        XCTAssertEqual(try signature([photo()], "fr"), "2,3 Mo · 3 nœuds · expire le 14/12")
        XCTAssertEqual(try signature([photo()], "en"), "2.3 MB · 3 nodes · expires 12/14")
        XCTAssertEqual(try signature([photo(holders: 1)], "fr"), "2,3 Mo · 1 nœud · expire le 14/12")
    }

    func testAnAlbumSumsItsSizesAndExpiresWithItsFirstItem() throws {
        let later = photo(size: 1 << 20, holders: 3, expiresAt: expires + 86_400)
        XCTAssertEqual(try signature([photo(size: 1 << 20), later], "en"), "2.0 MB · 3 nodes · expires 12/14")
    }

    func testErasedMineReadsReceived() throws {
        let done = photo(holders: 0, erasedAt: expires - 86_400)
        XCTAssertEqual(try signature([done], "fr", outgoing: true), "reçu · supprimé des nœuds")
        XCTAssertEqual(try signature([done], "en", outgoing: true), "received · removed from the nodes")
    }

    func testNoHolderAndNoLocalCopyIsNoLongerAvailable() throws {
        XCTAssertEqual(try signature([photo(holders: 0)], "fr"), "Plus disponible")
        XCTAssertEqual(try signature([photo(holders: 0)], "en", outgoing: true), "No longer available")
        let past = photo(expiresAt: UInt64(now.timeIntervalSince1970) - 60)
        XCTAssertEqual(try signature([past], "en"), "No longer available", "the nodes dropped it")
    }

    /// A file kept on this device is never "no longer available": the nodes
    /// not holding it says nothing about the copy here.
    func testALocalCopyIsStillThereWhenTheNodesLetGo() throws {
        let local = "/x/photo.jpg"
        XCTAssertEqual(try signature([photo(holders: 0, path: local)], "fr"), "2,3 Mo")
        let past = photo(expiresAt: UInt64(now.timeIntervalSince1970) - 60, path: local)
        XCTAssertEqual(try signature([past], "en"), "2.3 MB")
        XCTAssertEqual(try signature([photo(holders: 0, path: local)], "en", outgoing: true), "2.3 MB",
                       "my sent copy, nodes gone")
        let partlyErased = [photo(holders: 0, erasedAt: 1, path: local), photo(holders: 0, path: local)]
        XCTAssertEqual(try signature(partlyErased, "fr", outgoing: true), "4,6 Mo · supprimé des nœuds")
        XCTAssertEqual(try signature(partlyErased, "fr", outgoing: true, spoken: true),
                       "4,6 mégaoctets, supprimé des nœuds")
        // Still held: the full line, local or not.
        XCTAssertEqual(try signature([photo(path: local)], "en"), "2.3 MB · 3 nodes · expires 12/14")
    }

    func testPartialErasureShowsWhatTheCoreGives() throws {
        // One item erased, one still held: not the "received" line, the holders as given.
        let items = [photo(holders: 2, erasedAt: 1), photo(holders: 2)]
        XCTAssertEqual(try signature(items, "en", outgoing: true), "4.6 MB · 2 nodes · expires 12/14")
    }

    func testSpokenSignatureReadsWordsNotSymbols() throws {
        XCTAssertEqual(try signature([photo()], "fr", spoken: true), "2,3 mégaoctets, 3 nœuds, expire le 14 décembre")
        XCTAssertEqual(try signature([photo()], "en", spoken: true), "2.3 megabytes, 3 nodes, expires December 14")
        XCTAssertEqual(try signature([photo(size: 500)], "en", spoken: true), "1 kilobyte, 3 nodes, expires December 14")
        let done = photo(holders: 0, erasedAt: 1)
        XCTAssertEqual(try signature([done], "fr", outgoing: true, spoken: true), "reçu, supprimé des nœuds")
    }

    func testMetadataListsOnlyTheSetBits() throws {
        let (fr, en) = (try bundle("fr"), try bundle("en"))
        XCTAssertEqual(TransferLine.metadata(5, bundle: fr, locale: Locale(identifier: "fr")), "Retiré : GPS, date")
        XCTAssertEqual(TransferLine.metadata(7, bundle: fr, locale: Locale(identifier: "fr")),
                       "Retiré : GPS, modèle de l’appareil, date")
        XCTAssertEqual(TransferLine.metadata(7, bundle: en, locale: Locale(identifier: "en")),
                       "Removed: GPS, device model, date")
        XCTAssertEqual(TransferLine.metadata(2, bundle: en, locale: Locale(identifier: "en")), "Removed: device model")
        XCTAssertNil(TransferLine.metadata(0, bundle: en, locale: Locale(identifier: "en")))
    }

    func testSizesBeforeAndAfterCompression() throws {
        let (fr, en) = (try bundle("fr"), try bundle("en"))
        XCTAssertEqual(TransferLine.sizes(original: 4_299_161, sent: 1_258_291, bundle: fr, locale: Locale(identifier: "fr")),
                       "4,1 Mo avant compression · 1,2 Mo envoyés")
        XCTAssertEqual(TransferLine.sizes(original: 4_299_161, sent: 1_258_291, bundle: en, locale: Locale(identifier: "en")),
                       "4.1 MB before compression · 1.2 MB sent")
        // H-V19: the signature's separator, as in the line above it.
        XCTAssertEqual(TransferLine.sizes(original: 2_202_010, sent: 47_104, bundle: fr, locale: Locale(identifier: "fr")),
                       "2,1 Mo avant compression · 46 Ko envoyés")
        XCTAssertEqual(TransferLine.spokenSizes(original: 4_299_161, sent: 1_258_291, bundle: fr, locale: Locale(identifier: "fr")),
                       "4,1 mégaoctets avant compression, 1,2 mégaoctets envoyés")
    }

    func testSectionTitleNamesTheKind() throws {
        let fr = try bundle("fr"), en = try bundle("en")
        XCTAssertEqual(TransferLine.title([photo()], bundle: en, locale: Locale(identifier: "en")), "Photo")
        XCTAssertEqual(TransferLine.title([photo(), photo()], bundle: en, locale: Locale(identifier: "en")), "2 photos")
        XCTAssertEqual(TransferLine.title([photo(), photo(), photo()], bundle: fr, locale: Locale(identifier: "fr")), "3 photos")
    }

    /// F21: the kit's words for videos and mixed albums.
    func testSectionTitleForVideos() throws {
        let fr = try bundle("fr"), loc = Locale(identifier: "fr")
        XCTAssertEqual(TransferLine.title([video()], bundle: fr, locale: loc), "Vidéo")
        XCTAssertEqual(TransferLine.title([video(), video()], bundle: fr, locale: loc), "2 vidéos")
        XCTAssertEqual(TransferLine.title([photo(), video()], bundle: fr, locale: loc), "2 éléments")
        let en = try bundle("en"), eloc = Locale(identifier: "en")
        XCTAssertEqual(TransferLine.title([video(), video()], bundle: en, locale: eloc), "2 videos")
        XCTAssertEqual(TransferLine.title([photo(), video()], bundle: en, locale: eloc), "2 items")
    }

    /// Task 4: a voice is a "Voice message" in the kit's words.
    func testSectionTitleForAVoice() throws {
        var voice = photo()
        voice.kind = .voice
        voice.mime = "audio/mp4"
        XCTAssertEqual(TransferLine.title([voice], bundle: try bundle("fr"), locale: Locale(identifier: "fr")), "Message vocal")
        XCTAssertEqual(TransferLine.title([voice], bundle: try bundle("en"), locale: Locale(identifier: "en")), "Voice message")
        XCTAssertEqual(TransferLine.title([voice, photo()], bundle: try bundle("fr"), locale: Locale(identifier: "fr")),
                       "Pièces jointes", "a voice in a mixed album (a modified client)")
    }

    /// Task 6 (partie F): a lone file is a "File" in the kit's words; a
    /// file with anything else stays "Attachments".
    func testTitleFile() throws {
        var file = photo()
        file.kind = .file
        file.mime = "application/pdf"
        file.fileName = "Rapport.pdf"
        XCTAssertEqual(TransferLine.title([file], bundle: try bundle("en"), locale: Locale(identifier: "en")), "File")
        XCTAssertEqual(TransferLine.title([file], bundle: try bundle("fr"), locale: Locale(identifier: "fr")), "Fichier")
        XCTAssertEqual(TransferLine.title([file, photo()], bundle: try bundle("en"), locale: Locale(identifier: "en")),
                       "Attachments")
    }

    private func video() -> AttachmentInfo {
        var info = photo()
        info.kind = .video
        info.mime = "video/mp4"
        info.durationMs = 3_000
        return info
    }
}
