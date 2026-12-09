import BarkingKit
import SwiftUI
import XCTest
@testable import Barking

/// The file bubble (plan partie F, Task 6; Review Focus 1 and 5): what it
/// shows in each phase, a hostile name from a modified client, and what
/// VoiceOver says (the pure `FileBubble.spoken`, never a view).
final class FileBubbleTests: XCTestCase {
    private let fr = Locale(identifier: "fr")
    private let en = Locale(identifier: "en")
    private let code = "chevron.left.forwardslash.chevron.right"

    // MARK: Helpers

    private func bundle(_ lang: String) throws -> Bundle {
        let path = try XCTUnwrap(Bundle.main.path(forResource: lang, ofType: "lproj"))
        return try XCTUnwrap(Bundle(path: path))
    }

    /// French puts a no-break space between a number and its unit.
    private func plain(_ text: String) -> String {
        text.replacingOccurrences(of: "\u{00A0}", with: " ").replacingOccurrences(of: "\u{202F}", with: " ")
    }

    private func file(_ phase: AttachmentPhase, name: String? = "Rapport final.pdf", mime: String = "application/pdf",
                      path: String? = "/tmp/file", size: UInt64 = 2_411_725, done: UInt64 = 0,
                      asksLeft: UInt8 = 3) -> AttachmentInfo {
        AttachmentInfo(index: 0, kind: .file, rawKind: 8, phase: phase, size: size, doneBytes: done, mime: mime,
                       width: 0, height: 0, durationMs: nil, waveform: nil, fileName: name, blurhash: nil,
                       path: path, holders: 3, expiresAt: 0, erasedAt: nil, originalBytes: size, stripped: 0,
                       auto: false, asksLeft: asksLeft)
    }

    private func content(_ info: AttachmentInfo) -> FileBubbleContent {
        FileBubble.content(info: info, local: nil, phase: AlbumPhase.of([info], preparing: false))
    }

    // MARK: Tests

    func testContentPhases() {
        XCTAssertEqual(content(file(.ready)), .open)
        XCTAssertEqual(content(file(.uploading, done: 1_000)),
                       .transfer(.uploading(done: 1_000, total: 2_411_725)),
                       "my uploading file has its path but shows the ring (Open question 6)")
        XCTAssertEqual(content(file(.sent)), .open)
        XCTAssertEqual(content(file(.toDownload, path: nil)), .transfer(.toDownload(total: 2_411_725)))
        XCTAssertEqual(content(file(.downloading, path: nil, done: 500)),
                       .transfer(.downloading(done: 500, total: 2_411_725)))
        XCTAssertEqual(content(file(.failed, path: nil)), .failed)
        XCTAssertEqual(content(file(.expired, path: nil, asksLeft: 2)), .expired(asksLeft: 2))
        XCTAssertEqual(content(file(.unavailable, path: nil)), .unavailable)
        XCTAssertEqual(content(file(.ready, path: nil)), .unavailable, "ready without its file opens nothing")

        let local = LocalItem(id: UUID(), kind: .file, width: 0, height: 0, blurhash: nil, durationMs: nil,
                              progress: nil, fileName: "a.pdf", bytes: 10)
        XCTAssertEqual(FileBubble.content(info: nil, local: local, phase: .preparing(progress: nil)), .preparing)
    }

    /// A shared file the app has not prepared yet (partie G): "Preparing"
    /// with its name, and the album's cancel as a named action (C-T10);
    /// a tap does nothing.
    func testQueuedFileCancels() throws {
        let queued = file(.preparing, path: "/s/source")
        XCTAssertEqual(content(queued), .queued)
        XCTAssertEqual(FileBubble.actions(.queued, askOutcome: nil), [.album(.cancel)])
        XCTAssertNil(FileBubble.defaultAction(.queued, askOutcome: nil))
        XCTAssertEqual(FileBubble.name(info: queued, local: nil), "Rapport final.pdf")
        let fr = try bundle("fr")
        let spoken = FileBubble.spoken(content: .queued, name: "Rapport final.pdf", bytes: nil, outgoing: true,
                                       webContent: false, bundle: fr, locale: Locale(identifier: "fr"))
        XCTAssertEqual(spoken.value, String(localized: "preparing", bundle: fr, locale: Locale(identifier: "fr")))
        XCTAssertEqual(FileBubble.identifier(.queued), "fileBubble.queued")
    }

