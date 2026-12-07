import AVFoundation
import CoreGraphics
import UniformTypeIdentifiers

/// What the probe learns of a video the moment it is added (plan Decisions
/// "probe first, then compression"), before any compression: enough to size
/// its bubble, show its estimate and refuse it when it cannot fit.
public struct VideoProbe: Sendable, Equatable {
    public let durationMs: UInt32
    /// The output size: fitted inside 1280 x 720, upright, even sides.
    public let width: UInt16
    public let height: UInt16
    /// The compressed file's expected size (`VideoPreparer.estimatedBytes`).
    public let estimatedBytes: UInt64
    /// The poster frame's BlurHash, the one sent.
    public let blurhash: String?
    /// What the source carried and the file will lose (`STRIPPED_*` bits).
    public let stripped: UInt8
    /// The bit rates the compression will use; no audio rate without sound.
    public let videoBitRate: Int
    public let audioBitRate: Int?

    /// Over 200 MiB even compressed: refused before any compression.
    public var tooLarge: Bool { estimatedBytes > VideoPreparer.maxBytes }
}

public enum VideoPreparationError: Error, Equatable {
    /// AVFoundation cannot read the source as a video (no video track, no
    /// duration, damaged, missing).
    case unreadable
    /// Over 200 MiB (`MAX_ATTACHMENT_BYTES`), estimated or compressed.
    case tooLarge
    /// Not enough free space to write the compressed file.
    case noSpace
    /// iOS took the time back: not a failure, the compression starts again.
    case interrupted
    /// The compressed file could not be written.
    case writeFailed
}

/// Video preparation (spec partie D, plan Decisions "encoding values",
/// "estimate and the 200 Mo refusal" and "metadata"): the probe and the
/// rules it applies. The output fits inside 1280 x 720 in its own
/// orientation, never upscaled, at most 1.2 Mbit/s of H.264 and 96 kbit/s
/// (stereo) or 64 kbit/s (mono) of AAC.
public enum VideoPreparer {
    /// The attachment limit (`MAX_ATTACHMENT_BYTES`), photos' GIFs included.
    public static let maxBytes: UInt64 = 200 << 20
    static let maxLong: CGFloat = 1280
    static let maxShort: CGFloat = 720
    static let targetVideoBitRate = 1_200_000
    static let stereoBitRate = 96_000
    static let monoBitRate = 64_000
    static let maxFrameRate: Float = 30
    /// Free space kept beyond the estimate before compressing.
    static let spaceMargin: UInt64 = 100 << 20
    /// The container's share of the estimate.
    private static let containerBytes: UInt64 = 32 << 10

    /// The longest video whose estimate at full rate fits in `maxBytes`, in
    /// whole seconds: 1 232 s, about 20 min 32 s. The camera stops there.
    public static var maxDurationMs: UInt32 {
        let fullRate = UInt64(targetVideoBitRate + stereoBitRate)
        // ceil(s × rate × 1.05 / 8) + container ≤ max  ⇔  s × rate × 105 ≤ (max − container) × 800.
        let seconds = (maxBytes - containerBytes) * 800 / (fullRate * 105)
        return UInt32(seconds) * 1000
    }

    /// The source's displayed size (its `preferredTransform` applied),
    /// scaled to fit inside `maxLong` x `maxShort` without upscaling, both
    /// sides rounded down to an even number.
    static func outputSize(natural: CGSize, transform: CGAffineTransform) -> CGSize {
        let shown = CGRect(origin: .zero, size: natural).applying(transform)
        let width = abs(shown.width).rounded()
        let height = abs(shown.height).rounded()
        let long = max(width, height)
        let short = min(width, height)
        // The scale as a ratio of whole numbers, so 1080 × 1280 / 1920 is 720 exactly.
        var ratio: (num: CGFloat, den: CGFloat) = (1, 1)
        if long * ratio.num > maxLong * ratio.den { ratio = (maxLong, long) }
        if short * ratio.num > maxShort * ratio.den { ratio = (maxShort, short) }
        func even(_ side: CGFloat) -> CGFloat {
            CGFloat(Int((side * ratio.num / ratio.den).rounded(.down)) & ~1)
        }
        return CGSize(width: even(width), height: even(height))
    }

