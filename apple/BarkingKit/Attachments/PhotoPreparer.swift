import CoreGraphics
import Foundation
import ImageIO
import UIKit
import UniformTypeIdentifiers

/// A photo ready to send (spec partie C): its file in the preparation
/// directory and what its reference says about it.
public struct PreparedPhoto: Sendable, Equatable {
    /// `<dir>/<UUID>.jpg`, or `.gif` for an animated GIF.
    public let url: URL
    public let mime: String
    public let width: UInt16
    public let height: UInt16
    public let blurhash: String?
    /// The source's size (a file), or its decoded size (a camera image).
    public let originalBytes: UInt64
    /// What the source carried and the file lost (`STRIPPED_*` bits).
    public let stripped: UInt8
    /// An animated GIF, re-muxed rather than turned into a JPEG.
    public let animated: Bool

    /// What `sendAttachments` takes.
    public var input: AttachmentInput {
        AttachmentInput(path: url.path, kind: .photo, mime: mime, width: width, height: height,
                        durationMs: nil, waveform: nil, fileName: nil, blurhash: blurhash,
                        originalBytes: originalBytes, stripped: stripped)
    }
}

public enum PhotoPreparationError: Error {
    /// ImageIO cannot read the source (not an image, damaged, missing).
    case unreadable
    /// An animated GIF over 200 MiB (`MAX_ATTACHMENT_BYTES`).
    case tooLarge
    /// The prepared file could not be written.
    case writeFailed
}

/// Photo preparation (spec partie C, plan Decisions "photo pipeline" and
/// "metadata bits"). ImageIO only, never a full-size decode: a still image
/// becomes a JPEG of at most 2048 px on its long side (never upscaled),
/// upright, drawn over white into an 8-bit sRGB context, quality 0.8, with no
/// property but its geometry. An animated GIF is re-muxed frame by frame with
/// only its delays and loop count: no XMP, comment or other extension.
public enum PhotoPreparer {
    public static let maxSide = 2048
    public static let quality = 0.8
    /// An animated GIF is sent as is (no resize): at most the attachment limit.
    static let maxAnimatedBytes = VideoPreparer.maxBytes
    /// An animated GIF's canvas is decoded whole for each frame: a few-MB
    /// file can declare 65535 x 65535, so a larger canvas is refused first.
    static let maxAnimatedPixels = 50_000_000

    /// `attachment::STRIPPED_*` of the core.
    static let strippedLocation: UInt8 = 1
    static let strippedDevice: UInt8 = 2
    static let strippedDate: UInt8 = 4

    // MARK: Shown size

    /// The pixel size of the image at `url` as shown: its primary image's
    /// header (`CGImageSourceGetPrimaryImageIndex`, nothing decoded), EXIF
    /// orientations 5 to 8 turning it a quarter. Nil when ImageIO cannot
    /// read it. The one reader for the composer's preview and the share
    /// extension's queued item, so both match what `prepare` outputs.
    public static func shownPixelSize(of url: URL) -> CGSize? {
        let options = [kCGImageSourceShouldCache: false] as CFDictionary
        guard let source = CGImageSourceCreateWithURL(url as CFURL, options),
              CGImageSourceGetCount(source) > 0,
              let properties = CGImageSourceCopyPropertiesAtIndex(source, CGImageSourceGetPrimaryImageIndex(source),
                                                                  options) as? [CFString: Any],
              let width = (properties[kCGImagePropertyPixelWidth] as? NSNumber)?.doubleValue,
              let height = (properties[kCGImagePropertyPixelHeight] as? NSNumber)?.doubleValue,
              width > 0, height > 0
        else { return nil }
        let orientation = (properties[kCGImagePropertyOrientation] as? NSNumber)?.intValue ?? 1
        return (5...8).contains(orientation) ? CGSize(width: height, height: width)
                                             : CGSize(width: width, height: height)
    }

    // MARK: Sources

