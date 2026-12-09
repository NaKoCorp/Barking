import Foundation
import UniformTypeIdentifiers
import XCTest
@testable import BarkingKit

/// The share extension's intake (spec partie G, rulings "kinds", "text and
/// URLs", "limits", "staging"): each provider is classified by its type,
/// at most 10 items are loaded, each is checked against 200 MB before and
/// after its copy into `session/<id>`, and the session goes on discard.
final class ShareIntakeTests: XCTestCase {
    private var session: URL!
    private var sources: URL!

    override func setUpWithError() throws {
        let tmp = FileManager.default.temporaryDirectory
        session = tmp.appending(path: "share-session-\(UUID().uuidString)", directoryHint: .isDirectory)
        sources = tmp.appending(path: "share-sources-\(UUID().uuidString)", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: sources, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: session)
        try? FileManager.default.removeItem(at: sources)
    }

    // MARK: Sources

    private func file(_ name: String, count: Int = 16) throws -> URL {
        let url = sources.appending(path: name)
        try Data((0..<count).map { UInt8(truncatingIfNeeded: $0 &* 13 &+ 5) }).write(to: url)
        return url
    }

    /// A sparse file of `size` bytes: a 200 MB fixture costs no disk.
    private func sparse(_ name: String, size: UInt64) throws -> URL {
        let url = sources.appending(path: name)
        XCTAssertTrue(FileManager.default.createFile(atPath: url.path, contents: nil))
        let handle = try FileHandle(forWritingTo: url)
        try handle.truncate(atOffset: size)
        try handle.close()
        return url
    }

    /// A provider that hands `url` as a file of `type`; `loads` counts the
    /// times its file was asked for.
    private func fileProvider(_ url: URL, type: UTType, loads: Counter? = nil) -> NSItemProvider {
        let provider = NSItemProvider()
        provider.registerFileRepresentation(forTypeIdentifier: type.identifier, visibility: .all) { done in
            loads?.add()
            done(url, false, nil)
            return nil
        }
        return provider
    }

    private func sessionEntries() -> [String] {
        ((try? FileManager.default.contentsOfDirectory(atPath: session.path)) ?? []).sorted()
    }

    // MARK: Kinds

    func testKinds() throws {
        let png = fileProvider(try file("a.png"), type: .png)
        let mov = try XCTUnwrap(NSItemProvider(contentsOf: try file("b.mov")))
        let pdf = try XCTUnwrap(NSItemProvider(contentsOf: try file("c.pdf")))
        let web = NSItemProvider(object: try XCTUnwrap(URL(string: "https://x")) as NSURL)
        let text = NSItemProvider(object: "Titre" as NSString)
        let jpg = try XCTUnwrap(NSItemProvider(contentsOf: try file("d.jpg")))

        XCTAssertEqual(ShareIntake.kind(for: png), .attachment(.photo))
        XCTAssertEqual(ShareIntake.kind(for: mov), .attachment(.video))
        XCTAssertEqual(ShareIntake.kind(for: pdf), .attachment(.file))
        XCTAssertEqual(ShareIntake.kind(for: web), .text)
        XCTAssertEqual(ShareIntake.kind(for: text), .text)
        XCTAssertEqual(ShareIntake.kind(for: jpg), .attachment(.photo))
    }

    /// A text file from Files is a file, not the message's text.
    func testTextFileIsAFile() throws {
        let txt = try XCTUnwrap(NSItemProvider(contentsOf: try file("notes.txt")))
        XCTAssertEqual(ShareIntake.kind(for: txt), .attachment(.file))
    }

    // MARK: Text

    func testURLAndTextPrefill() async throws {
        let text = NSItemProvider(object: "Titre" as NSString)
        let web = NSItemProvider(object: try XCTUnwrap(URL(string: "https://example.org")) as NSURL)
        let intake = ShareIntake(session: session)

        let loaded = intake.load([text, web])
        let prefill = await intake.text(from: [text, web])

        XCTAssertTrue(loaded.items.isEmpty)
        XCTAssertFalse(loaded.overflow)
        XCTAssertEqual(prefill, "https://example.org\nTitre")
    }

    // MARK: Limits

