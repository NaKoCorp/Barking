import BarkingKit
import XCTest
@testable import Barking

/// Opening a file (plan partie F, Task 7): a confined copy named after the
/// file in a fresh folder under `root`, Quick Look or the share sheet for
/// web content, the copy gone once closed or once its message is.
@MainActor
final class FileOpenerTests: XCTestCase {
    private var root: URL!
    private var source: URL!
    private let bytes = Data("%PDF-1.4 barking".utf8)

    override func setUp() async throws {
        let base = FileManager.default.temporaryDirectory.appending(path: "FileOpenerTests-\(UUID().uuidString)")
        root = base.appending(path: "prep", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        // Stands in for the core's `…/file`.
        let core = base.appending(path: "core", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: core, withIntermediateDirectories: true)
        source = core.appending(path: "file")
        try bytes.write(to: source)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: root.deletingLastPathComponent())
    }

    private func info(name: String?, mime: String = "application/pdf", index: UInt8 = 0,
                      path: String? = nil, phase: AttachmentPhase = .ready) -> AttachmentInfo {
        AttachmentInfo(index: index, kind: .file, rawKind: 8, phase: phase, size: UInt64(bytes.count),
                       doneBytes: UInt64(bytes.count), mime: mime, width: 0, height: 0, durationMs: nil,
                       waveform: nil, fileName: name, blurhash: nil, path: path ?? source.path, holders: 3,
                       expiresAt: 0, erasedAt: nil, originalBytes: nil, stripped: 0, auto: false, asksLeft: 3)
    }

    private func item(_ id: Int64, _ attachments: [AttachmentInfo]) -> ConversationModel.Item {
        ConversationModel.Item(id: id, outgoing: false, text: "", at: .now, attachments: attachments)
    }

    private func opener() -> FileOpener {
        let root = self.root!
        return FileOpener(root: { root })
    }

    /// The folders `root` holds.
    private func folders() throws -> [URL] {
        try FileManager.default.contentsOfDirectory(at: root, includingPropertiesForKeys: nil)
    }

    private func shown(_ opener: FileOpener) -> URL? { opener.preview ?? opener.share }

    // MARK: The copy (Review Focus 1)

    func testHostileComponentStaysInFolder() throws {
        for name in ["../../etc/passwd", "/abs", "..", "a\u{202E}b.txt"] {
            let copy = try FileExport.copy(of: source, name: name, mime: "application/octet-stream", into: root)
            let folder = copy.deletingLastPathComponent()
            XCTAssertEqual(folder.deletingLastPathComponent().standardizedFileURL.pathComponents,
                           root.standardizedFileURL.pathComponents, name)
            XCTAssertNotNil(UUID(uuidString: folder.lastPathComponent), name)
            XCTAssertFalse(copy.lastPathComponent.contains("/"), name)
            XCTAssertFalse(copy.lastPathComponent.unicodeScalars.contains("\u{202E}"), name)
            XCTAssertEqual(try Data(contentsOf: copy), bytes, name)
            XCTAssertTrue(FileManager.default.fileExists(atPath: source.path), name)
        }
        XCTAssertEqual(try folders().count, 4, "a fresh folder for each copy")
    }

    func testConfinedRefusesEscape() throws {
        let folder = root.appending(path: "f", directoryHint: .isDirectory)
        for component in ["../x", "a/b", "", ".", "..", "a\0b.pdf", "\0"] {
            XCTAssertThrowsError(try FileExport.confined(component, in: folder), component) {
                XCTAssertEqual($0 as? FileExportError, .outside, component)
            }
        }
        let url = try FileExport.confined("a.pdf", in: folder)
        XCTAssertEqual(url.lastPathComponent, "a.pdf")
        XCTAssertEqual(url.deletingLastPathComponent().standardizedFileURL.pathComponents,
                       folder.standardizedFileURL.pathComponents)
    }

