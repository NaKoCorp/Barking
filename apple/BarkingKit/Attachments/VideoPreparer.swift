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

/// A video ready to send (spec partie D): its compressed file in the
/// preparation directory and what its reference says about it.
public struct PreparedVideo: Sendable, Equatable {
    /// `<dir>/<UUID>.mp4`.
    public let url: URL
    public let mime: String
    public let width: UInt16
    public let height: UInt16
    public let durationMs: UInt32
    /// The probe's, from the poster frame.
    public let blurhash: String?
    /// The source file's size.
    public let originalBytes: UInt64
    /// What the source carried and the file lost (`STRIPPED_*` bits).
    public let stripped: UInt8

    /// What `sendAttachments` takes.
    public var input: AttachmentInput {
        AttachmentInput(path: url.path, kind: .video, mime: mime, width: width, height: height,
                        durationMs: durationMs, waveform: nil, fileName: nil, blurhash: blurhash,
                        originalBytes: originalBytes, stripped: stripped)
    }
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

    /// A track's displayed size, unscaled: the bounding box of its
    /// `naturalSize` through its `preferredTransform`, whole pixels. The
    /// one definition for `outputSize` and the share extension's queued
    /// item, so the two ratios agree.
    static func shownSize(natural: CGSize, transform: CGAffineTransform) -> CGSize {
        let shown = CGRect(origin: .zero, size: natural).applying(transform)
        return CGSize(width: abs(shown.width).rounded(), height: abs(shown.height).rounded())
    }

