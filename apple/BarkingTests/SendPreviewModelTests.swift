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
                                      prepare: preparations.prepare, background: { {} })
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
        XCTAssertEqual(preview.items[0].state, .failed)
        guard case .ready = preview.items[1].state else { return XCTFail("the other is ready") }
        XCTAssertTrue(preview.canSend)
        XCTAssertEqual(preview.album(contact: "b", replyTo: nil, ttlSecs: nil).photos.map(\.id), [preview.items[1].id],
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
}