    func testRemoveOnlyUnderRoot() throws {
        let outside = root.deletingLastPathComponent().appending(path: "outside", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: outside, withIntermediateDirectories: true)
        let file = outside.appending(path: "a.pdf")
        try bytes.write(to: file)
        FileExport.remove(file, root: root)
        XCTAssertTrue(FileManager.default.fileExists(atPath: file.path), "a folder outside root is left")
        // Nor root itself, for a file directly in it.
        let direct = root.appending(path: "a.pdf")
        try bytes.write(to: direct)
        FileExport.remove(direct, root: root)
        XCTAssertTrue(FileManager.default.fileExists(atPath: direct.path), "root is never removed")
        // A copy's folder goes.
        let copy = try FileExport.copy(of: source, name: "a.pdf", mime: "application/pdf", into: root)
        FileExport.remove(copy, root: root)
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.deletingLastPathComponent().path))
    }

    // MARK: Routing (Review Focus 3)

    func testWebTypesShareInsteadOfPreview() throws {
        for name in ["page.html", "x.svg", "a.xml", "A.HTML"] {
            let opener = opener()
            opener.open(info(name: name, mime: "application/octet-stream"), messageId: 7)
            let copy = try XCTUnwrap(opener.share, name)
            XCTAssertNil(opener.preview, name)
            opener.share = nil
            opener.closed(copy)
        }
        for name in ["a.pdf", "a.zip"] {
            let opener = opener()
            opener.open(info(name: name, mime: "application/octet-stream"), messageId: 7)
            let copy = try XCTUnwrap(opener.preview, name)
            XCTAssertNil(opener.share, name)
            XCTAssertEqual(copy.lastPathComponent, name)
            opener.preview = nil
            opener.closed(copy)
        }
    }

    /// The MIME never adds an extension outside the allowlist; web by MIME
    /// still goes to the share sheet (T2 ruling: `FileType.isWeb`, the
    /// bubble's icon agrees).
    func testMimeNeverChoosesOutsideAllowlist() {
        let html = opener()
        html.open(info(name: "report", mime: "text/html"), messageId: 7)
        XCTAssertEqual(html.share?.lastPathComponent, "report")
        XCTAssertNil(html.preview)
        XCTAssertTrue(FileType.isWeb(name: "report", mime: "text/html"))

        let pdf = opener()
        pdf.open(info(name: "report", mime: "application/pdf"), messageId: 7)
        XCTAssertEqual(pdf.preview?.lastPathComponent, "report.pdf")
        XCTAssertNil(pdf.share)
    }

    // MARK: Closing (Review Focus 4)

    func testCopyRemovedOnClose() throws {
        let opener = opener()
        opener.open(info(name: "Rapport annuel 2026.pdf"), messageId: 7)
        let copy = try XCTUnwrap(opener.preview)
        XCTAssertEqual(copy.lastPathComponent, "Rapport annuel 2026.pdf")
        XCTAssertTrue(FileManager.default.fileExists(atPath: copy.path))
        XCTAssertEqual(opener.opened?.messageId, 7)
        opener.preview = nil
        opener.closed(copy)
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.deletingLastPathComponent().path))
        XCTAssertEqual(try folders(), [])
        XCTAssertNil(opener.opened)
        // Idempotent: a binding's `onChange` calls it once more.
        opener.closed(copy)
        XCTAssertTrue(FileManager.default.fileExists(atPath: source.path), "the core's file stays")
    }

    /// A file opened over another (the share sheet's web page, then a PDF
    /// in Quick Look): the share binding's late `onChange` for the page
    /// closes the page's copy only, never the PDF now shown (F7-3).
    func testReplacedCopyIsNotClosedByTheOldOnesClose() throws {
        let opener = opener()
        opener.open(info(name: "page.html", index: 1), messageId: 7)
        let page = try XCTUnwrap(opener.share)
        opener.open(info(name: "a.pdf"), messageId: 8)
        let pdf = try XCTUnwrap(opener.preview)
        XCTAssertNil(opener.share)
        XCTAssertFalse(FileManager.default.fileExists(atPath: page.path), "the page's copy went on replace")

        opener.closed(page)
        XCTAssertTrue(FileManager.default.fileExists(atPath: pdf.path), "the PDF shown keeps its copy")
        XCTAssertEqual(opener.opened?.messageId, 8)
        XCTAssertEqual(try folders().count, 1)

        opener.preview = nil
        opener.closed(pdf)
        XCTAssertNil(opener.opened)
        XCTAssertEqual(try folders(), [])
    }

    func testClosesAndRemovesCopyWhenGone() throws {
        let ready = info(name: "a.pdf")
        var expired = ready
        expired.path = nil
        expired.phase = .expired

        for items in [[item(8, [ready])], [item(7, [expired])]] {
            let opener = opener()
            opener.open(ready, messageId: 7)
            XCTAssertNotNil(opener.preview)
            opener.closeIfGone(items)
            XCTAssertNil(opener.preview)
            XCTAssertNil(opener.share)
            XCTAssertNil(opener.opened)
            XCTAssertEqual(try folders(), [])
        }

        let opener = opener()
        opener.open(ready, messageId: 7)
        opener.closeIfGone([item(7, [ready])])
        XCTAssertNotNil(opener.preview, "still Ready: it stays open")
        XCTAssertEqual(try folders().count, 1)
        // The share sheet closes too.
        let web = self.opener()
        web.open(info(name: "page.html"), messageId: 9)
        web.closeIfGone([])
        XCTAssertNil(web.share)
    }

    /// The conversation's wiring: the model is observed (not the covered
    /// view), so the file closes once its message is erased.
    func testWatchClosesWhenMessageGoes() async throws {
        let ready = info(name: "a.pdf")
        let d = FakeDevice()
        d.messageList = ["b": [Message(id: 7, outgoing: false, body: "", at: 1, attachments: [ready])]]
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none)]
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: FakePreparations().prepare, background: { _, _ in {} })
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        await m.observeChanges()
        let opener = opener()
        opener.open(try XCTUnwrap(m.items.first?.attachments.first), messageId: 7)
        opener.closeWhenGone(in: m)
        XCTAssertNotNil(opener.preview, "still here: it stays open")
        d.messageList = ["b": []]
        try await core.cancelAttachment(7, index: 0, contact: "b")
        await poll { opener.preview == nil }
        XCTAssertNil(opener.preview)
        XCTAssertNil(opener.opened)
        XCTAssertEqual(try folders(), [])
    }

    func testNoPathDoesNothing() throws {
        let opener = opener()
        var none = info(name: "a.pdf")
        none.path = nil
        opener.open(none, messageId: 7)
        XCTAssertNil(shown(opener))
        XCTAssertNil(opener.opened)
        XCTAssertNil(opener.failed)
        XCTAssertEqual(try folders(), [])
    }

    func testFailureFlag() {
        struct NoRoot: Error {}
        let failing = FileOpener(root: { throw NoRoot() })
        failing.open(info(name: "a.pdf", index: 0), messageId: 7)
        XCTAssertEqual(failing.failed?.messageId, 7)
        XCTAssertEqual(failing.failed?.index, 0)
        XCTAssertNil(shown(failing))
        XCTAssertNil(failing.opened)

        // A source that is gone fails too, and leaves no folder behind.
        let opener = opener()
        opener.open(info(name: "a.pdf", path: root.appending(path: "missing").path), messageId: 7)
        XCTAssertEqual(opener.failed?.messageId, 7)
        XCTAssertNil(shown(opener))
        XCTAssertEqual(try? folders(), [])
        // The next open clears it.
        opener.open(info(name: "a.pdf"), messageId: 8)
        XCTAssertNil(opener.failed)
        XCTAssertNotNil(opener.preview)
    }
}