    func testOverTenItemsNotLoaded() async throws {
        let loads = Counter()
        let image = try file("p.png")
        let providers = (0..<12).map { _ in fileProvider(image, type: .png, loads: loads) }
        let intake = ShareIntake(session: session)

        let loaded = intake.load(providers)

        XCTAssertEqual(loaded.items.map(\.id), Array(0..<10))
        XCTAssertTrue(loaded.overflow)
        XCTAssertTrue(loaded.items.allSatisfy { $0.state == .copying && $0.kind == .photo })
        XCTAssertEqual(loads.value, 0)

        for item in loaded.items {
            let copied = await intake.copy(item, from: providers[item.id])
            guard case .ready = copied.state else { return XCTFail("item \(item.id): \(copied.state)") }
        }
        XCTAssertEqual(loads.value, 10)
        XCTAssertEqual(sessionEntries(), (0..<10).map(String.init).sorted())
    }

    func testOverLimitRefusedBeforeCopy() async throws {
        let big = try sparse("big.pdf", size: 209_715_201)
        let provider = fileProvider(big, type: .pdf)
        let intake = ShareIntake(session: session)
        let item = try XCTUnwrap(intake.load([provider]).items.first)

        let copied = await intake.copy(item, from: provider)

        XCTAssertEqual(copied.state, .failed(.tooLarge))
        XCTAssertEqual(sessionEntries(), [])
        XCTAssertFalse(FileManager.default.fileExists(atPath: session.path), "refused before any copy")
    }

    func testExactLimitAccepted() async throws {
        let exact = try sparse("exact.pdf", size: 209_715_200)
        let provider = fileProvider(exact, type: .pdf)
        let intake = ShareIntake(session: session)
        let item = try XCTUnwrap(intake.load([provider]).items.first)

        let copied = await intake.copy(item, from: provider)

        let staged = session.appending(path: "0")
        XCTAssertEqual(copied.state, .ready(staged, bytes: 209_715_200))
        XCTAssertEqual(sessionEntries(), ["0"])
    }

    func testUnreadable() async throws {
        let provider = NSItemProvider()
        provider.registerFileRepresentation(forTypeIdentifier: UTType.pdf.identifier, visibility: .all) { done in
            done(nil, false, CocoaError(.fileReadNoPermission))
            return nil
        }
        let intake = ShareIntake(session: session)
        let item = try XCTUnwrap(intake.load([provider]).items.first)

        let copied = await intake.copy(item, from: provider)

        XCTAssertEqual(copied.state, .failed(.unreadable))
        XCTAssertEqual(sessionEntries(), [])
    }

    // MARK: Staging

    /// The name comes from `suggestedName`, cleaned; the MIME from its
    /// extension; the copy is excluded from backups and keeps the bytes.
    func testNameMimeAndCopy() async throws {
        let source = try file("tmp-1234.bin", count: 100)
        let provider = fileProvider(source, type: .pdf)
        provider.suggestedName = "Rapport\u{202E}  2026.pdf"
        let intake = ShareIntake(session: session)
        let item = try XCTUnwrap(intake.load([provider]).items.first)

        let copied = await intake.copy(item, from: provider)

        XCTAssertEqual(copied.id, 0)
        XCTAssertEqual(copied.kind, .file)
        XCTAssertEqual(copied.fileName, "Rapport 2026.pdf")
        XCTAssertEqual(copied.mime, "application/pdf")
        guard case let .ready(url, bytes) = copied.state else { return XCTFail("\(copied.state)") }
        XCTAssertEqual(bytes, 100)
        XCTAssertEqual(try Data(contentsOf: url), try Data(contentsOf: source))
        XCTAssertEqual(try url.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
    }

    /// Without a suggested name, the file's own last component is used.
    func testNameFromFileWithoutSuggestion() async throws {
        let provider = fileProvider(try file("Facture.pdf"), type: .pdf)
        let intake = ShareIntake(session: session)
        let item = try XCTUnwrap(intake.load([provider]).items.first)

        let copied = await intake.copy(item, from: provider)

        XCTAssertEqual(copied.fileName, "Facture.pdf")
        XCTAssertEqual(copied.mime, "application/pdf")
    }

    func testDiscardRemovesSession() async throws {
        let provider = fileProvider(try file("a.png"), type: .png)
        let intake = ShareIntake(session: session)
        let item = try XCTUnwrap(intake.load([provider]).items.first)
        _ = await intake.copy(item, from: provider)
        XCTAssertTrue(FileManager.default.fileExists(atPath: session.path))

        intake.discard()

        XCTAssertFalse(FileManager.default.fileExists(atPath: session.path))
    }
}
