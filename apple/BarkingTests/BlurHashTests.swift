import CoreGraphics
import XCTest
@testable import BarkingKit

/// BlurHash (spec partie C): the blurred preview that reserves a photo bubble
/// before the photo arrives. A hash comes from the contact, never trusted.
final class BlurHashTests: XCTestCase {
    private func image(width: Int = 16, height: Int = 16, pixel: (Int, Int) -> (UInt8, UInt8, UInt8)) throws -> CGImage {
        var bytes = [UInt8](repeating: 255, count: width * height * 4)
        for y in 0..<height {
            for x in 0..<width {
                let (r, g, b) = pixel(x, y)
                let i = (y * width + x) * 4
                bytes[i] = r; bytes[i + 1] = g; bytes[i + 2] = b
            }
        }
        let context = try XCTUnwrap(bytes.withUnsafeMutableBytes {
            CGContext(
                data: $0.baseAddress, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        })
        return try XCTUnwrap(context.makeImage())
    }

    /// RGB of the decoded pixel at (x, y), read back through an sRGB context.
    private func pixels(_ image: CGImage) throws -> [UInt8] {
        var bytes = [UInt8](repeating: 0, count: image.width * image.height * 4)
        let context = try XCTUnwrap(bytes.withUnsafeMutableBytes {
            CGContext(
                data: $0.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8,
                bytesPerRow: image.width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        })
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        return bytes
    }

    func testLengthFor4x3() throws {
        let hash = try XCTUnwrap(BlurHash.encode(try image { x, y in (UInt8(x * 15), UInt8(y * 15), 7) }))
        XCTAssertEqual(hash.count, 28)
        XCTAssertTrue(BlurHash.isValid(hash))
    }

    func testSolidColourRoundTrip() throws {
        let hash = try XCTUnwrap(BlurHash.encode(try image { _, _ in (200, 40, 90) }))
        let decoded = try XCTUnwrap(BlurHash.decode(hash, width: 8, height: 8))
        let bytes = try pixels(decoded)
        for p in 0..<(8 * 8) {
            XCTAssertEqual(Int(bytes[p * 4]), 200, accuracy: 3)
            XCTAssertEqual(Int(bytes[p * 4 + 1]), 40, accuracy: 3)
            XCTAssertEqual(Int(bytes[p * 4 + 2]), 90, accuracy: 3)
        }
    }

    func testLeftDarkRightLight() throws {
        let hash = try XCTUnwrap(BlurHash.encode(try image { x, _ in x < 8 ? (0, 0, 0) : (255, 255, 255) }))
        let decoded = try XCTUnwrap(BlurHash.decode(hash, width: 16, height: 16))
        let bytes = try pixels(decoded)
        func mean(column: Int) -> Double {
            (0..<16).reduce(0.0) { $0 + Double(bytes[($1 * 16 + column) * 4]) } / 16
        }
        XCTAssertLessThan(mean(column: 0), mean(column: 15))
    }

    func testRejectsMalformed() {
        XCTAssertNil(BlurHash.decode(""))
        XCTAssertNil(BlurHash.decode(String(repeating: "0", count: 27)))
        XCTAssertNil(BlurHash.decode("LEHV6nWB2yk8pyo0adR*.7kCMd\"j"))
        // The size byte "~" (index 80) announces 9 x 9 components: 166 characters, not 28.
        XCTAssertNil(BlurHash.decode("~" + String(repeating: "0", count: 27)))
        XCTAssertFalse(BlurHash.isValid(""))
    }

    func testKnownHashDecodes() throws {
        let decoded = try XCTUnwrap(BlurHash.decode("LEHV6nWB2yk8pyo0adR*.7kCMdnj"))
        XCTAssertEqual(decoded.width, 32)
        XCTAssertEqual(decoded.height, 32)
    }
}
