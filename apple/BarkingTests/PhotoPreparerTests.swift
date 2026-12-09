import CoreGraphics
import ImageIO
import UIKit
import UniformTypeIdentifiers
import XCTest
@testable import BarkingKit

/// Photo preparation (spec partie C, plan Decisions "photo pipeline" and
/// "metadata bits"): every source becomes a JPEG of at most 2048 px, upright,
/// without any metadata; an animated GIF is re-muxed with its delays and
/// loop count only. Sources are written here with ImageIO: no binary fixture.
final class PhotoPreparerTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "prep-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    // MARK: Sources

    /// A `width` x `height` image of `fill`, its bottom-left corner (as stored)
    /// red when `redCorner`, its left half transparent when `clearLeft`.
    private func image(_ width: Int, _ height: Int, fill: (CGFloat, CGFloat, CGFloat) = (0, 0, 1),
                       redCorner: Bool = false, clearLeft: Bool = false, bits: Int = 8) throws -> CGImage {
        let info = bits == 16
            ? CGImageAlphaInfo.premultipliedLast.rawValue | CGBitmapInfo.byteOrder16Little.rawValue
            : CGImageAlphaInfo.premultipliedLast.rawValue
        let context = try XCTUnwrap(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: bits, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: info))
        context.setFillColor(red: fill.0, green: fill.1, blue: fill.2, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        if redCorner {
            context.setFillColor(red: 1, green: 0, blue: 0, alpha: 1)
            context.fill(CGRect(x: 0, y: 0, width: width / 10, height: height / 10))
        }
        if clearLeft { context.clear(CGRect(x: 0, y: 0, width: width / 2, height: height)) }
        return try XCTUnwrap(context.makeImage())
    }

    private func write(_ image: CGImage, type: UTType, properties: [CFString: Any] = [:],
                       name: String = UUID().uuidString) throws -> URL {
        let url = FileManager.default.temporaryDirectory.appending(path: "src-\(name)")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, type.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, properties as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    /// A 3000 x 2000 JPEG stored sideways (orientation 6) with GPS, camera,
    /// lens, dates and IPTC: what an iPhone photo carries, and more.
    private func taggedJPEG() throws -> URL {
        let properties: [CFString: Any] = [
            kCGImagePropertyOrientation: 6,
            kCGImagePropertyGPSDictionary: [
                kCGImagePropertyGPSLatitude: 48.85, kCGImagePropertyGPSLatitudeRef: "N",
                kCGImagePropertyGPSLongitude: 2.35, kCGImagePropertyGPSLongitudeRef: "E",
            ],
            kCGImagePropertyTIFFDictionary: [
                kCGImagePropertyTIFFMake: "Apple", kCGImagePropertyTIFFModel: "iPhone 17 Pro",
                kCGImagePropertyTIFFDateTime: "2026:07:14 10:00:00", kCGImagePropertyTIFFOrientation: 6,
            ],
            kCGImagePropertyExifDictionary: [
                kCGImagePropertyExifDateTimeOriginal: "2026:07:14 10:00:00",
                kCGImagePropertyExifLensModel: "iPhone 17 Pro back camera",
                kCGImagePropertyExifBodySerialNumber: "SN12345",
            ],
            kCGImagePropertyIPTCDictionary: [
                kCGImagePropertyIPTCCity: "Paris", kCGImagePropertyIPTCByline: "Alice",
            ],
        ]
        return try write(try image(3000, 2000, redCorner: true), type: .jpeg, properties: properties)
    }

    private func properties(_ url: URL) throws -> [CFString: Any] {
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
        return try XCTUnwrap(CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any])
    }

    /// The RGBA bytes of the file's first image, top row first, in sRGB.
    private func pixels(_ url: URL) throws -> (bytes: [UInt8], width: Int) {
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
        let image = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        var bytes = [UInt8](repeating: 0, count: image.width * image.height * 4)
        let context = try XCTUnwrap(bytes.withUnsafeMutableBytes {
            CGContext(data: $0.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8,
                      bytesPerRow: image.width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                      bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        })
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        return (bytes, image.width)
    }

    private func pixel(_ p: (bytes: [UInt8], width: Int), _ x: Int, _ y: Int) -> [Int] {
        let i = (y * p.width + x) * 4
        return p.bytes[i..<i + 3].map(Int.init)
    }

    private func assertColour(_ actual: [Int], _ expected: [Int], tolerance: Int = 3,
                              file: StaticString = #filePath, line: UInt = #line) {
        let close = zip(actual, expected).allSatisfy { abs($0 - $1) <= tolerance }
        XCTAssertTrue(close, "\(actual) is not \(expected)", file: file, line: line)
    }

    /// Keys an output `{Exif}` or `{TIFF}` dictionary may hold: geometry and
    /// format, nothing about the photo's place, time or camera.
    private let allowedKeys: Set<String> = [
        kCGImagePropertyExifColorSpace, kCGImagePropertyExifPixelXDimension,
        kCGImagePropertyExifPixelYDimension, kCGImagePropertyExifVersion,
        kCGImagePropertyExifComponentsConfiguration, kCGImagePropertyTIFFOrientation,
        kCGImagePropertyTIFFXResolution, kCGImagePropertyTIFFYResolution,
        kCGImagePropertyTIFFResolutionUnit,
    ].map { $0 as String }.reduce(into: []) { $0.insert($1) }

    private func assertNoMetadata(_ url: URL, file: StaticString = #filePath, line: UInt = #line) throws {
        let props = try properties(url)
        XCTAssertNil(props[kCGImagePropertyGPSDictionary], "GPS", file: file, line: line)
        XCTAssertNil(props[kCGImagePropertyIPTCDictionary], "IPTC", file: file, line: line)
        XCTAssertNil(props[kCGImagePropertyMakerAppleDictionary], "maker", file: file, line: line)
        let orientation = props[kCGImagePropertyOrientation] as? Int
        XCTAssertTrue(orientation == nil || orientation == 1, "orientation \(String(describing: orientation))",
                      file: file, line: line)
        for key in [kCGImagePropertyExifDictionary, kCGImagePropertyTIFFDictionary] {
            let dict = props[key] as? [String: Any] ?? [:]
            let extra = Set(dict.keys).subtracting(allowedKeys)
            XCTAssertTrue(extra.isEmpty, "\(key): \(extra)", file: file, line: line)
        }
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
        if let metadata = CGImageSourceCopyMetadataAtIndex(source, 0, nil) {
            XCTAssertNil(CGImageMetadataCopyTagWithPath(metadata, nil, "iio:hasXMP" as CFString), "XMP",
                         file: file, line: line)
            let tags = (CGImageMetadataCopyTags(metadata) as? [CGImageMetadataTag]) ?? []
            for tag in tags {
                let prefix = CGImageMetadataTagCopyPrefix(tag).map { $0 as String } ?? ""
                let name = CGImageMetadataTagCopyName(tag).map { $0 as String } ?? ""
                XCTAssertTrue(["exif", "tiff"].contains(prefix) && allowedKeys.contains(name),
                              "metadata tag \(prefix):\(name)", file: file, line: line)
            }
        }
    }

    // MARK: Still images

    /// The shown size comes from the header: as stored, turned a quarter
    /// for EXIF 5 to 8, nil when unreadable (Task 3 fix: one reader for
    /// the composer and the share extension).
    func testShownPixelSize() throws {
        XCTAssertEqual(PhotoPreparer.shownPixelSize(of: try write(try image(300, 200), type: .png)),
                       CGSize(width: 300, height: 200))
        let sideways = try write(try image(300, 200), type: .jpeg, properties: [kCGImagePropertyOrientation: 6])
        XCTAssertEqual(PhotoPreparer.shownPixelSize(of: sideways), CGSize(width: 200, height: 300))
        let mirrored = try write(try image(300, 200), type: .jpeg, properties: [kCGImagePropertyOrientation: 2])
        XCTAssertEqual(PhotoPreparer.shownPixelSize(of: mirrored), CGSize(width: 300, height: 200))
        let garbage = dir.appending(path: "garbage")
        try Data(repeating: 7, count: 64).write(to: garbage)
        XCTAssertNil(PhotoPreparer.shownPixelSize(of: garbage))
    }

    /// A HEIC whose primary image is not the first: the primary one's size
    /// (64 x 32 first, 30 x 90 primary), as `prepare` outputs it.
    func testShownPixelSizeReadsThePrimaryImage() throws {
        let url = dir.appending(path: "multi.heic")
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, UTType.heic.identifier as CFString,
                                                                        2, nil))
        CGImageDestinationAddImage(destination, try image(64, 32), nil)
        CGImageDestinationAddImage(destination, try image(30, 90),
                                   [kCGImagePropertyPrimaryImage: true] as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
        XCTAssertEqual(CGImageSourceGetPrimaryImageIndex(source), 1, "fixture: the primary image is the second")

        XCTAssertEqual(PhotoPreparer.shownPixelSize(of: url), CGSize(width: 30, height: 90))
    }

    /// Review Focus 2: a sideways photo with GPS, camera and dates comes out
    /// with none of them, and says all three were removed.
    func testStripsEveryMetadata() throws {
        let source = try taggedJPEG()
        let before = try properties(source)
        XCTAssertNotNil(before[kCGImagePropertyGPSDictionary], "the source carries GPS")
        XCTAssertNotNil(before[kCGImagePropertyIPTCDictionary], "the source carries IPTC")
        let photo = try PhotoPreparer.prepare(fileAt: source, into: dir)
        try assertNoMetadata(photo.url)
        XCTAssertEqual(photo.stripped, 7)
        XCTAssertEqual(photo.url.deletingLastPathComponent().standardizedFileURL, dir.standardizedFileURL)
        XCTAssertEqual(photo.url.pathExtension, "jpg")
    }

    /// Orientation 6 is applied: the 3000 x 2000 source stands up as
    /// 1365 x 2048, its stored bottom-left corner now top-left.
    func testAppliesOrientation() throws {
        let photo = try PhotoPreparer.prepare(fileAt: try taggedJPEG(), into: dir)
        XCTAssertEqual(photo.width, 1365)
        XCTAssertEqual(photo.height, 2048)
        let props = try properties(photo.url)
        XCTAssertEqual(props[kCGImagePropertyPixelWidth] as? Int, 1365)
        XCTAssertEqual(props[kCGImagePropertyPixelHeight] as? Int, 2048)
        let p = try pixels(photo.url)
        assertColour(pixel(p, 10, 10), [255, 0, 0], tolerance: 8)
        assertColour(pixel(p, 1300, 2000), [0, 0, 255], tolerance: 8)
    }

    /// Review Focus 1: the long side is brought to 2048, never up; a CMYK
    /// JPEG and a 16-bit PNG come out as 8-bit sRGB JPEGs.
    func testResizesLongSide() throws {
        let cases: [(URL, Int, Int)] = [
            (try write(try image(8000, 1000), type: .jpeg), 2048, 256),
            (try write(try image(1000, 800), type: .jpeg), 1000, 800),
            (try write(try cmyk(3000, 1500), type: .jpeg), 2048, 1024),
            (try write(try image(4096, 1024, bits: 16), type: .png), 2048, 512),
        ]
        for (source, width, height) in cases {
            let photo = try PhotoPreparer.prepare(fileAt: source, into: dir)
            XCTAssertEqual(photo.mime, "image/jpeg")
            XCTAssertFalse(photo.animated)
            XCTAssertEqual([Int(photo.width), Int(photo.height)], [width, height])
            let props = try properties(photo.url)
            XCTAssertEqual(props[kCGImagePropertyPixelWidth] as? Int, width)
            XCTAssertEqual(props[kCGImagePropertyPixelHeight] as? Int, height)
            XCTAssertEqual(props[kCGImagePropertyColorModel] as? String, kCGImagePropertyColorModelRGB as String)
            XCTAssertEqual(props[kCGImagePropertyDepth] as? Int, 8)
            let image = try XCTUnwrap(CGImageSourceCreateImageAtIndex(
                try XCTUnwrap(CGImageSourceCreateWithURL(photo.url as CFURL, nil)), 0, nil))
            XCTAssertEqual(image.colorSpace?.name, CGColorSpace.sRGB)
            XCTAssertEqual(try CGImageSourceGetType(XCTUnwrap(CGImageSourceCreateWithURL(photo.url as CFURL, nil)))
                as String?, UTType.jpeg.identifier)
        }
    }

    private func cmyk(_ width: Int, _ height: Int) throws -> CGImage {
        let context = try XCTUnwrap(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceCMYK(), bitmapInfo: CGImageAlphaInfo.none.rawValue))
        context.setFillColor(CGColor(colorSpace: CGColorSpaceCreateDeviceCMYK(), components: [1, 0, 0, 0, 1])!)
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        return try XCTUnwrap(context.makeImage())
    }

    /// A transparent area reads white, not black, in the opaque JPEG.
    func testAlphaOverWhite() throws {
        let source = try write(try image(400, 200, clearLeft: true), type: .png)
        let photo = try PhotoPreparer.prepare(fileAt: source, into: dir)
        XCTAssertEqual(photo.mime, "image/jpeg")
        XCTAssertEqual(try properties(photo.url)[kCGImagePropertyHasAlpha] as? Bool ?? false, false)
        let p = try pixels(photo.url)
        assertColour(pixel(p, 50, 100), [255, 255, 255])
        assertColour(pixel(p, 350, 100), [0, 0, 255], tolerance: 8)
    }

    // MARK: GIF

    /// A GIF of `frames` frames, with an XMP packet holding a creation date
    /// and a comment extension spliced in before the trailer.
    private func taggedGIF(frames: Int) throws -> URL {
        let data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(
            data, UTType.gif.identifier as CFString, frames, nil))
        CGImageDestinationSetProperties(destination, [
            kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFLoopCount: 3],
        ] as CFDictionary)
        let xmp = CGImageMetadataCreateMutable()
        XCTAssertTrue(CGImageMetadataSetValueWithPath(xmp, nil, "xmp:CreateDate" as CFString,
                                                       "2026-07-14T10:00:00" as CFString))
        for i in 0..<frames {
            let frame = try image(40, 20, fill: (0, CGFloat(i) / 2, 1))
            let props = [kCGImagePropertyGIFDictionary: [
                kCGImagePropertyGIFDelayTime: 0.1 * Double(i + 1),
                kCGImagePropertyGIFUnclampedDelayTime: 0.1 * Double(i + 1),
            ]] as CFDictionary
            if i == 0 {
                CGImageDestinationAddImageAndMetadata(destination, frame, xmp, props)
            } else {
                CGImageDestinationAddImage(destination, frame, props)
            }
        }
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        var bytes = data as Data
        XCTAssertEqual(bytes.last, 0x3B, "GIF trailer")
        let comment = Array("secret comment".utf8)
        bytes.insert(contentsOf: [0x21, 0xFE, UInt8(comment.count)] + comment + [0x00], at: bytes.count - 1)
        let url = FileManager.default.temporaryDirectory.appending(path: "src-\(UUID().uuidString).gif")
        try bytes.write(to: url)
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    private func gifFrames(_ url: URL) throws -> (count: Int, delays: [Double], loop: Int?) {
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
        let count = CGImageSourceGetCount(source)
        let delays = (0..<count).map { i -> Double in
            let props = CGImageSourceCopyPropertiesAtIndex(source, i, nil) as? [CFString: Any]
            let gif = props?[kCGImagePropertyGIFDictionary] as? [CFString: Any]
            return gif?[kCGImagePropertyGIFUnclampedDelayTime] as? Double ?? -1
        }
        let file = CGImageSourceCopyProperties(source, nil) as? [CFString: Any]
        let loop = (file?[kCGImagePropertyGIFDictionary] as? [CFString: Any])?[kCGImagePropertyGIFLoopCount] as? Int
        return (count, delays, loop)
    }

    /// An animated GIF keeps its frames, delays and loop count, and loses
    /// its XMP and its comment; a one-frame GIF becomes a JPEG.
    func testAnimatedGifRemuxedWithoutMetadata() throws {
        let source = try taggedGIF(frames: 3)
        let sourceBytes = try Data(contentsOf: source)
        XCTAssertNotNil(sourceBytes.range(of: Data("secret comment".utf8)), "the source carries the comment")
        let original = try gifFrames(source)
        XCTAssertEqual(original.count, 3)
        XCTAssertNotNil(CGImageSourceCopyMetadataAtIndex(
            try XCTUnwrap(CGImageSourceCreateWithURL(source as CFURL, nil)), 0, nil), "the source carries XMP")

        let photo = try PhotoPreparer.prepare(fileAt: source, into: dir)
        XCTAssertTrue(photo.animated)
        XCTAssertEqual(photo.mime, "image/gif")
        XCTAssertEqual(photo.url.pathExtension, "gif")
        XCTAssertEqual([photo.width, photo.height], [40, 20])
        XCTAssertEqual(photo.stripped, 4, "STRIPPED_DATE")
        let output = try gifFrames(photo.url)
        XCTAssertEqual(output.count, original.count)
        XCTAssertEqual(output.delays, original.delays)
        XCTAssertEqual(output.loop, 3)
        XCTAssertEqual(output.loop, original.loop)

        let bytes = try Data(contentsOf: photo.url)
        XCTAssertNil(bytes.range(of: Data("secret comment".utf8)), "comment")
        XCTAssertNil(bytes.range(of: Data("XMP DataXMP".utf8)), "XMP extension")
        XCTAssertNil(bytes.range(of: Data("CreateDate".utf8)), "XMP date")
        let out = try XCTUnwrap(CGImageSourceCreateWithURL(photo.url as CFURL, nil))
        let allowed: Set<String> = [kCGImagePropertyGIFDelayTime, kCGImagePropertyGIFUnclampedDelayTime,
                                    kCGImagePropertyGIFLoopCount].reduce(into: []) { $0.insert($1 as String) }
        for i in 0..<CGImageSourceGetCount(out) {
            // ImageIO answers an empty object, not nil, for a GIF without XMP.
            let metadata = CGImageSourceCopyMetadataAtIndex(out, i, nil)
            let tags = metadata.flatMap { CGImageMetadataCopyTags($0) as? [CGImageMetadataTag] } ?? []
            XCTAssertTrue(tags.isEmpty, "frame \(i) metadata: \(String(describing: metadata))")
            let props = try XCTUnwrap(CGImageSourceCopyPropertiesAtIndex(out, i, nil) as? [CFString: Any])
            XCTAssertNil(props[kCGImagePropertyExifDictionary], "frame \(i) Exif")
            let gif = props[kCGImagePropertyGIFDictionary] as? [String: Any] ?? [:]
            XCTAssertTrue(Set(gif.keys).isSubset(of: allowed), "frame \(i): \(gif.keys)")
        }

        let still = try PhotoPreparer.prepare(fileAt: try taggedGIF(frames: 1), into: dir)
        XCTAssertFalse(still.animated)
        XCTAssertEqual(still.mime, "image/jpeg")
        XCTAssertEqual(still.url.pathExtension, "jpg")
        try assertNoMetadata(still.url)
    }

    /// A few-byte GIF whose logical screen declares 10000 x 10000 (two 1 x 1
    /// frames, built by hand) is refused before any frame is decoded.
    func testHugeGifCanvasIsTooLarge() throws {
        var bytes = Array("GIF89a".utf8)
        bytes += [0x10, 0x27, 0x10, 0x27, 0x80, 0x00, 0x00]      // 10000 x 10000, 2-colour table
        bytes += [0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF]            // black, white
        for _ in 0..<2 {
            bytes += [0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00] // delay 0.1 s
            bytes += [0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00]
            bytes += [0x02, 0x02, 0x44, 0x01, 0x00]                // one pixel, LZW
        }
        bytes.append(0x3B)
        let source = FileManager.default.temporaryDirectory.appending(path: "src-\(UUID().uuidString).gif")
        try Data(bytes).write(to: source)
        addTeardownBlock { try? FileManager.default.removeItem(at: source) }
        let image = try XCTUnwrap(CGImageSourceCreateWithURL(source as CFURL, nil))
        XCTAssertEqual(CGImageSourceGetCount(image), 2, "the hand-built GIF is animated")
        XCTAssertThrowsError(try PhotoPreparer.prepare(fileAt: source, into: dir)) { error in
            XCTAssertEqual(error as? PhotoPreparationError, .tooLarge)
        }
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: dir.path), [])
    }

    // MARK: Reference and failures

    func testBlurHashAndOriginalBytes() throws {
        let source = try taggedJPEG()
        let size = try XCTUnwrap(try FileManager.default.attributesOfItem(atPath: source.path)[.size] as? NSNumber)
        let photo = try PhotoPreparer.prepare(fileAt: source, into: dir)
        let hash = try XCTUnwrap(photo.blurhash)
        XCTAssertTrue(BlurHash.isValid(hash), hash)
        XCTAssertEqual(hash.utf8.count, 28)
        XCTAssertEqual(photo.originalBytes, size.uint64Value)
        let input = photo.input
        XCTAssertEqual(input.path, photo.url.path)
        XCTAssertEqual(input.kind, .photo)
        XCTAssertEqual(input.mime, "image/jpeg")
        XCTAssertEqual([input.width, input.height], [photo.width, photo.height])
        XCTAssertEqual(input.blurhash, hash)
        XCTAssertEqual(input.originalBytes, photo.originalBytes)
        XCTAssertEqual(input.stripped, 7)
        XCTAssertNil(input.durationMs)
        XCTAssertNil(input.waveform)
        XCTAssertNil(input.fileName)
    }

    func testUnreadableFails() throws {
        let source = FileManager.default.temporaryDirectory.appending(path: "src-\(UUID().uuidString).jpg")
        try Data((0..<4096).map { _ in UInt8.random(in: 0...255) }).write(to: source)
        addTeardownBlock { try? FileManager.default.removeItem(at: source) }
        XCTAssertThrowsError(try PhotoPreparer.prepare(fileAt: source, into: dir)) { error in
            XCTAssertEqual(error as? PhotoPreparationError, .unreadable)
        }
        let missing = dir.appending(path: "nothing.jpg")
        XCTAssertThrowsError(try PhotoPreparer.prepare(fileAt: missing, into: dir)) { error in
            XCTAssertEqual(error as? PhotoPreparationError, .unreadable)
        }
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: dir.path), [])
    }

    func testStrippedBits() {
        XCTAssertEqual(PhotoPreparer.strippedBits([:]), 0)
        XCTAssertEqual(PhotoPreparer.strippedBits([kCGImagePropertyGPSDictionary: [String: Any]()]), 1)
        XCTAssertEqual(PhotoPreparer.strippedBits([
            kCGImagePropertyExifDictionary: [kCGImagePropertyExifLensMake as String: "X"],
        ]), 2)
        XCTAssertEqual(PhotoPreparer.strippedBits([
            kCGImagePropertyExifDictionary: [kCGImagePropertyExifDateTimeDigitized as String: "2026:01:01 00:00:00"],
        ]), 4)
        XCTAssertEqual(PhotoPreparer.strippedBits([
            kCGImagePropertyExifDictionary: [kCGImagePropertyExifColorSpace as String: 1],
            kCGImagePropertyTIFFDictionary: [kCGImagePropertyTIFFOrientation as String: 1],
        ]), 0)
    }

    // MARK: Camera

    /// A camera image held sideways (`.right`) is drawn upright, and the
    /// picker's metadata only tells what was removed.
    func testCameraImageUprightAndClean() throws {
        let cg = try image(300, 200, redCorner: true)
        let camera = UIImage(cgImage: cg, scale: 1, orientation: .right)
        let photo = try PhotoPreparer.prepare(
            cameraImage: camera, metadata: ["{TIFF}": ["Model": "X"]], into: dir)
        XCTAssertEqual(photo.stripped, 2, "STRIPPED_DEVICE")
        XCTAssertEqual(photo.mime, "image/jpeg")
        XCTAssertFalse(photo.animated)
        XCTAssertEqual([photo.width, photo.height], [200, 300])
        XCTAssertNotNil(photo.blurhash)
        try assertNoMetadata(photo.url)
        let tiff = try properties(photo.url)[kCGImagePropertyTIFFDictionary] as? [CFString: Any]
        XCTAssertNil(tiff?[kCGImagePropertyTIFFModel])
        let p = try pixels(photo.url)
        assertColour(pixel(p, 3, 3), [255, 0, 0], tolerance: 8)
        assertColour(pixel(p, 190, 290), [0, 0, 255], tolerance: 8)
    }

    /// A camera image larger than 2048 px is brought down to it.
    func testCameraImageResized() throws {
        let camera = UIImage(cgImage: try image(4032, 3024), scale: 1, orientation: .up)
        let photo = try PhotoPreparer.prepare(cameraImage: camera, metadata: nil, into: dir)
        XCTAssertEqual([photo.width, photo.height], [2048, 1536])
        XCTAssertEqual(photo.stripped, 0)
        XCTAssertEqual(try properties(photo.url)[kCGImagePropertyPixelWidth] as? Int, 2048)
    }

    // MARK: Through the core

    /// Spec "métadonnées absentes des photos envoyées": the file the core
    /// imported and will upload has no GPS, camera or date.
    func testImportedFileHasNoMetadata() throws {
        let alice = try createDevice(config: TestDevice.config(), deviceName: "Alice-phone").device
        let bob = try createDevice(config: TestDevice.config(), deviceName: "Bob-phone").device
        try alice.setDisplayName(name: "Alice")
        try bob.setDisplayName(name: "Bob")
        let bobFp = try alice.addContactBytes(card: try bob.contactCardBytes(), alias: nil)
        _ = try bob.addContactBytes(card: try alice.contactCardBytes(), alias: nil)

        let photo = try PhotoPreparer.prepare(fileAt: try taggedJPEG(), into: dir)
        let ids = try alice.sendAttachments(contacts: [bobFp], items: [photo.input], caption: "",
                                            replyTo: nil, ttlSecs: nil)
        let id = try XCTUnwrap(ids.first)
        let path = try XCTUnwrap(try alice.attachments(messageId: id).first?.path)
        let imported = URL(fileURLWithPath: path)
        XCTAssertNotEqual(imported.standardizedFileURL, photo.url.standardizedFileURL, "moved into the attachments")
        try assertNoMetadata(imported)
        let props = try properties(imported)
        XCTAssertNil(props[kCGImagePropertyGPSDictionary])
        XCTAssertNil((props[kCGImagePropertyTIFFDictionary] as? [CFString: Any])?[kCGImagePropertyTIFFDateTime])
        XCTAssertNil((props[kCGImagePropertyExifDictionary] as? [CFString: Any])?[kCGImagePropertyExifDateTimeOriginal])
    }

    // MARK: Preparation directory

    func testPreparingDirectory() throws {
        let url = try SharedPaths.preparing
        XCTAssertEqual(url.lastPathComponent, "attachments-prep")
        XCTAssertEqual(try url.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
        try Data([1]).write(to: url.appending(path: "left.jpg"))
        try SharedPaths.clearPreparing()
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
        try SharedPaths.clearPreparing()
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: try SharedPaths.preparing.path), [])
    }

    /// A compression killed with the app leaves its scratch folder
    /// (`<preparing>/<UUID>/`) and a half-written file in it: the launch
    /// sweep removes them too.
    func testClearPreparingRemovesScratchFolders() throws {
        let scratch = try SharedPaths.preparing.appending(path: UUID().uuidString, directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: scratch, withIntermediateDirectories: false)
        try Data([1]).write(to: scratch.appending(path: "video.mp4"))
        try SharedPaths.clearPreparing()
        XCTAssertFalse(FileManager.default.fileExists(atPath: scratch.path))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: try SharedPaths.preparing.path), [])
    }
}