    func testLoneFileOnly() {
        let one = file(.ready)
        XCTAssertNotNil(FileBubble.lone(attachments: [one], preparing: nil))
        XCTAssertNil(FileBubble.lone(attachments: [one, one], preparing: nil))
        var photo = one
        photo.kind = .photo
        XCTAssertNil(FileBubble.lone(attachments: [photo], preparing: nil))
        XCTAssertNil(FileBubble.lone(attachments: [], preparing: nil))
        let local = LocalItem(id: UUID(), kind: .file, width: 0, height: 0, blurhash: nil, durationMs: nil,
                              progress: nil, fileName: "a.pdf", bytes: 10)
        XCTAssertEqual(FileBubble.lone(attachments: [], preparing: [local])?.local, local)
        let voice = LocalItem(id: UUID(), kind: .voice, width: 0, height: 0, blurhash: nil, durationMs: 1,
                              progress: nil)
        XCTAssertNil(FileBubble.lone(attachments: [], preparing: [voice]))
    }

    /// Review Focus 5: a received 12 MiB file waits for a tap, its size said.
    func testToDownloadShowsSize() throws {
        let info = file(.toDownload, path: nil, size: 12 << 20)
        let phase = AlbumPhase.of([info], preparing: false)
        XCTAssertEqual(phase.label(bundle: try bundle("en"), locale: en), "Tap to download · 12 MB")
        let shown = content(info)
        XCTAssertEqual(FileBubble.defaultAction(shown, askOutcome: nil), .album(.download))
        XCTAssertEqual(FileBubble.identifier(shown), "fileBubble.toDownload")
    }

    /// Review Focus 1, Swift side: the name is cleaned again for display,
    /// the true extension shows, and a name with nothing left reads "File".
    func testHostileNameDisplays() throws {
        let enB = try bundle("en")
        let hostile = file(.ready, name: "x\u{202E}cod.exe", mime: "application/octet-stream")
        XCTAssertEqual(FileBubble.displayName(info: hostile, local: nil, locale: en), "xcod.exe")
        let meta = FileBubble.meta(info: hostile, local: nil, bundle: enB, locale: en)
        XCTAssertTrue(meta.figures.contains("EXE"), meta.text)
        XCTAssertEqual(meta.text, "EXE · 2.3 MB")

        let unnamed = file(.ready, name: nil)
        XCTAssertEqual(FileBubble.displayName(info: unnamed, local: nil, locale: en), "File")
        XCTAssertEqual(FileBubble.displayName(info: unnamed, local: nil, locale: fr), "Fichier")
        let invisible = file(.ready, name: "\u{2066}")
        XCTAssertEqual(FileBubble.displayName(info: invisible, local: nil, locale: en), "File")
        XCTAssertEqual(FileBubble.meta(info: unnamed, local: nil, bundle: enB, locale: en).text, "2.3 MB",
                       "no extension: the size alone")

        // A lying MIME is web content (T2 ruling: MIME or export extension),
        // and the icon says what a tap does: the share sheet.
        let lying = file(.ready, name: "a.pdf", mime: "text/html")
        XCTAssertTrue(FileBubble.webContent(info: lying, local: nil))
        XCTAssertEqual(FileBubble.symbol(info: lying, local: nil), code)
        XCTAssertEqual(FileBubble.symbol(info: file(.ready, name: "a.pdf"), local: nil), "doc.richtext")
        XCTAssertFalse(FileBubble.webContent(info: file(.ready, name: "a.pdf"), local: nil))
        XCTAssertEqual(FileBubble.symbol(info: file(.ready, name: "page.HTML", mime: "application/octet-stream"),
                                         local: nil), code)
    }

