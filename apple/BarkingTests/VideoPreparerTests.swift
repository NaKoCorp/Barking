import AVFoundation
import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import Barking
@testable import BarkingKit

/// The video probe and its size rules (plan Task 3, Decisions "encoding
/// values", "estimate and the 200 Mo refusal" and "metadata"): the output
/// size fitted inside 1280 x 720, the bit rates, the estimate and the
/// longest duration it lets through, and what the source carried.
final class VideoPreparerTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "video-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    func testOutputSize() {
        func size(_ width: CGFloat, _ height: CGFloat,
                  _ transform: CGAffineTransform = .identity) -> CGSize {
            VideoPreparer.outputSize(natural: CGSize(width: width, height: height), transform: transform)
        }
        XCTAssertEqual(size(1920, 1080, CGAffineTransform(rotationAngle: .pi / 2)), CGSize(width: 720, height: 1280))
        XCTAssertEqual(size(3840, 2160), CGSize(width: 1280, height: 720))
        XCTAssertEqual(size(640, 480), CGSize(width: 640, height: 480))
        XCTAssertEqual(size(1000, 1000), CGSize(width: 720, height: 720))
        XCTAssertEqual(size(1440, 1080), CGSize(width: 960, height: 720))
        XCTAssertEqual(size(2560, 1080), CGSize(width: 1280, height: 540))
        XCTAssertEqual(size(721, 405), CGSize(width: 720, height: 404))
    }

    func testBitRate() {
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 0), 1_200_000)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 5_000_000), 1_200_000)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 800_000), 800_000)
    }

    func testEstimate() {
        XCTAssertEqual(VideoPreparer.estimatedBytes(durationMs: 60_000, videoBitRate: 1_200_000,
                                                    audioBitRate: 96_000), 10_238_768)
        XCTAssertEqual(VideoPreparer.estimatedBytes(durationMs: 60_000, videoBitRate: 1_200_000,
                                                    audioBitRate: nil), 9_482_768)
    }

    /// Review Focus 1: the longest video sent at full rate, about 20 min 32 s.
    func testMaxDuration() {
        let longest = VideoPreparer.maxDurationMs
        XCTAssertLessThanOrEqual(VideoPreparer.estimatedBytes(durationMs: longest, videoBitRate: 1_200_000,
                                                              audioBitRate: 96_000), VideoPreparer.maxBytes)
        XCTAssertGreaterThan(VideoPreparer.estimatedBytes(durationMs: longest + 1000, videoBitRate: 1_200_000,
                                                          audioBitRate: 96_000), VideoPreparer.maxBytes)
        XCTAssertEqual(longest / 1000, 1232)
    }

    func testProbe() async throws {
        var options = VideoFixture.Options()
        options.transform = CGAffineTransform(rotationAngle: .pi / 2)
        let probe = try await VideoPreparer.probe(try await VideoFixture.write(options, to: dir))
        XCTAssertTrue((2990...3010).contains(probe.durationMs), "\(probe.durationMs)")
        XCTAssertEqual(probe.width, 720)
        XCTAssertEqual(probe.height, 1280)
        XCTAssertEqual(probe.stripped, 7)
        let hash = try XCTUnwrap(probe.blurhash)
        XCTAssertEqual(hash.count, 28)
        XCTAssertNotNil(BlurHash.decode(hash))
        XCTAssertEqual(probe.audioBitRate, 96_000)
        XCTAssertEqual(probe.estimatedBytes, VideoPreparer.estimatedBytes(
            durationMs: probe.durationMs, videoBitRate: probe.videoBitRate, audioBitRate: 96_000))
        XCTAssertFalse(probe.tooLarge)

        var mono = VideoFixture.Options()
        mono.channels = 1
        let monoProbe = try await VideoPreparer.probe(try await VideoFixture.write(mono, to: dir))
        XCTAssertEqual(monoProbe.audioBitRate, 64_000)
        XCTAssertEqual(monoProbe.width, 1280)
        XCTAssertEqual(monoProbe.height, 720)

        var bare = VideoFixture.Options()
        bare.metadata = false
        bare.timedLocation = false
        let bareProbe = try await VideoPreparer.probe(try await VideoFixture.write(bare, to: dir))
        XCTAssertEqual(bareProbe.stripped, 0)

        // F23: a location only in a timed metadata track still counts.
        var timed = VideoFixture.Options()
        timed.metadata = false
        timed.timedLocation = true
        let timedProbe = try await VideoPreparer.probe(try await VideoFixture.write(timed, to: dir))
        XCTAssertEqual(timedProbe.stripped & 1, 1)
    }

    func testProbeRejectsNonVideo() async throws {
        let jpeg = dir.appending(path: "photo.jpg")
        let context = try XCTUnwrap(CGContext(
            data: nil, width: 64, height: 48, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.setFillColor(red: 0, green: 0, blue: 1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 64, height: 48))
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(
            jpeg as CFURL, UTType.jpeg.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try XCTUnwrap(context.makeImage()), nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        do {
            _ = try await VideoPreparer.probe(jpeg)
            XCTFail("a photo is not a video")
        } catch {
            XCTAssertEqual(error as? VideoPreparationError, .unreadable)
        }
    }

    /// Hostile values from a crafted file never trap: they clamp.
    func testHostileValuesClamp() {
        XCTAssertEqual(VideoPreparer.durationMs(seconds: 1e20), UInt32.max)
        XCTAssertEqual(VideoPreparer.durationMs(seconds: .infinity), UInt32.max)
        XCTAssertEqual(VideoPreparer.durationMs(seconds: 0.0001), 1)
        XCTAssertEqual(VideoPreparer.durationMs(seconds: 2.5), 2500)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 1e30), VideoPreparer.targetVideoBitRate)
        XCTAssertEqual(VideoPreparer.estimatedBytes(durationMs: .max, videoBitRate: .max, audioBitRate: .max), .max)
        XCTAssertGreaterThan(VideoPreparer.estimatedBytes(durationMs: .max, videoBitRate: 1_200_000, audioBitRate: 96_000),
                             VideoPreparer.maxBytes)
    }
}
