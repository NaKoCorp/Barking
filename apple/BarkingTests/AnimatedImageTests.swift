import XCTest
@testable import Barking

/// Stickers and memes (spec §7): WebP decoded by ImageIO, frames and delays.
final class AnimatedImageTests: XCTestCase {
    private func fixture(_ name: String) throws -> Data {
        let url = try XCTUnwrap(Bundle(for: Self.self).url(forResource: name, withExtension: "webp"), name)
        return try Data(contentsOf: url)
    }

    /// Three frames of 100 ms, transparency kept.
    func testDecodesAnimatedWebPFrames() throws {
        let image = try XCTUnwrap(AnimatedImage.decode(try fixture("sticker-anim")))
        XCTAssertEqual(image.frames.count, 3)
        XCTAssertEqual(image.delays.count, 3)
        for delay in image.delays { XCTAssertEqual(delay, 0.1, accuracy: 0.001) }
        XCTAssertEqual(image.frames[0].width, 32)
        let alpha = image.frames[0].alphaInfo
        XCTAssertFalse([CGImageAlphaInfo.none, .noneSkipFirst, .noneSkipLast].contains(alpha), "transparency lost")
    }

    func testStaticWebPIsOneFrame() throws {
        let image = try XCTUnwrap(AnimatedImage.decode(try fixture("meme")))
        XCTAssertEqual(image.frames.count, 1)
        XCTAssertEqual(image.delays.count, 1)
    }

    func testGarbageIsNil() {
        XCTAssertNil(AnimatedImage.decode(Data("not an image".utf8)))
        XCTAssertNil(AnimatedImage.decode(Data()))
    }

    /// Absent or too short (< 20 ms): 100 ms, as browsers do.
    func testShortDelaysBecomeATenth() {
        XCTAssertEqual(AnimatedImage.delay(nil), 0.1)
        XCTAssertEqual(AnimatedImage.delay(0.01), 0.1)
        XCTAssertEqual(AnimatedImage.delay(0.05), 0.05)
    }

    /// The frame shown `elapsed` seconds in, looping.
    func testFrameAtTime() throws {
        let image = try XCTUnwrap(AnimatedImage.decode(try fixture("sticker-anim")))
        XCTAssertEqual(image.frameIndex(at: 0), 0)
        XCTAssertEqual(image.frameIndex(at: 0.15), 1)
        XCTAssertEqual(image.frameIndex(at: 0.25), 2)
        XCTAssertEqual(image.frameIndex(at: 0.35), 0)
    }
}