    func testSpoken() throws {
        let frB = try bundle("fr")
        let ready = FileBubble.spoken(content: .open, name: "Rapport final.pdf", bytes: 2_411_725, outgoing: false,
                                      webContent: false, bundle: frB, locale: fr)
        XCTAssertEqual(plain(ready.label), "Fichier, Rapport final.pdf, 2,3 mégaoctets")
        XCTAssertEqual(ready.value, "téléchargé")
        XCTAssertEqual(ready.hint, "Touche deux fois pour ouvrir le fichier")
        XCTAssertTrue(ready.actions.contains(.open))

        let sent = FileBubble.spoken(content: .open, name: "Rapport final.pdf", bytes: 2_411_725, outgoing: true,
                                     webContent: false, bundle: frB, locale: fr)
        XCTAssertEqual(sent.value, "envoyé")

        let web = FileBubble.spoken(content: .open, name: "page.html", bytes: 2_000, outgoing: false,
                                    webContent: true, bundle: frB, locale: fr)
        XCTAssertEqual(web.hint, "Touche deux fois pour partager le fichier")

        let expired = FileBubble.spoken(content: .expired(asksLeft: 2), name: "a.pdf", bytes: 10, outgoing: false,
                                        webContent: false, bundle: frB, locale: fr)
        XCTAssertEqual(expired.value, "expiré")

        for phase in [AlbumPhase.uploading(done: 1, total: 10), .downloading(done: 1, total: 10)] {
            let transfer = FileBubble.spoken(content: .transfer(phase), name: "a.pdf", bytes: 10, outgoing: false,
                                             webContent: false, bundle: frB, locale: fr)
            XCTAssertTrue(transfer.actions.contains(.album(.cancel)))
            XCTAssertFalse(transfer.actions.contains(.open))
            XCTAssertNil(transfer.hint)
            XCTAssertNil(FileBubble.defaultAction(.transfer(phase), askOutcome: nil), "a double-tap never cancels")
        }

        let unnamed = FileBubble.spoken(content: .open, name: nil, bytes: 2_411_725, outgoing: false,
                                        webContent: false, bundle: frB, locale: fr)
        XCTAssertEqual(plain(unnamed.label), "Fichier, 2,3 mégaoctets")
    }

    func testDefaultActionNeverCancels() {
        XCTAssertEqual(FileBubble.defaultAction(.open, askOutcome: nil), .open)
        XCTAssertEqual(FileBubble.defaultAction(.failed, askOutcome: nil), .album(.retry))
        XCTAssertEqual(FileBubble.defaultAction(.expired(asksLeft: 1), askOutcome: nil), .album(.askAgain))
        XCTAssertNil(FileBubble.defaultAction(.expired(asksLeft: 0), askOutcome: nil))
        XCTAssertNil(FileBubble.defaultAction(.unavailable, askOutcome: nil))
        XCTAssertNil(FileBubble.defaultAction(.preparing, askOutcome: nil))
    }

    func testIdentifiers() {
        XCTAssertEqual(FileBubble.identifier(.open), "fileBubble.open")
        XCTAssertEqual(FileBubble.identifier(.transfer(.uploading(done: 0, total: 1))), "fileBubble.uploading")
        XCTAssertEqual(FileBubble.identifier(.transfer(.downloading(done: 0, total: 1))), "fileBubble.downloading")
        XCTAssertEqual(FileBubble.identifier(.transfer(.toDownload(total: 1))), "fileBubble.toDownload")
        XCTAssertEqual(FileBubble.identifier(.failed), "fileBubble.failed")
        XCTAssertEqual(FileBubble.identifier(.expired(asksLeft: 0)), "fileBubble.expired")
        XCTAssertEqual(FileBubble.identifier(.unavailable), "fileBubble.unavailable")
        XCTAssertEqual(FileBubble.identifier(.preparing), "fileBubble.preparing")
    }

