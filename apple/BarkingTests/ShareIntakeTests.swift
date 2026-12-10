import AVFoundation
import CoreGraphics
import Foundation
import ImageIO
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

    /// An image of `width` x `height` pixels, drawn in memory and written
    /// as `type` with EXIF `orientation` (1 = up, 6 = rotated 90° clockwise).
    private func image(_ name: String, width: Int, height: Int, type: UTType,
                       orientation: Int = 1) throws -> URL {
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                              bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.setFillColor(red: 0.2, green: 0.4, blue: 0.6, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let cgImage = try XCTUnwrap(context.makeImage())
        let url = sources.appending(path: name)
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, type.identifier as CFString,
                                                                        1, nil))
        CGImageDestinationAddImage(destination, cgImage,
                                   [kCGImagePropertyOrientation: orientation] as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return url
    }

    /// A one-frame H.264 movie of `width` x `height` stored pixels whose
    /// track turns a quarter (`preferredTransform`), as a portrait iPhone
    /// video is stored.
    private func rotatedMovie(_ name: String, width: Int, height: Int) async throws -> URL {
        let url = sources.appending(path: name)
        let writer = try AVAssetWriter(outputURL: url, fileType: .mov)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264, AVVideoWidthKey: width, AVVideoHeightKey: height,
        ])
        input.transform = CGAffineTransform(rotationAngle: .pi / 2)
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: width, kCVPixelBufferHeightKey as String: height,
        ])
        writer.add(input)
        XCTAssertTrue(writer.startWriting())
        writer.startSession(atSourceTime: .zero)
        let pool = try XCTUnwrap(adaptor.pixelBufferPool)
        var buffer: CVPixelBuffer?
        CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer)
        while !input.isReadyForMoreMediaData { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(adaptor.append(try XCTUnwrap(buffer), withPresentationTime: .zero))
        input.markAsFinished()
        writer.endSession(atSourceTime: CMTime(value: 1, timescale: 30))
        await writer.finishWriting()
        XCTAssertEqual(writer.status, .completed, "\(String(describing: writer.error))")
        return url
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

    /// Free space: an item whose copy would leave less than the margin is
    /// refused before any copy, nothing left in the session.
    func testNoRoomRefusedBeforeCopy() async throws {
        let provider = fileProvider(try file("a.pdf", count: 100), type: .pdf)
        let intake = ShareIntake(session: session, freeBytes: { _ in ShareIntake.spaceMargin + 99 })
        let item = try XCTUnwrap(intake.load([provider]).items.first)

        let copied = await intake.copy(item, from: provider)

        XCTAssertEqual(copied.state, .failed(.noSpace))
        XCTAssertFalse(FileManager.default.fileExists(atPath: session.path), "refused before any copy")
    }

    /// The items are checked one after the other against what is left: the
    /// space the earlier copies took counts, and a smaller later item can
    /// still fit. Unknown free space lets the copy go.
    func testRoomIsCumulative() async throws {
        let session = self.session!
        let volume: UInt64 = ShareIntake.spaceMargin + 250
        // The free space is the volume less what the session holds.
        let intake = ShareIntake(session: session, freeBytes: { _ in
            let names = (try? FileManager.default.contentsOfDirectory(atPath: session.path)) ?? []
            let used = names.reduce(UInt64(0)) { sum, name in
                let size = (try? FileManager.default.attributesOfItem(
                    atPath: session.appending(path: name).path)[.size] as? NSNumber)?.uint64Value
                return sum + (size ?? 0)
            }
            return volume - used
        })
        let providers = [
            fileProvider(try file("a.pdf", count: 100), type: .pdf),
            fileProvider(try file("b.pdf", count: 100), type: .pdf),
            fileProvider(try file("c.pdf", count: 100), type: .pdf),
            fileProvider(try file("d.pdf", count: 50), type: .pdf),
        ]
        var states: [SharedItem.State] = []
        for (item, provider) in zip(intake.load(providers).items, providers) {
            states.append(await intake.copy(item, from: provider).state)
        }

        XCTAssertEqual(states, [
            .ready(session.appending(path: "0"), bytes: 100),
            .ready(session.appending(path: "1"), bytes: 100),
            .failed(.noSpace),
            .ready(session.appending(path: "3"), bytes: 50),
        ])
        XCTAssertEqual(sessionEntries(), ["0", "1", "3"])

        let unknown = ShareIntake(session: session, freeBytes: { _ in nil })
        let provider = fileProvider(try file("e.pdf", count: 10), type: .pdf)
        let item = try XCTUnwrap(unknown.load([provider]).items.first)
        guard case .ready = await unknown.copy(item, from: provider).state else { return XCTFail("unknown goes ahead") }
    }

    /// The copy is checked after as well (a size unknown before, or space
    /// taken meanwhile): one that leaves less than the margin goes.
    func testNoRoomAfterCopyLeavesNothing() async throws {
        let provider = fileProvider(try file("a.pdf", count: 100), type: .pdf)
        let calls = Counter()
        // Room before the copy, none after it.
        let intake = ShareIntake(session: session, freeBytes: { _ in
            calls.add()
            return calls.value == 1 ? .max : ShareIntake.spaceMargin - 1
        })
        let item = try XCTUnwrap(intake.load([provider]).items.first)

        let copied = await intake.copy(item, from: provider)

        XCTAssertEqual(copied.state, .failed(.noSpace))
        XCTAssertEqual(sessionEntries(), [])
    }

    /// The inbox is made at the first copy, never before (the extension
    /// names its session before the lock check); one that cannot be made
    /// fails the item, nothing staged.
    func testInboxPreparedOnlyAtCopy() async throws {
        let provider = fileProvider(try file("a.pdf"), type: .pdf)
        let prepared = Counter()
        let intake = ShareIntake(session: session, prepare: { prepared.add() })
        let item = try XCTUnwrap(intake.load([provider]).items.first)
        _ = await intake.text(from: [provider])
        intake.discard()
        XCTAssertEqual(prepared.value, 0)

        guard case .ready = await intake.copy(item, from: provider).state else { return XCTFail("not staged") }
        XCTAssertEqual(prepared.value, 1)

        struct NoInbox: Error {}
        let failing = ShareIntake(session: session.appending(path: "other"), prepare: { throw NoInbox() })
        let copied = await failing.copy(item, from: provider)
        XCTAssertEqual(copied.state, .failed(.unreadable))
        XCTAssertFalse(FileManager.default.fileExists(atPath: session.appending(path: "other").path))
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

    // MARK: Pixel size

    /// A photo's pixel size is read from its header while it is staged,
    /// its EXIF orientation applied, so the "Préparation" bubble has its
    /// ratio (C#1); a file has none.
    func testIntakeReadsPixelSize() async throws {
        let intake = ShareIntake(session: session)
        let png = fileProvider(try image("a.png", width: 300, height: 200, type: .png), type: .png)
        let jpeg = fileProvider(try image("b.jpg", width: 300, height: 200, type: .jpeg, orientation: 6),
                                type: .jpeg)
        let pdf = fileProvider(try file("c.pdf"), type: .pdf)
        let items = intake.load([png, jpeg, pdf]).items
        XCTAssertEqual(items.map(\.kind), [.photo, .photo, .file])
        XCTAssertTrue(items.allSatisfy { $0.pixelSize == nil }, "unknown before the copy")

        let copied = [
            await intake.copy(items[0], from: png),
            await intake.copy(items[1], from: jpeg),
            await intake.copy(items[2], from: pdf),
        ]

        XCTAssertEqual(copied[0].pixelSize, CGSize(width: 300, height: 200))
        XCTAssertEqual(copied[1].pixelSize, CGSize(width: 200, height: 300))
        XCTAssertNil(copied[2].pixelSize)
    }

    /// A shared HEIC whose primary image is not the first is queued with
    /// the primary image's size (Task 3 fix: `PhotoPreparer.shownPixelSize`).
    func testIntakeReadsThePrimaryImage() async throws {
        let url = sources.appending(path: "multi.heic")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, UTType.heic.identifier as CFString,
                                                                        2, nil))
        for (index, (width, height)) in [(64, 32), (30, 90)].enumerated() {
            let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                                  bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                                  bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            context.setFillColor(red: 0.2, green: 0.4, blue: 0.6, alpha: 1)
            context.fill(CGRect(x: 0, y: 0, width: width, height: height))
            CGImageDestinationAddImage(destination, try XCTUnwrap(context.makeImage()),
                                       [kCGImagePropertyPrimaryImage: index == 1] as CFDictionary)
        }
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        let intake = ShareIntake(session: session)
        let heic = fileProvider(url, type: .heic)
        let item = try XCTUnwrap(intake.load([heic]).items.first)

        let copied = await intake.copy(item, from: heic)

        XCTAssertEqual(copied.pixelSize, CGSize(width: 30, height: 90))
    }

    /// A portrait video (its track turned a quarter) gives its shown size,
    /// the transform applied.
    func testIntakeReadsVideoPixelSize() async throws {
        let intake = ShareIntake(session: session)
        let mov = fileProvider(try await rotatedMovie("e.mov", width: 64, height: 32), type: .quickTimeMovie)
        let item = try XCTUnwrap(intake.load([mov]).items.first)
        XCTAssertEqual(item.kind, .video)

        let copied = await intake.copy(item, from: mov)

        XCTAssertEqual(copied.pixelSize, CGSize(width: 32, height: 64))
        XCTAssertTrue(copied.queuedSize == (32, 64))
    }

    /// A video that is not one (unreadable track) has no size, and is still
    /// staged.
    func testUnreadableVideoHasNoPixelSize() async throws {
        let intake = ShareIntake(session: session)
        let mov = fileProvider(try file("d.mov", count: 64), type: .quickTimeMovie)
        let item = try XCTUnwrap(intake.load([mov]).items.first)
        XCTAssertEqual(item.kind, .video)

        let copied = await intake.copy(item, from: mov)

        guard case .ready = copied.state else { return XCTFail("\(copied.state)") }
        XCTAssertNil(copied.pixelSize)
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
