import BarkingKit
import Foundation
import ImageIO

/// The pictures of the album bubbles and the viewer (spec partie C): a
/// photo downsampled by ImageIO to the pixels it shows at (never decoded
/// at full size), a GIF's frames, a video's poster frame (partie D), a
/// BlurHash placeholder. Kept in one cache of 64 MB, by path and size; the
/// files are never written.
actor AttachmentImages {
    static let shared = AttachmentImages()

    /// The cache's cost limit, in decoded bytes.
    static let cacheBytes = 64 << 20
    /// An animated GIF's frames, decoded, at most: the rest are dropped.
    static let maxAnimatedBytes = 48 << 20
    /// A BlurHash is decoded this small, then scaled up by the view.
    static let blurSide = 32

    private final class Entry {
        let image: CGImage?
        let animated: AnimatedImage?
        init(image: CGImage) { self.image = image; animated = nil }
        init(animated: AnimatedImage) { image = nil; self.animated = animated }
    }

    private let cache: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.totalCostLimit = cacheBytes
        return cache
    }()

    /// The keys cached from each file path, so that a file that goes away
    /// takes its pictures with it.
    private var keysByPath: [String: Set<NSString>] = [:]

    private func store(_ entry: Entry, key: NSString, path: String, cost: Int) {
        cache.setObject(entry, forKey: key, cost: cost)
        keysByPath[path, default: []].insert(key)
    }

    /// Drops everything decoded from the files at `paths` (photos, GIF
    /// frames, posters): their message was erased, nothing may outlive it.
    func evict(paths: [String]) {
        for path in paths {
            for key in keysByPath.removeValue(forKey: path) ?? [] { cache.removeObject(forKey: key) }
        }
    }

    /// The photo at `path`, its long side at most `maxPixel` pixels,
    /// orientation applied; nil when ImageIO cannot read it.
    func image(path: String, maxPixel: Int) async -> CGImage? {
        let key = "i\(maxPixel):\(path)" as NSString
        if let hit = cache.object(forKey: key)?.image { return hit }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: max(1, maxPixel),
            kCGImageSourceShouldCacheImmediately: true,
        ]
        guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL,
                                                      [kCGImageSourceShouldCache: false] as CFDictionary),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
        else { return nil }
        store(Entry(image: image), key: key, path: path, cost: image.bytesPerRow * image.height)
        return image
    }

    /// The GIF at `path`, every frame within `maxPixel` pixels, kept while
    /// all the frames fit `maxBytes` (`maxAnimatedBytes` by default, the
    /// viewer's; a bubble's cell asks for less); nil when ImageIO cannot read it.
    func animated(path: String, maxPixel: Int, maxBytes: Int = maxAnimatedBytes) async -> AnimatedImage? {
        let key = "a\(maxPixel)/\(maxBytes):\(path)" as NSString
        if let hit = cache.object(forKey: key)?.animated { return hit }
        guard let data = try? Data(contentsOf: URL(fileURLWithPath: path), options: .mappedIfSafe),
              let image = AnimatedImage.decode(data, maxPixelSize: max(1, maxPixel),
                                               maxBytes: maxBytes)
        else { return nil }
        let cost = image.frames.reduce(0) { $0 + $1.bytesPerRow * $1.height }
        store(Entry(animated: image), key: key, path: path, cost: cost)
        return image
    }

    /// The poster frame of the video at `path` (`VideoPoster`), its long
    /// side at most `maxPixel` pixels; nil when it cannot be read yet. A
    /// failure is not cached: a received head tried again once `Ready` gets
    /// its poster. Kept in memory only, never on disk.
    func poster(path: String, mime: String, maxPixel: Int) async -> CGImage? {
        let key = "poster|\(path)|\(maxPixel)" as NSString
        if let hit = cache.object(forKey: key)?.image { return hit }
        guard let image = try? await VideoPoster.image(url: URL(fileURLWithPath: path), mime: mime,
                                                       maxPixel: maxPixel)
        else { return nil }
        store(Entry(image: image), key: key, path: path, cost: image.bytesPerRow * image.height)
        return image
    }

    /// The placeholder of a BlurHash, 32 x 32 pixels whatever the hash
    /// says; nil for a malformed hash.
    func blur(_ hash: String) -> CGImage? {
        let key = "b:\(hash)" as NSString
        if let hit = cache.object(forKey: key)?.image { return hit }
        guard let image = BlurHash.decode(hash, width: Self.blurSide, height: Self.blurSide) else { return nil }
        cache.setObject(Entry(image: image), forKey: key, cost: image.bytesPerRow * image.height)
        return image
    }
}