    /// H-V6: while a file goes up or down, its ring sits inside the type
    /// square, which stays a `Radius.chip` square on `surfaceAlt`.
    func testIconStaysSquareWhileTransferring() {
        let uploading = content(file(.uploading, done: 1_000))
        let downloading = content(file(.downloading, path: nil, done: 500))
        for state in [uploading, downloading] {
            XCTAssertEqual(FileBubble.slot(state), .ring)
            XCTAssertEqual(FileBubble.ground(FileBubble.slot(state)), .square(radius: Radius.chip))
        }
        XCTAssertEqual(FileBubble.ground(FileBubble.slot(.open)), .square(radius: Radius.chip))
        XCTAssertEqual(FileBubble.ground(.retry), .warn(radius: Radius.chip))
    }

    /// C#14: a shared file not prepared yet shows the short indeterminate
    /// ring around its cancel; mine, before the core has it, the ring alone.
    func testPreparingShowsShortRing() {
        XCTAssertEqual(FileBubble.slot(content(file(.preparing, path: "/s/source"))), .shortRing(cancel: true))
        XCTAssertEqual(FileBubble.slot(.preparing), .shortRing(cancel: false))
        XCTAssertEqual(FileBubble.ground(.shortRing(cancel: true)), .square(radius: Radius.chip))
    }

    /// Review Minor 4 and the controller's rulings: rendered, at the
    /// default size a failed open and the transfer states keep the
    /// bubble's height; from AX1 they wrap and may grow it (ruling (c)).
    @MainActor
    func testFileHeightSteadyWhenOpenFails() {
        func height(_ given: AttachmentInfo? = nil, outgoing: Bool = false, openFailed: Bool = false,
                    size: DynamicTypeSize) -> CGFloat {
            let info = given ?? file(.ready)
            let bubble = FileBubble(info: info, local: nil, outgoing: outgoing,
                                    phase: AlbumPhase.of([info], preparing: false), caption: "",
                                    openFailed: openFailed, onAction: { _ in })
                .environment(\.dynamicTypeSize, size)
                .environment(\.locale, fr)
            return UIHostingController(rootView: bubble)
                .sizeThatFits(in: CGSize(width: 390, height: CGFloat.greatestFiniteMagnitude)).height
        }
        XCTAssertEqual(height(openFailed: true, size: .large), height(size: .large), accuracy: 0.5, "failed open")
        for size in [DynamicTypeSize.large, .accessibility3] {
            let ready = height(size: size)
            let toDownload = height(file(.toDownload, path: nil, size: 48 << 20), size: size)
            let downloading = height(file(.downloading, path: nil, size: 48 << 20, done: 12 << 20), size: size)
            let uploading = height(file(.uploading, size: 48 << 20, done: 12 << 20), outgoing: true, size: size)
            let sent = height(file(.sent), outgoing: true, size: size)
            if size == .large {
                XCTAssertEqual(toDownload, ready, accuracy: 0.5, "to download at \(size)")
                XCTAssertEqual(downloading, ready, accuracy: 0.5, "downloading at \(size)")
                XCTAssertEqual(uploading, sent, accuracy: 0.5, "uploading at \(size)")
            } else {
                // Ruling (c): from AX1 the line wraps and may grow its bubble.
                XCTAssertGreaterThanOrEqual(downloading, ready, "the progress wraps, never cut, at \(size)")
                XCTAssertGreaterThanOrEqual(toDownload, downloading, "to download wraps, never cut, at \(size)")
            }
        }
    }

    /// C#3, Review Focus 4: "Couldn’t open this file" takes the meta line's
    /// slot; no row is added, so the bubble keeps its height.
    func testFileErrorKeepsHeight() throws {
        let open = content(file(.ready))
        XCTAssertEqual(open, .open)
        XCTAssertEqual(FileBubble.rows(open, openFailed: false), [.name, .meta(.state)])
        XCTAssertEqual(FileBubble.rows(open, openFailed: true), [.name, .meta(.error)])
        XCTAssertEqual(FileBubble.rows(.failed, openFailed: true), [.name, .meta(.state)])
        XCTAssertEqual(FileBubble.errorText(bundle: try bundle("fr"), locale: fr), "Impossible d’ouvrir ce fichier")
        XCTAssertEqual(FileBubble.errorText(bundle: try bundle("en"), locale: en), "Couldn’t open this file")
    }
}
