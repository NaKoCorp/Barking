import AVFoundation
import CoreGraphics

/// The still that stands for a video (plan Decisions "poster frame"): the
/// frame at min(1 s, half the duration), within half a second, upright.
/// The sender's BlurHash and the recipient's poster come from the same
/// frame. A file kept by the core has no extension, so every asset is
/// opened with a MIME override, and that MIME comes from an allowlist: a
/// received one is never trusted as is.
public enum VideoPoster {
    /// The MIME types given to AVFoundation as they are; any other is read
    /// as `video/mp4`.
    public static let mimes: Set<String> = ["video/mp4", "video/quicktime"]

    /// The asset options for `mime`: the override, allowlisted.
    public static func options(mime: String) -> [String: Any] {
        [AVURLAssetOverrideMIMETypeKey: mimes.contains(mime) ? mime : "video/mp4"]
    }

    /// min(1 s, duration / 2): frame 0 is often black. Zero for an empty or
    /// unknown duration.
    public static func time(duration: CMTime) -> CMTime {
        guard duration.isNumeric, duration > .zero else { return .zero }
        return CMTimeMinimum(CMTime(value: 1, timescale: 1),
                             CMTimeMultiplyByRatio(duration, multiplier: 1, divisor: 2))
    }

    /// The video at `url`, read as `mime` once allowlisted.
    public static func asset(url: URL, mime: String) -> AVURLAsset {
        AVURLAsset(url: url, options: options(mime: mime))
    }

    /// The poster frame, its long side at most `maxPixel` pixels. It reads
    /// only `moov` and the first second, so a received head whose later
    /// chunks are missing or still zeros will do, whatever the download's
    /// phase. Throws when the file is missing or unreadable.
    public static func image(url: URL, mime: String, maxPixel: Int) async throws -> CGImage {
        let asset = asset(url: url, mime: mime)
        let duration = try await asset.load(.duration)
        let generator = AVAssetImageGenerator(asset: asset)
        generator.appliesPreferredTrackTransform = true
        let side = CGFloat(max(1, maxPixel))
        generator.maximumSize = CGSize(width: side, height: side)
        let tolerance = CMTime(value: 1, timescale: 2)
        generator.requestedTimeToleranceBefore = tolerance
        generator.requestedTimeToleranceAfter = tolerance
        return try await generator.image(at: time(duration: duration)).image
    }
}