    /// Prepares the image file at `source` (HEIC, JPEG, PNG, GIF, WebP,
    /// anything ImageIO reads) into `dir`. Nothing is left in `dir` on failure.
    public static func prepare(fileAt source: URL, into dir: URL) throws -> PreparedPhoto {
        let size = (try? FileManager.default.attributesOfItem(atPath: source.path)[.size]) as? NSNumber
        guard let size,
              let image = CGImageSourceCreateWithURL(source as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary),
              let type = CGImageSourceGetType(image),
              CGImageSourceGetCount(image) > 0
        else { throw PhotoPreparationError.unreadable }
        let originalBytes = size.uint64Value
        let primary = CGImageSourceGetPrimaryImageIndex(image)
        let properties = CGImageSourceCopyPropertiesAtIndex(image, primary, nil) as? [CFString: Any] ?? [:]
        let stripped = strippedBits(properties) | xmpBits(CGImageSourceCopyMetadataAtIndex(image, primary, nil))

        if type as String == UTType.gif.identifier, CGImageSourceGetCount(image) > 1 {
            guard originalBytes <= maxAnimatedBytes else { throw PhotoPreparationError.tooLarge }
            return try remuxGIF(image, primary: primary, originalBytes: originalBytes, stripped: stripped, into: dir)
        }

        let options: [CFString: Any] = [
            kCGImageSourceThumbnailMaxPixelSize: maxSide,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let thumbnail = CGImageSourceCreateThumbnailAtIndex(image, primary, options as CFDictionary) else {
            throw PhotoPreparationError.unreadable
        }
        return try writeJPEG(try opaque(thumbnail), originalBytes: originalBytes, stripped: stripped, into: dir)
    }

    /// Prepares a photo from the camera: drawn upright at scale 1 (long side
    /// at most 2048), then written as a file source is. `metadata` (the
    /// picker's `mediaMetadata`) only says what was removed.
    public static func prepare(cameraImage: UIImage, metadata: [String: Any]?, into dir: URL) throws -> PreparedPhoto {
        let pixels = CGSize(width: cameraImage.size.width * cameraImage.scale,
                            height: cameraImage.size.height * cameraImage.scale)
        guard pixels.width >= 1, pixels.height >= 1 else { throw PhotoPreparationError.unreadable }
        let factor = min(1, CGFloat(maxSide) / max(pixels.width, pixels.height))
        let target = CGSize(width: max(1, (pixels.width * factor).rounded()),
                            height: max(1, (pixels.height * factor).rounded()))
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        format.preferredRange = .standard
        let rendered = UIGraphicsImageRenderer(size: target, format: format).image { context in
            UIColor.white.setFill()
            context.fill(CGRect(origin: .zero, size: target))
            cameraImage.draw(in: CGRect(origin: .zero, size: target))
        }
        guard let upright = rendered.cgImage else { throw PhotoPreparationError.unreadable }
        let properties = Dictionary(uniqueKeysWithValues: (metadata ?? [:]).map { ($0.key as CFString, $0.value) })
        return try writeJPEG(try opaque(upright), originalBytes: UInt64(pixels.width * pixels.height * 4),
                             stripped: strippedBits(properties), into: dir)
    }

    // MARK: Metadata bits

    /// What the source's properties carry that the output drops: a GPS
    /// dictionary (location); TIFF Make/Model, Exif LensMake/LensModel or
    /// BodySerialNumber (device); Exif DateTimeOriginal/DateTimeDigitized or
    /// TIFF DateTime (date).
    static func strippedBits(_ properties: [CFString: Any]) -> UInt8 {
        let tiff = properties[kCGImagePropertyTIFFDictionary] as? [String: Any] ?? [:]
        let exif = properties[kCGImagePropertyExifDictionary] as? [String: Any] ?? [:]
        func has(_ dict: [String: Any], _ keys: [CFString]) -> Bool { keys.contains { dict[$0 as String] != nil } }
        var bits: UInt8 = 0
        if properties[kCGImagePropertyGPSDictionary] != nil { bits |= strippedLocation }
        if has(tiff, [kCGImagePropertyTIFFMake, kCGImagePropertyTIFFModel])
            || has(exif, [kCGImagePropertyExifLensMake, kCGImagePropertyExifLensModel,
                          kCGImagePropertyExifBodySerialNumber]) {
            bits |= strippedDevice
        }
        if has(tiff, [kCGImagePropertyTIFFDateTime])
            || has(exif, [kCGImagePropertyExifDateTimeOriginal, kCGImagePropertyExifDateTimeDigitized]) {
            bits |= strippedDate
        }
        return bits
    }

    /// The same from an XMP packet (a GIF carries its metadata there).
    private static func xmpBits(_ metadata: CGImageMetadata?) -> UInt8 {
        guard let metadata else { return 0 }
        func has(_ paths: [String]) -> Bool {
            paths.contains { CGImageMetadataCopyTagWithPath(metadata, nil, $0 as CFString) != nil }
        }
        var bits: UInt8 = 0
        if has(["exif:GPSLatitude", "exif:GPSLongitude"]) { bits |= strippedLocation }
        if has(["tiff:Make", "tiff:Model", "exifEX:LensMake", "exifEX:LensModel", "exifEX:BodySerialNumber"]) {
            bits |= strippedDevice
        }
        if has(["xmp:CreateDate", "exif:DateTimeOriginal", "exif:DateTimeDigitized", "tiff:DateTime"]) {
            bits |= strippedDate
        }
        return bits
    }

    // MARK: Output

    /// `image` drawn over white into an 8-bit sRGB opaque bitmap: a CMYK, a
    /// 16-bit or a transparent source comes out as plain sRGB.
    private static func opaque(_ image: CGImage) throws -> CGImage {
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: image.width, height: image.height, bitsPerComponent: 8,
                                      bytesPerRow: 0, space: space,
                                      bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
        else { throw PhotoPreparationError.unreadable }
        let rect = CGRect(x: 0, y: 0, width: image.width, height: image.height)
        context.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        context.fill(rect)
        context.draw(image, in: rect)
        guard let flat = context.makeImage() else { throw PhotoPreparationError.unreadable }
        return flat
    }

    private static func writeJPEG(_ image: CGImage, originalBytes: UInt64, stripped: UInt8,
                                  into dir: URL) throws -> PreparedPhoto {
        let url = try write(into: dir, type: .jpeg, count: 1) { destination in
            let properties: [CFString: Any] = [
                kCGImageDestinationLossyCompressionQuality: quality,
                kCGImagePropertyOrientation: 1,
            ]
            CGImageDestinationAddImage(destination, image, properties as CFDictionary)
        }
        return PreparedPhoto(url: url, mime: "image/jpeg", width: UInt16(clamping: image.width),
                             height: UInt16(clamping: image.height), blurhash: BlurHash.encode(image),
                             originalBytes: originalBytes, stripped: stripped, animated: false)
    }

    /// Every frame of `source`, pixels unchanged, with only its delay; the
    /// file keeps only its loop count. The canvas size is checked from the
    /// header before any frame is decoded.
    private static func remuxGIF(_ source: CGImageSource, primary: Int, originalBytes: UInt64, stripped: UInt8,
                                 into dir: URL) throws -> PreparedPhoto {
        let count = CGImageSourceGetCount(source)
        let file = CGImageSourceCopyProperties(source, nil) as? [CFString: Any]
        let gifFile = file?[kCGImagePropertyGIFDictionary] as? [CFString: Any]
        let frame = CGImageSourceCopyPropertiesAtIndex(source, primary, nil) as? [CFString: Any]
        guard let width = (gifFile?[kCGImagePropertyGIFCanvasPixelWidth] ?? frame?[kCGImagePropertyPixelWidth]) as? Int,
              let height = (gifFile?[kCGImagePropertyGIFCanvasPixelHeight] ?? frame?[kCGImagePropertyPixelHeight]) as? Int,
              width > 0, height > 0
        else { throw PhotoPreparationError.unreadable }
        guard width * height <= maxAnimatedPixels else { throw PhotoPreparationError.tooLarge }
        let loop = gifFile?[kCGImagePropertyGIFLoopCount]
        let url = try write(into: dir, type: .gif, count: count) { destination in
            if let loop {
                let properties = [kCGImagePropertyGIFDictionary: [kCGImagePropertyGIFLoopCount: loop]]
                CGImageDestinationSetProperties(destination, properties as CFDictionary)
            }
            for index in 0..<count {
                try autoreleasepool {
                    guard let frame = CGImageSourceCreateImageAtIndex(source, index, nil) else {
                        throw PhotoPreparationError.unreadable
                    }
                    let frameProperties = CGImageSourceCopyPropertiesAtIndex(source, index, nil) as? [CFString: Any]
                    let gif = frameProperties?[kCGImagePropertyGIFDictionary] as? [CFString: Any] ?? [:]
                    var delays: [CFString: Any] = [:]
                    for key in [kCGImagePropertyGIFDelayTime, kCGImagePropertyGIFUnclampedDelayTime] {
                        if let value = gif[key] { delays[key] = value }
                    }
                    let properties = [kCGImagePropertyGIFDictionary: delays]
                    CGImageDestinationAddImage(destination, frame, properties as CFDictionary)
                }
            }
        }
        let options: [CFString: Any] = [
            kCGImageSourceThumbnailMaxPixelSize: 64,
            kCGImageSourceCreateThumbnailFromImageAlways: true,
        ]
        let preview = CGImageSourceCreateThumbnailAtIndex(source, primary, options as CFDictionary)
            .flatMap { try? opaque($0) }
        return PreparedPhoto(url: url, mime: "image/gif", width: UInt16(clamping: width),
                             height: UInt16(clamping: height), blurhash: preview.flatMap { BlurHash.encode($0) },
                             originalBytes: originalBytes, stripped: stripped, animated: true)
    }

    /// Writes `<dir>/<UUID>.<ext>` through `fill`, readable once the device
    /// has been unlocked after a reboot; removes it on any failure.
    private static func write(into dir: URL, type: UTType, count: Int,
                              _ fill: (CGImageDestination) throws -> Void) throws -> URL {
        let ext = type == .gif ? "gif" : "jpg"
        let url = dir.appending(path: "\(UUID().uuidString).\(ext)")
        guard let destination = CGImageDestinationCreateWithURL(url as CFURL, type.identifier as CFString, count, nil)
        else { throw PhotoPreparationError.writeFailed }
        do {
            try fill(destination)
            guard CGImageDestinationFinalize(destination) else { throw PhotoPreparationError.writeFailed }
            try FileManager.default.setAttributes(
                [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: url.path)
        } catch {
            try? FileManager.default.removeItem(at: url)
            throw error as? PhotoPreparationError ?? .writeFailed
        }
        return url
    }
}
