import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import Barking
@testable import BarkingKit

/// The preview sheet's model (spec partie H "Écran d'aperçu avant envoi"):
/// up to 10 photos, the one shown, the caption; the states come from the
/// sender, which prepares.
@MainActor
final class SendPreviewModelTests: XCTestCase {
    private func make(_ preparations: FakePreparations = FakePreparations()) -> (SendPreviewModel, AttachmentSender) {
        let sender = AttachmentSender(core: CoreService(device: FakeDevice(), runner: DirectRunner()),
                                      preparePhoto: preparations.prepare, background: { _, _ in {} })
        return (SendPreviewModel(sender: sender), sender)
    }

    private func files(_ count: Int) -> [URL] {
        (0..<count).map { FileManager.default.temporaryDirectory.appending(path: "src-\($0)-\(UUID().uuidString).jpg") }
    }

    func testAddingTwelveKeepsTen() async {
        let (preview, sender) = make()
        preview.add(files(12))
        XCTAssertEqual(preview.items.count, 10)
        XCTAssertEqual(preview.remaining, 0)
        XCTAssertFalse(preview.canAdd)
        await sender.settle()
    }

    func testRemovingTheCurrentShowsThePreviousOne() async {
        let (preview, sender) = make()
        preview.add(files(3))
        preview.current = 2
        let removed = preview.items[2].id
        preview.remove(removed)
        XCTAssertEqual(preview.current, 1)
        XCTAssertEqual(preview.items.count, 2)
        XCTAssertNil(sender.state(of: removed), "given up in the sender too")
        await sender.settle()
    }

    /// A preparation that throws marks its item failed, as the sender says;
    /// another ready item can still go.
    func testFailedPreparationShowsFromTheSender() async {
        let preparations = FakePreparations()
        let (preview, sender) = make(preparations)
        let sources = files(2)
        preparations.failing = [sources[0].lastPathComponent]
        preview.add(sources)
        await sender.settle()
        XCTAssertEqual(preview.items[0].state, .failed(.unreadable(.photo)))
        guard case .ready = preview.items[1].state else { return XCTFail("the other is ready") }
        XCTAssertTrue(preview.canSend)
        let ready = preview.items[1].id
        XCTAssertEqual(preview.album(contact: "b", replyTo: nil, ttlSecs: nil).items.map(\.id), [ready],
                       "the failed one is left out")
    }

    func testCaptionOverTheLimitCannotSend() async {
        let (preview, sender) = make()
        preview.add(files(1))
        await sender.settle()
        preview.caption = String(repeating: "a", count: 4000)
        XCTAssertTrue(preview.canSend)
        preview.caption = String(repeating: "a", count: 4001)
        XCTAssertEqual(preview.captionBytes, 4001)
        XCTAssertFalse(preview.canSend)
    }

    /// The bubble's reserved size: the source's pixels as shown, so a
    /// photo stored sideways (orientation 6) is taller than wide.
    func testAddRecordsTheUprightPixelSize() async throws {
        let context = try XCTUnwrap(CGContext(data: nil, width: 3000, height: 2000, bitsPerComponent: 8, bytesPerRow: 0,
                                              space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                              bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        let image = try XCTUnwrap(context.makeImage())
        let url = FileManager.default.temporaryDirectory.appending(path: "oriented-\(UUID().uuidString).jpg")
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, UTType.jpeg.identifier as CFString,
                                                                         1, nil))
        CGImageDestinationAddImage(destination, image, [kCGImagePropertyOrientation: 6] as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))

        let (preview, sender) = make()
        preview.add([url])
        XCTAssertEqual(preview.items.first?.size, CGSize(width: 2000, height: 3000))
        preview.add(camera: cameraShot(30, 20), metadata: nil)
        XCTAssertEqual(preview.items.last?.size, CGSize(width: 30, height: 20))
        XCTAssertEqual(preview.current, 1, "the photo just added is shown")
        await sender.settle()
    }

    /// A pick still loading when the sheet goes: its files are given up,
    /// nothing joins the closed model.
    func testAddAfterCloseGivesTheFilesUp() async throws {
        let (preview, sender) = make()
        preview.add(files(1))
        preview.discardAll()
        XCTAssertTrue(preview.closed)
        let original = FileManager.default.temporaryDirectory.appending(path: "late-\(UUID().uuidString).jpg")
        try Data([1]).write(to: original)
        addTeardownBlock { try? FileManager.default.removeItem(at: original) }
        let late = try PickedImage.copy(original, into: try SharedPaths.preparing)
        preview.add([late])
        preview.add(camera: cameraShot(), metadata: nil)
        XCTAssertTrue(preview.items.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: late.path))
        await sender.settle()
    }

    /// Sent: the model is closed, and the sheet going away gives nothing up.
    func testAlbumHandsOverAndCloses() async {
        let (preview, sender) = make()
        preview.add(files(2))
        await sender.settle()
        let album = preview.album(contact: "b", replyTo: nil, ttlSecs: nil)
        preview.discardAll()
        XCTAssertTrue(preview.closed)
        for photo in album.items {
            guard case .ready? = sender.state(of: photo.id) else { return XCTFail("given up") }
        }
    }

    /// The remove control's 44 pt target sits on the tile's corner and
    /// reaches outward: a tap on the tile's centre selects it.
    func testRemoveTargetLeavesTheTileCentre() {
        let frame = RemoveTarget.frame(tile: 56)
        XCTAssertEqual(frame.size, CGSize(width: 44, height: 44))
        XCTAssertFalse(frame.contains(CGPoint(x: 28, y: 28)))
        XCTAssertTrue(frame.contains(CGPoint(x: 54, y: 2)), "the corner")
        XCTAssertGreaterThan(frame.maxX, 56, "reaches past the tile")
        XCTAssertLessThan(frame.minY, 0)
    }
}

/// What the mixed picker and the camera hand over (spec partie D, plan
/// Decisions "sources"): an item is a movie when one of its types is one.
final class PickedMediaTests: XCTestCase {
    func testIsMovie() {
        XCTAssertTrue(PickedMedia.isMovie([.quickTimeMovie]))
        XCTAssertTrue(PickedMedia.isMovie([.mpeg4Movie]))
        XCTAssertTrue(PickedMedia.isMovie([.movie, .image]))
        XCTAssertFalse(PickedMedia.isMovie([.heic]))
        XCTAssertFalse(PickedMedia.isMovie([.livePhoto, .heic]))
    }

    /// Restricted (parental controls, a managed device) is not refused:
    /// Settings cannot allow it (#134).
    func testCameraAccessRestricted() {
        XCTAssertEqual(CameraAccess.of(.restricted), .restricted)
        XCTAssertEqual(CameraAccess.of(.denied), .denied)
    }
}