    /// The source's own rate when lower, 1.2 Mbit/s otherwise or when unknown.
    static func videoBitRate(source: Float) -> Int {
        guard source.isFinite, source >= 1 else { return targetVideoBitRate }
        return Int(min(Float(targetVideoBitRate), source))
    }

    /// Whole milliseconds of `seconds`, at least 1, clamped to `UInt32`:
    /// a hostile 64-bit duration never traps.
    static func durationMs(seconds: Double) -> UInt32 {
        guard seconds.isFinite else { return UInt32.max }
        return UInt32(min(max((seconds * 1000).rounded(), 1), Double(UInt32.max)))
    }

    /// ceil(duration × (video + audio) / 8 × 1.05) + 32 KiB: 5 % for the
    /// encoder's overshoot, plus the container. Integer arithmetic, so a
    /// minute at full rate is 10 238 768 bytes exactly.
    public static func estimatedBytes(durationMs: UInt32, videoBitRate: Int, audioBitRate: Int?) -> UInt64 {
        let (bits, o1) = UInt64(max(0, videoBitRate)).addingReportingOverflow(UInt64(max(0, audioBitRate ?? 0)))
        let (timed, o2) = UInt64(durationMs).multipliedReportingOverflow(by: bits)
        let (scaled, o3) = timed.multipliedReportingOverflow(by: 105)
        // Out of range (never for the app's own rates): as large as can be.
        guard !o1, !o2, !o3 else { return UInt64.max }
        let divisor: UInt64 = 1000 * 8 * 100
        return scaled / divisor + (scaled % divisor == 0 ? 0 : 1) + containerBytes
    }

    // MARK: Metadata

    private static let locationIdentifiers: Set<AVMetadataIdentifier> = [
        .commonIdentifierLocation,
        .quickTimeMetadataLocationISO6709, .quickTimeMetadataLocationName, .quickTimeMetadataLocationBody,
        .quickTimeMetadataLocationNote, .quickTimeMetadataLocationRole, .quickTimeMetadataLocationDate,
        .quickTimeMetadataLocationHorizontalAccuracyInMeters,
        .quickTimeUserDataLocationISO6709, .identifier3GPUserDataLocation,
    ]
    private static let deviceIdentifiers: Set<AVMetadataIdentifier> = [
        .commonIdentifierMake, .commonIdentifierModel, .commonIdentifierSoftware,
        .quickTimeMetadataMake, .quickTimeMetadataModel, .quickTimeMetadataSoftware,
        .quickTimeUserDataMake, .quickTimeUserDataModel, .quickTimeUserDataSoftware,
    ]
    private static let dateIdentifiers: Set<AVMetadataIdentifier> = [
        .commonIdentifierCreationDate, .quickTimeMetadataCreationDate, .quickTimeUserDataCreationDate,
        .isoUserDataDate,
    ]

    /// The `STRIPPED_*` bits of `items`, matched by identifier: a location,
    /// the device (make, model, software), the creation date.
    static func strippedBits(_ items: [AVMetadataItem]) -> UInt8 {
        var bits: UInt8 = 0
        for identifier in items.compactMap(\.identifier) {
            if locationIdentifiers.contains(identifier) { bits |= PhotoPreparer.strippedLocation }
            if deviceIdentifiers.contains(identifier) { bits |= PhotoPreparer.strippedDevice }
            if dateIdentifiers.contains(identifier) { bits |= PhotoPreparer.strippedDate }
        }
        return bits
    }