    /// The source's displayed size (its `preferredTransform` applied),
    /// scaled to fit inside `maxLong` x `maxShort` without upscaling, both
    /// sides rounded down to an even number.
    static func outputSize(natural: CGSize, transform: CGAffineTransform) -> CGSize {
        let shown = shownSize(natural: natural, transform: transform)
        let width = shown.width
        let height = shown.height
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

    /// The fewest bits per pixel and frame asked of the encoder in a second
    /// pass (`prepare`). Below about
    /// 0.04, the iPhone's hardware H.264 encoder stops following the target
    /// and writes two to three times more than asked (an iPhone 13 Pro, iOS
    /// 27.2, a busy 720p source: 2.5 Mbit/s for any target up to 1.0
    /// Mbit/s, 0.84 Mbit/s from 1.1 Mbit/s on; at 960 x 720 the step is
    /// between 0.9 and 1.0 Mbit/s). 0.05 keeps a margin above it. The
    /// step shows only on busy content: simple content follows a low target,
    /// and a higher one would only make it heavier, so the first pass keeps
    /// the source's rate. The simulator's software encoder has no such step.
    static let minBitsPerPixel = 0.05

    /// The source's own rate when lower, 1.2 Mbit/s otherwise or when
    /// unknown; never below `minBitsPerPixel` of the output (`width` x
    /// `height` at `fps`, at most 30), and never above 1.2 Mbit/s.
    static func videoBitRate(source: Float, width: Int = 0, height: Int = 0, fps: Float = maxFrameRate) -> Int {
        guard source.isFinite, source >= 1 else { return targetVideoBitRate }
        let frames = fps.isFinite && fps >= 1 ? Double(min(fps, maxFrameRate)) : Double(maxFrameRate)
        let floor = (Double(max(0, width) * max(0, height)) * frames * minBitsPerPixel).rounded(.up)
        return Int(min(Double(targetVideoBitRate), max(Double(source), floor)))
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
        strippedBits(identifiers: items.compactMap(\.identifier))
    }

    static func strippedBits(identifiers: [AVMetadataIdentifier]) -> UInt8 {
        var bits: UInt8 = 0
        for identifier in identifiers {
            if locationIdentifiers.contains(identifier) { bits |= PhotoPreparer.strippedLocation }
            if deviceIdentifiers.contains(identifier) { bits |= PhotoPreparer.strippedDevice }
            if dateIdentifiers.contains(identifier) { bits |= PhotoPreparer.strippedDate }
        }
        return bits
    }

    /// What the source's headers carry beyond AVFoundation's items: the
    /// `mvhd` creation time, which the compression zeroes (a date), and
    /// `mdta` keys that AVFoundation could not name (ffmpeg's, under
    /// `udta`). A file whose headers cannot be walked adds nothing.
    static func headerBits(_ source: URL) -> UInt8 {
        guard let facts = try? MovieTimes.facts(source) else { return 0 }
        let identifiers = facts.keys.compactMap {
            AVMetadataItem.identifier(forKey: $0 as NSString, keySpace: .quickTimeMetadata)
        }
        return strippedBits(identifiers: identifiers) | (facts.created != 0 ? PhotoPreparer.strippedDate : 0)
    }

    /// Every metadata item of the asset (each of its formats) and of its
    /// tracks, plus a location carried by a timed metadata track, whose
    /// samples are not in `track.metadata` (F23), plus `headerBits`.
    private static func stripped(_ asset: AVAsset, tracks: [AVAssetTrack], source: URL) async throws -> UInt8 {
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
        return bits | strippedBits(items) | headerBits(source)
    }

    // MARK: Probe

    /// Duration, output size, estimate, the poster frame's BlurHash and
    /// what the source carried, in a few milliseconds and outside any
    /// queue. Throws `.unreadable` when the source has no video track or no
    /// duration. `mime`: what a source without an extension (a queued
    /// share) is, as `mime(of:given:)` takes it.
    public static func probe(_ source: URL, mime given: String? = nil) async throws -> VideoProbe {
        let mime = mime(of: source, given: given)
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
                stripped: try await stripped(asset, tracks: tracks, source: source),
                videoBitRate: rate, audioBitRate: audioBitRate)
        } catch let error as VideoPreparationError {
            throw error
        } catch let error as CancellationError {
            throw error
        } catch {
            throw VideoPreparationError.unreadable
        }
    }

    /// A picked source keeps its extension: `.mov`, `.mp4`, `.m4v`. What
    /// the source is read as, by the probe and the preview's poster. A
    /// queued share's source has none: the MIME `given` with it, once
    /// `VideoPoster` allowlists it, wins.
    public static func mime(of source: URL, given: String? = nil) -> String {
        if let given, VideoPoster.mimes.contains(given) { return given }
        return UTType(filenameExtension: source.pathExtension)?.preferredMIMEType ?? "video/mp4"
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

// MARK: Compression

extension VideoPreparer {
    /// The free space for important use on `url`'s volume; nil when the
    /// system cannot tell.
    @usableFromInline
    static func freeBytes(at url: URL) -> UInt64? {
        let values = try? url.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
        guard let capacity = values?.volumeAvailableCapacityForImportantUsage, capacity >= 0 else { return nil }
        return UInt64(capacity)
    }

    /// Compresses `source` into `<dir>/<UUID>.mp4` (plan Decisions "AVAssetReader
    /// → AVAssetWriter", "encoding values", "metadata"): its first video and
    /// audio tracks only, fitted and upright, H.264 High and AAC-LC, `moov`
    /// first, no metadata. Refuses a video over 200 MiB by `probe` before
    /// anything is read, and one without the room to write it (`freeBytes`
    /// nil means unknown: it goes ahead). `progress` comes from the writer's
    /// queue, at most every 250 ms, then once with 1.0. The disk filling up
    /// while writing is `.noSpace`; any other writer or reader failure
    /// while `isActive()` is false is `.interrupted`, never a failure. Task
    /// cancellation stops both at once. Nothing is left in `dir` on any
    /// throw.
    public static func prepare(_ source: URL, mime: String? = nil, probe: VideoProbe, into dir: URL,
                               freeBytes: (URL) -> UInt64? = VideoPreparer.freeBytes,
                               isActive: @Sendable () -> Bool = { true },
                               progress: @escaping @Sendable (Double) -> Void) async throws -> PreparedVideo {
        try await prepare(source, mime: mime, probe: probe, into: dir, freeBytes: freeBytes, isActive: isActive,
                          fault: nil, progress: progress)
    }

    /// A writer failure made on purpose (tests only, F34), once `afterFrames`
    /// video frames are in.
    enum Fault {
        /// Seen while appending, as `append` returning false.
        case writerFails(afterFrames: Int)
        /// Seen only in the writer's status, as an encoder failing on its
        /// own thread: no further request for data comes.
        case writerFailsUnseen(afterFrames: Int)
        /// The task cancelled once the writer is finishing the file.
        case cancelledWhileFinishing
    }

    /// What stopped a reader or a writer.
    enum FailureKind: Equatable {
        /// The system took the encoder back (`AVError.operationInterrupted`).
        case interrupted
        /// The disk is full: AVFoundation's, Cocoa's or POSIX's word for it,
        /// on the error or one it wraps.
        case noSpace
        case other
    }

    static func failureKind(_ error: Error?) -> FailureKind {
        var next = error.map { $0 as NSError }
        for _ in 0..<4 {
            guard let current = next else { break }
            switch (current.domain, current.code) {
            case (AVFoundationErrorDomain, AVError.Code.diskFull.rawValue),
                 (NSCocoaErrorDomain, NSFileWriteOutOfSpaceError),
                 (NSPOSIXErrorDomain, Int(ENOSPC)):
                return .noSpace
            case (AVFoundationErrorDomain, AVError.Code.operationInterrupted.rawValue):
                return .interrupted
            default:
                next = current.userInfo[NSUnderlyingErrorKey] as? NSError
            }
        }
        return .other
    }

    /// `prepare`, with a writer failure injected and the output's limit
    /// lowered (tests only, F34).
    static func prepare(_ source: URL, mime: String? = nil, probe: VideoProbe, into dir: URL,
                        freeBytes: (URL) -> UInt64? = VideoPreparer.freeBytes,
                        isActive: @Sendable () -> Bool = { true }, fault: Fault?,
                        maxOutputBytes: UInt64 = VideoPreparer.maxBytes,
                        progress: @escaping @Sendable (Double) -> Void) async throws -> PreparedVideo {
        guard !probe.tooLarge else { throw VideoPreparationError.tooLarge }
        let (needed, overflow) = probe.estimatedBytes.addingReportingOverflow(spaceMargin)
        if let free = freeBytes(dir), overflow || free < needed { throw VideoPreparationError.noSpace }

        let first = try await setupOrUnreadable(source, mime: mime, probe: probe, scale: 1,
                                                videoBitRate: probe.videoBitRate)
        // The writer works in a directory of its own: whatever it leaves
        // there (its temporary files included) goes with it.
        let name = UUID().uuidString
        let work = dir.appending(path: name, directoryHint: .isDirectory)
        defer { try? FileManager.default.removeItem(at: work) }
        do {
            try FileManager.default.createDirectory(at: work, withIntermediateDirectories: false)
        } catch {
            throw VideoPreparationError.unreadable
        }
        var best = (setup: first, url: work.appending(path: "video-1.mp4"), bytes: UInt64(0))
        best.bytes = try await compress(first, to: best.url, fault: fault, isActive: isActive, progress: progress)
        // Busy content (noise, confetti, water) can make the hardware encoder
        // write far more than asked. Then up to two more passes, the
        // smallest file kept: the floor's rate at the same size, which gets
        // it past the step of `minBitsPerPixel`, then a smaller size. Their
        // progress is not reported: the ring stays where the first pass left it.
        func keep(_ setup: Compression.Setup, _ index: Int) async throws {
            let url = work.appending(path: "video-\(index).mp4")
            let bytes = try await compress(setup, to: url, fault: fault, isActive: isActive, progress: { _ in })
            if bytes < best.bytes {
                try? FileManager.default.removeItem(at: best.url)
                best = (setup, url, bytes)
            } else {
                try? FileManager.default.removeItem(at: url)
            }
        }
        let floored = videoBitRate(source: Float(probe.videoBitRate), width: Int(first.width),
                                   height: Int(first.height), fps: Float(first.fps))
        if retryScale(estimated: probe.estimatedBytes, actual: best.bytes, limit: maxOutputBytes) != nil,
           floored > probe.videoBitRate {
            try await keep(try await setupOrUnreadable(source, mime: mime, probe: probe, scale: 1,
                                                       videoBitRate: floored), 2)
        }
        if let scale = retryScale(estimated: probe.estimatedBytes, actual: best.bytes, limit: maxOutputBytes) {
            let size = scaled(CGSize(width: CGFloat(first.width), height: CGFloat(first.height)), by: scale)
            let rate = videoBitRate(source: Float(probe.videoBitRate), width: Int(size.width),
                                    height: Int(size.height), fps: Float(first.fps))
            try await keep(try await setupOrUnreadable(source, mime: mime, probe: probe, scale: scale,
                                                       videoBitRate: rate), 3)
        }
        let setup = best.setup
        let written = best.url
        let bytes = best.bytes
        guard bytes <= maxOutputBytes else { throw VideoPreparationError.tooLarge }
        // The writer stamps when it compressed, to the second, in `mvhd`,
        // each `tkhd` and each `mdhd`: no API clears them, so they are
        // zeroed in place as a voice's are. A file whose headers cannot be
        // walked is refused rather than sent with them.
        do {
            try MovieTimes.zero(written)
        } catch {
            throw VideoPreparationError.unreadable
        }
        let url = dir.appending(path: "\(name).mp4")
        do {
            try FileManager.default.setAttributes(
                [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: written.path)
            try FileManager.default.moveItem(at: written, to: url)
        } catch {
            throw VideoPreparationError.unreadable
        }
        progress(1)
        return PreparedVideo(url: url, mime: "video/mp4", width: setup.width, height: setup.height,
                             durationMs: probe.durationMs, blurhash: probe.blurhash,
                             originalBytes: setup.originalBytes, stripped: probe.stripped)
    }

    /// A pass more than this over the estimate is made again.
    static let retryOvershoot = 1.25

    /// The scale of each side for a smaller pass, or nil when the last one
    /// is close enough: over `retryOvershoot` times `estimated`, or
    /// over `limit`. Once the encoder sits at its quality floor its output
    /// follows the pixel count, so each side shrinks by the square root of
    /// the excess, 5 % under; between half and 95 % of the first size.
    static func retryScale(estimated: UInt64, actual: UInt64, limit: UInt64) -> CGFloat? {
        guard actual > 0, actual > limit || Double(actual) > Double(estimated) * retryOvershoot else { return nil }
        let goal = Double(min(estimated, limit))
        let side = (goal / Double(actual)).squareRoot() * 0.95
        return CGFloat(min(max(side, 0.5), 0.95))
    }

    /// `size` with each side times `scale`, rounded down to an even number,
    /// at least 2.
    static func scaled(_ size: CGSize, by scale: CGFloat) -> CGSize {
        func even(_ side: CGFloat) -> CGFloat { CGFloat(max(2, Int((side * scale).rounded(.down)) & ~1)) }
        return scale >= 1 ? size : CGSize(width: even(size.width), height: even(size.height))
    }

    private static func setupOrUnreadable(_ source: URL, mime: String?, probe: VideoProbe, scale: CGFloat,
                                          videoBitRate: Int) async throws -> Compression.Setup {
        do {
            return try await compressionSetup(source, mime: mime, probe: probe, scale: scale,
                                              videoBitRate: videoBitRate)
        } catch let error as CancellationError {
            throw error
        } catch {
            throw VideoPreparationError.unreadable
        }
    }

    /// One pass into `written`: its size once complete. A cancellation, a
    /// full disk, an interruption or a failure throws as `prepare` says.
    private static func compress(_ setup: Compression.Setup, to written: URL, fault: Fault?,
                                 isActive: @Sendable () -> Bool,
                                 progress: @escaping @Sendable (Double) -> Void) async throws -> UInt64 {
        let job: Compression
        do {
            job = try Compression(setup, output: written, fault: fault, progress: progress)
        } catch {
            throw VideoPreparationError.unreadable
        }
        let outcome = await withTaskCancellationHandler {
            await job.run()
        } onCancel: {
            job.cancel()
        }
        switch outcome {
        case .cancelled:
            throw CancellationError()
        case .failed(.noSpace):
            throw VideoPreparationError.noSpace
        case .failed(let kind):
            throw kind == .interrupted || !isActive() ? VideoPreparationError.interrupted : .unreadable
        case .completed:
            break
        }
        let bytes = (try? FileManager.default.attributesOfItem(atPath: written.path)[.size] as? NSNumber)?
            .uint64Value
        guard let bytes else { throw VideoPreparationError.unreadable }
        return bytes
    }

    /// The reader's side: a composition holding only the source's first
    /// video track and first audio track (no timed metadata track can pass),
    /// and the video composition that fits the frame upright into the
    /// output size times `scale`, in BT.709.
    private static func compressionSetup(_ source: URL, mime given: String?, probe: VideoProbe,
                                         scale: CGFloat, videoBitRate: Int) async throws -> Compression.Setup {
        let size = (try FileManager.default.attributesOfItem(atPath: source.path)[.size] as? NSNumber)?.uint64Value
        guard let originalBytes = size else { throw VideoPreparationError.unreadable }
        let asset = VideoPoster.asset(url: source, mime: mime(of: source, given: given))
        let tracks = try await asset.load(.tracks)
        guard let video = try await firstTrack(.video, of: tracks) else { throw VideoPreparationError.unreadable }
        let (natural, transform, sourceRate, videoRange) = try await video.load(
            .naturalSize, .preferredTransform, .nominalFrameRate, .timeRange)
        let output = scaled(outputSize(natural: natural, transform: transform), by: scale)
        guard output.width > 0, output.height > 0 else { throw VideoPreparationError.unreadable }

        let composition = AVMutableComposition()
        guard let videoTrack = composition.addMutableTrack(withMediaType: .video,
                                                           preferredTrackID: kCMPersistentTrackID_Invalid)
        else { throw VideoPreparationError.unreadable }
        try videoTrack.insertTimeRange(videoRange, of: video, at: videoRange.start)

        var audio: (track: AVMutableCompositionTrack, channels: Int, bitRate: Int)?
        if let sound = try await firstTrack(.audio, of: tracks),
           let bitRate = try await audioBitRate([sound]),
           let track = composition.addMutableTrack(withMediaType: .audio,
                                                   preferredTrackID: kCMPersistentTrackID_Invalid) {
            let range = try await sound.load(.timeRange)
            try track.insertTimeRange(range, of: sound, at: range.start)
            audio = (track, bitRate == monoBitRate ? 1 : 2, bitRate)
        }

        let fps = sourceRate.isFinite && sourceRate >= 1 ? min(sourceRate, maxFrameRate) : maxFrameRate
        let duration = try await composition.load(.duration)
        var layer = AVVideoCompositionLayerInstruction.Configuration(assetTrack: videoTrack)
        layer.setTransform(fitTransform(natural: natural, transform: transform, into: output), at: .zero)
        var instruction = AVVideoCompositionInstruction.Configuration()
        instruction.timeRange = CMTimeRange(start: .zero, duration: duration)
        instruction.layerInstructions = [AVVideoCompositionLayerInstruction(configuration: layer)]
        var configuration = AVVideoComposition.Configuration()
        configuration.instructions = [AVVideoCompositionInstruction(configuration: instruction)]
        configuration.renderSize = output
        // 1/fps on a 90 kHz clock: 29.97 stays 29.97, 60 becomes 30.
        configuration.frameDuration = CMTime(value: CMTimeValue((90_000 / Double(fps)).rounded()), timescale: 90_000)
        configuration.colorPrimaries = AVVideoColorPrimaries_ITU_R_709_2
        configuration.colorTransferFunction = AVVideoTransferFunction_ITU_R_709_2
        configuration.colorYCbCrMatrix = AVVideoYCbCrMatrix_ITU_R_709_2

        return Compression.Setup(
            composition: composition, videoTrack: videoTrack,
            videoComposition: AVVideoComposition(configuration: configuration), audio: audio,
            width: UInt16(output.width), height: UInt16(output.height), fps: Int(fps.rounded()),
            videoBitRate: videoBitRate, duration: duration, originalBytes: originalBytes)
    }

    /// The source's `preferredTransform`, moved back to the origin and
    /// scaled to `size`: the frame comes out upright, filling the output.
    static func fitTransform(natural: CGSize, transform: CGAffineTransform, into size: CGSize) -> CGAffineTransform {
        let shown = CGRect(origin: .zero, size: natural).applying(transform)
        return transform
            .concatenating(CGAffineTransform(translationX: -shown.minX, y: -shown.minY))
            .concatenating(CGAffineTransform(scaleX: size.width / shown.width, y: size.height / shown.height))
    }
}

/// One compression: the reader's outputs pumped into the writer's inputs on
/// one serial queue, which owns every mutable field (hence unchecked).
private final class Compression: @unchecked Sendable {
    struct Setup {
        let composition: AVComposition
        let videoTrack: AVCompositionTrack
        let videoComposition: AVVideoComposition
        let audio: (track: AVMutableCompositionTrack, channels: Int, bitRate: Int)?
        let width: UInt16
        let height: UInt16
        let fps: Int
        let videoBitRate: Int
        let duration: CMTime
        let originalBytes: UInt64
    }

    enum Outcome {
        case completed
        case cancelled
        case failed(VideoPreparer.FailureKind)
    }

    private struct Pump {
        let output: AVAssetReaderOutput
        let input: AVAssetWriterInput
        let isVideo: Bool
    }

    private static let progressInterval: UInt64 = 250_000_000
    /// How often the watchdog looks for a side that failed on its own.
    private static let watchdogInterval = DispatchTimeInterval.milliseconds(500)

    private let queue = DispatchQueue(label: "barking.video-compression", qos: .userInitiated)
    private let reader: AVAssetReader
    private let writer: AVAssetWriter
    private let pumps: [Pump]
    private let duration: Double
    private let fault: VideoPreparer.Fault?
    /// `fault` made the writer fail: what `writer.status == .failed` says.
    private var faulted = false
    private let progress: @Sendable (Double) -> Void

    private var outcome: Outcome?
    private var continuation: CheckedContinuation<Outcome, Never>?
    private var unfinished = 0
    private var frames = 0
    private var reported: (at: UInt64, value: Double)?
    private var watchdog: DispatchSourceTimer?
    /// `finishWriting` is under way: the writer is not cancelled under it.
    private var finishing = false
    /// A cancellation that came while finishing, reported once it is done.
    private var cancelWhenFinished = false

    init(_ setup: Setup, output url: URL, fault: VideoPreparer.Fault?,
         progress: @escaping @Sendable (Double) -> Void) throws {
        reader = try AVAssetReader(asset: setup.composition)
        writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        writer.shouldOptimizeForNetworkUse = true
        writer.metadata = []
        duration = setup.duration.seconds
        self.fault = fault
        self.progress = progress

        let videoOutput = AVAssetReaderVideoCompositionOutput(videoTracks: [setup.videoTrack], videoSettings: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
        ])
        videoOutput.videoComposition = setup.videoComposition
        videoOutput.alwaysCopiesSampleData = false
        let videoInput = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: Int(setup.width),
            AVVideoHeightKey: Int(setup.height),
            AVVideoColorPropertiesKey: [
                AVVideoColorPrimariesKey: AVVideoColorPrimaries_ITU_R_709_2,
                AVVideoTransferFunctionKey: AVVideoTransferFunction_ITU_R_709_2,
                AVVideoYCbCrMatrixKey: AVVideoYCbCrMatrix_ITU_R_709_2,
            ],
            AVVideoCompressionPropertiesKey: [
                AVVideoAverageBitRateKey: setup.videoBitRate,
                AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
                AVVideoExpectedSourceFrameRateKey: setup.fps,
                AVVideoMaxKeyFrameIntervalKey: setup.fps * 2,
                AVVideoMaxKeyFrameIntervalDurationKey: 2,
            ],
        ])
        var pumps = [Pump(output: videoOutput, input: videoInput, isVideo: true)]

        if let audio = setup.audio {
            var layout = AudioChannelLayout()
            layout.mChannelLayoutTag = audio.channels == 1 ? kAudioChannelLayoutTag_Mono : kAudioChannelLayoutTag_Stereo
            let layoutData = Data(bytes: &layout, count: MemoryLayout<AudioChannelLayout>.size)
            let audioOutput = AVAssetReaderAudioMixOutput(audioTracks: [audio.track], audioSettings: [
                AVFormatIDKey: kAudioFormatLinearPCM,
                AVSampleRateKey: 44_100,
                AVNumberOfChannelsKey: audio.channels,
                AVChannelLayoutKey: layoutData,
                AVLinearPCMBitDepthKey: 16,
                AVLinearPCMIsFloatKey: false,
                AVLinearPCMIsBigEndianKey: false,
                AVLinearPCMIsNonInterleaved: false,
            ])
            audioOutput.alwaysCopiesSampleData = false
            let audioInput = AVAssetWriterInput(mediaType: .audio, outputSettings: [
                AVFormatIDKey: kAudioFormatMPEG4AAC,
                AVSampleRateKey: 44_100,
                AVNumberOfChannelsKey: audio.channels,
                AVChannelLayoutKey: layoutData,
                AVEncoderBitRateKey: audio.bitRate,
            ])
            pumps.append(Pump(output: audioOutput, input: audioInput, isVideo: false))
        }

        for pump in pumps {
            pump.input.expectsMediaDataInRealTime = false
            guard reader.canAdd(pump.output), writer.canAdd(pump.input) else {
                throw VideoPreparationError.unreadable
            }
            reader.add(pump.output)
            writer.add(pump.input)
        }
        self.pumps = pumps
    }

    /// Runs to the end, a failure or a cancellation.
    func run() async -> Outcome {
        await withCheckedContinuation { (waiting: CheckedContinuation<Outcome, Never>) in
            queue.async {
                self.continuation = waiting
                if self.outcome == nil { self.start() } else { self.resume() }
            }
        }
    }

    /// From any thread: stops the reader and the writer.
    func cancel() {
        queue.async {
            if self.finishing { self.cancelWhenFinished = true } else { self.stop(.cancelled) }
        }
    }

    // On `queue` from here on.

    private func start() {
        guard reader.startReading() else { return stop(failure(reader.error)) }
        guard writer.startWriting() else { return stop(failure(writer.error)) }
        writer.startSession(atSourceTime: .zero)
        // An encoder or decoder failing on its own thread (a background
        // expiry, -11847) asks for no more data: nothing else would notice.
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.schedule(deadline: .now() + Self.watchdogInterval, repeating: Self.watchdogInterval)
        timer.setEventHandler { [weak self] in self?.stopIfFailed() }
        timer.resume()
        watchdog = timer
        unfinished = pumps.count
        for index in pumps.indices {
            pumps[index].input.requestMediaDataWhenReady(on: queue) { [weak self] in self?.drain(index) }
        }
    }

    private func drain(_ index: Int) {
        let pump = pumps[index]
        while outcome == nil, !faulted, pump.input.isReadyForMoreMediaData {
            guard let sample = pump.output.copyNextSampleBuffer() else {
                guard reader.status != .failed else { return stop(failure(reader.error)) }
                pump.input.markAsFinished()
                unfinished -= 1
                if unfinished == 0 { finish() }
                return
            }
            if pump.isVideo {
                frames += 1
                switch fault {
                case .writerFails(let afterFrames) where frames > afterFrames:
                    return stop(.failed(.other))
                case .writerFailsUnseen(let afterFrames) where frames > afterFrames:
                    faulted = true
                    return
                default:
                    break
                }
                report(CMSampleBufferGetPresentationTimeStamp(sample))
            }
            guard pump.input.append(sample) else { return stop(failure(writer.error)) }
        }
        stopIfFailed()
    }

    /// Ends the job when the reader or the writer has failed.
    private func stopIfFailed() {
        if writer.status == .failed || faulted {
            stop(failure(writer.error))
        } else if reader.status == .failed {
            stop(failure(reader.error))
        }
    }

    private func finish() {
        finishing = true
        // The test's cancellation lands before `finishWriting` can end.
        if case .cancelledWhileFinishing = fault { cancelWhenFinished = true }
        writer.finishWriting { [self] in
            queue.async {
                if self.cancelWhenFinished {
                    self.stop(.cancelled)
                } else {
                    self.stop(self.writer.status == .completed ? .completed : self.failure(self.writer.error))
                }
            }
        }
    }

    /// The fraction done at `time`, at most every 250 ms, never going back
    /// and below 1 (1 is said once, when the file is ready).
    private func report(_ time: CMTime) {
        guard time.isNumeric, duration > 0 else { return }
        let now = DispatchTime.now().uptimeNanoseconds
        if let reported, now - reported.at < Self.progressInterval { return }
        let value = max(reported?.value ?? 0, min(max(time.seconds / duration, 0), 0.999))
        reported = (now, value)
        progress(value)
    }

    private func failure(_ error: Error?) -> Outcome {
        .failed(VideoPreparer.failureKind(error))
    }

    private func stop(_ result: Outcome) {
        guard outcome == nil else { return }
        outcome = result
        watchdog?.cancel()
        watchdog = nil
        switch result {
        case .completed:
            break
        case .cancelled, .failed:
            if reader.status == .reading { reader.cancelReading() }
            if !finishing, writer.status == .writing { writer.cancelWriting() }
        }
        resume()
    }

    private func resume() {
        guard let waiting = continuation, let outcome else { return }
        continuation = nil
        waiting.resume(returning: outcome)
    }
}
