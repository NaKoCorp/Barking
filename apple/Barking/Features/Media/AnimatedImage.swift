import ImageIO
import SwiftUI

/// A sticker or a meme (spec §7): a WebP, GIF or PNG decoded by ImageIO,
/// every frame with its delay. A still image is one frame. Held in memory
/// while its bubble is on screen, never written.
struct AnimatedImage: @unchecked Sendable {
    let frames: [CGImage]
    let delays: [TimeInterval]

    /// Beyond this, the rest of the frames are dropped: a sticker is short.
    static let maxFrames = 300

    /// Nil when ImageIO reads no image from `data`. `maxPixelSize` scales
    /// large frames down (a sticker shows at 160 pt at most). `maxBytes`
    /// keeps frames while all of them decoded (4 bytes a pixel) fit; the
    /// first frame always stays.
    static func decode(_ data: Data, maxPixelSize: Int? = nil, maxBytes: Int? = nil) -> AnimatedImage? {
        guard !data.isEmpty,
              let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
        else { return nil }
        let count = min(CGImageSourceGetCount(source), maxFrames)
        guard count > 0 else { return nil }
        var frames: [CGImage] = []
        var delays: [TimeInterval] = []
        var bytes = 0
        frames.reserveCapacity(count)
        for index in 0..<count {
            guard let frame = image(source, at: index, maxPixelSize: maxPixelSize) else { break }
            bytes += frame.width * frame.height * 4
            if let maxBytes, bytes > maxBytes, !frames.isEmpty { break }
            frames.append(frame)
            delays.append(delay(frameDelay(source, at: index)))
        }
        guard !frames.isEmpty else { return nil }
        return AnimatedImage(frames: frames, delays: delays)
    }

    /// A delay absent or below 20 ms plays at 100 ms, as browsers do.
    static func delay(_ seconds: TimeInterval?) -> TimeInterval {
        guard let seconds, seconds >= 0.02 else { return 0.1 }
        return seconds
    }

    /// One loop's length.
    var duration: TimeInterval { delays.reduce(0, +) }

    /// The frame shown `elapsed` seconds after the start, looping.
    func frameIndex(at elapsed: TimeInterval) -> Int {
        guard frames.count > 1, duration > 0 else { return 0 }
        var t = elapsed.truncatingRemainder(dividingBy: duration)
        for (index, delay) in delays.enumerated() {
            if t < delay { return index }
            t -= delay
        }
        return frames.count - 1
    }

    private static func image(_ source: CGImageSource, at index: Int, maxPixelSize: Int?) -> CGImage? {
        guard let maxPixelSize else { return CGImageSourceCreateImageAtIndex(source, index, nil) }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelSize,
            kCGImageSourceShouldCacheImmediately: true,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, index, options as CFDictionary)
    }

    /// The frame's delay as the file gives it: WebP, GIF or APNG,
    /// unclamped first.
    private static func frameDelay(_ source: CGImageSource, at index: Int) -> TimeInterval? {
        guard let props = CGImageSourceCopyPropertiesAtIndex(source, index, nil) as? [CFString: Any] else { return nil }
        let keys: [(CFString, CFString, CFString)] = [
            (kCGImagePropertyWebPDictionary, kCGImagePropertyWebPUnclampedDelayTime, kCGImagePropertyWebPDelayTime),
            (kCGImagePropertyGIFDictionary, kCGImagePropertyGIFUnclampedDelayTime, kCGImagePropertyGIFDelayTime),
            (kCGImagePropertyPNGDictionary, kCGImagePropertyAPNGUnclampedDelayTime, kCGImagePropertyAPNGDelayTime),
        ]
        for (dictionary, unclamped, clamped) in keys {
            guard let d = props[dictionary] as? [CFString: Any] else { continue }
            if let v = (d[unclamped] as? NSNumber)?.doubleValue, v > 0 { return v }
            if let v = (d[clamped] as? NSNumber)?.doubleValue { return v }
        }
        return nil
    }
}

/// An image from memory, animated when it has frames and `play` holds;
/// otherwise still on its first frame. From bytes, decoded away from the
/// main thread, nothing showing until it is; or already decoded
/// (`AttachmentImages.animated`), so a bubble and the viewer share one
/// decode.
struct AnimatedImageView: View {
    private let data: Data?
    private let given: AnimatedImage?
    var play = true
    /// Frames scaled down to this many pixels at most.
    var maxPixelSize = 480
    /// Told the number of frames once decoded (0: unreadable).
    var onDecoded: (Int) -> Void = { _ in }
    /// Fit (a sticker, a meme) or fill (an album cell).
    var contentMode: ContentMode = .fit
    @State private var decoded: AnimatedImage?
    /// When the loop started: the first frame shows first.
    @State private var start = Date()

    init(data: Data, play: Bool = true, maxPixelSize: Int = 480, onDecoded: @escaping (Int) -> Void = { _ in }) {
        self.data = data
        given = nil
        self.play = play
        self.maxPixelSize = maxPixelSize
        self.onDecoded = onDecoded
    }

    init(image: AnimatedImage, play: Bool = true, contentMode: ContentMode = .fit) {
        data = nil
        given = image
        self.play = play
        self.contentMode = contentMode
    }

    private var image: AnimatedImage? { given ?? decoded }

    var body: some View {
        Group {
            if let image {
                if image.frames.count > 1, play {
                    TimelineView(.animation) { context in
                        frame(image, image.frameIndex(at: context.date.timeIntervalSince(start)))
                    }
                } else {
                    frame(image, 0)
                }
            } else {
                Color.clear
            }
        }
        .accessibilityHidden(true)
        .task(id: data) {
            guard let bytes = data else { return }
            let size = maxPixelSize
            let result = await Task.detached(priority: .userInitiated) {
                AnimatedImage.decode(bytes, maxPixelSize: size)
            }.value
            guard !Task.isCancelled else { return }
            decoded = result
            onDecoded(result?.frames.count ?? 0)
            start = Date()
        }
    }

    private func frame(_ image: AnimatedImage, _ index: Int) -> some View {
        Image(decorative: image.frames[index], scale: 1).resizable().interpolation(.medium)
            .aspectRatio(contentMode: contentMode)
    }
}