    /// Every metadata item of the asset (each of its formats) and of its
    /// tracks, plus a location carried by a timed metadata track, whose
    /// samples are not in `track.metadata` (F23).
    private static func stripped(_ asset: AVAsset, tracks: [AVAssetTrack]) async throws -> UInt8 {
        var items = try await asset.load(.metadata)
        for format in try await asset.load(.availableMetadataFormats) {
            items += try await asset.loadMetadata(for: format)
        }
        var bits: UInt8 = 0
        for track in tracks {
            items += try await track.load(.metadata)
            guard track.mediaType == .metadata else { continue }
            for description in try await track.load(.formatDescriptions) {
                let identifiers = CMMetadataFormatDescriptionGetIdentifiers(description) as? [String] ?? []
                if identifiers.contains(where: { locationIdentifiers.contains(AVMetadataIdentifier(rawValue: $0)) }) {
                    bits |= PhotoPreparer.strippedLocation
                }
            }
        }
        return bits | strippedBits(items)
    }

    // MARK: Probe

    /// Duration, output size, estimate, the poster frame's BlurHash and
    /// what the source carried, in a few milliseconds and outside any
    /// queue. Throws `.unreadable` when the source has no video track or no
    /// duration.
    public static func probe(_ source: URL) async throws -> VideoProbe {
        let mime = UTType(filenameExtension: source.pathExtension)?.preferredMIMEType ?? "video/mp4"
        let asset = VideoPoster.asset(url: source, mime: mime)
        do {
            let tracks = try await asset.load(.tracks)
            guard let video = try await firstTrack(.video, of: tracks) else {
                throw VideoPreparationError.unreadable
            }
            let duration = try await asset.load(.duration)
            guard duration.isNumeric, duration.seconds > 0 else { throw VideoPreparationError.unreadable }
            let durationMs = durationMs(seconds: duration.seconds)

            let (natural, transform, sourceRate) = try await video.load(.naturalSize, .preferredTransform,
                                                                        .estimatedDataRate)
            let size = outputSize(natural: natural, transform: transform)
            guard size.width > 0, size.height > 0 else { throw VideoPreparationError.unreadable }

            let audioBitRate = try await audioBitRate(tracks)
            let rate = videoBitRate(source: sourceRate)
            let poster: CGImage?
            do { poster = try await VideoPoster.image(url: source, mime: mime, maxPixel: 64) }
            catch is CancellationError { throw CancellationError() }
            catch { poster = nil }
            return VideoProbe(
                durationMs: durationMs, width: UInt16(size.width), height: UInt16(size.height),
                estimatedBytes: estimatedBytes(durationMs: durationMs, videoBitRate: rate,
                                               audioBitRate: audioBitRate),
                blurhash: poster.flatMap { BlurHash.encode($0) },
                stripped: try await stripped(asset, tracks: tracks),
                videoBitRate: rate, audioBitRate: audioBitRate)
        } catch let error as VideoPreparationError {
            throw error
        } catch let error as CancellationError {
            throw error
        } catch {
            throw VideoPreparationError.unreadable
        }
    }

    /// The first enabled track of `type`, else its first track: the one the
    /// compression keeps.
    private static func firstTrack(_ type: AVMediaType, of tracks: [AVAssetTrack]) async throws -> AVAssetTrack? {
        let matching = tracks.filter { $0.mediaType == type }
        for track in matching where try await track.load(.isEnabled) { return track }
        return matching.first
    }

    /// 64 kbit/s for a mono source, 96 kbit/s for anything wider (sent as
    /// stereo), nil without an audio track.
    private static func audioBitRate(_ tracks: [AVAssetTrack]) async throws -> Int? {
        guard let audio = try await firstTrack(.audio, of: tracks) else { return nil }
        let channels = try await audio.load(.formatDescriptions).lazy
            .compactMap { CMAudioFormatDescriptionGetStreamBasicDescription($0)?.pointee.mChannelsPerFrame }
            .first ?? 2
        return channels == 1 ? monoBitRate : stereoBitRate
    }
}
