import AVFoundation
import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import Barking
@testable import BarkingKit

/// The video probe and its size rules (plan Task 3, Decisions "encoding
/// values", "estimate and the 200 Mo refusal" and "metadata"): the output
/// size fitted inside 1280 x 720, the bit rates, the estimate and the
/// longest duration it lets through, and what the source carried. Then the
/// compression (plan Task 4): 720p H.264/AAC, upright, faststart, with no
/// metadata left, and nothing left behind when it stops.
final class VideoPreparerTests: XCTestCase {
    /// The sources.
    private var dir: URL!
    /// The outputs, apart so "nothing left" is "empty".
    private var out: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "video-\(UUID().uuidString)")
        out = dir.appending(path: "out")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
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

    /// The unscaled shown size is the bounding box of the natural size
    /// through the transform: the same for `outputSize` and the share
    /// extension's queued item (Task 3 fix).
    func testShownSize() {
        let natural = CGSize(width: 1920, height: 1080)
        XCTAssertEqual(VideoPreparer.shownSize(natural: natural, transform: .identity), natural)
        XCTAssertEqual(VideoPreparer.shownSize(natural: natural, transform: CGAffineTransform(rotationAngle: .pi / 2)),
                       CGSize(width: 1080, height: 1920))
        XCTAssertEqual(VideoPreparer.shownSize(natural: natural, transform: CGAffineTransform(rotationAngle: .pi)),
                       natural)
        // A 45° turn: the bounding box (2121 x 2121), not the turned size vector.
        let turned = VideoPreparer.shownSize(natural: natural, transform: CGAffineTransform(rotationAngle: .pi / 4))
        XCTAssertEqual(turned.width, 2121, accuracy: 1)
        XCTAssertEqual(turned.height, 2121, accuracy: 1)
    }

    func testBitRate() {
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 0), 1_200_000)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 5_000_000), 1_200_000)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 800_000), 800_000)
        // The second pass's floor of 0.05 bit per pixel and frame: never under it, never over 1.2 Mbit/s.
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 800_000, width: 1280, height: 720, fps: 30), 1_200_000)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 800_000, width: 960, height: 720, fps: 30), 1_036_800)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 500_000, width: 960, height: 540, fps: 25), 648_000)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 200_000, width: 640, height: 360, fps: 60), 345_600)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 500_000, width: 640, height: 360, fps: .nan), 500_000)
        XCTAssertEqual(VideoPreparer.videoBitRate(source: 0, width: 640, height: 360, fps: 30), 1_200_000)
    }

    func testRetryScale() {
        let limit = VideoPreparer.maxBytes
        XCTAssertNil(VideoPreparer.retryScale(estimated: 1_000_000, actual: 1_250_000, limit: limit))
        XCTAssertNil(VideoPreparer.retryScale(estimated: 1_000_000, actual: 0, limit: limit))
        let twice = VideoPreparer.retryScale(estimated: 1_000_000, actual: 2_000_000, limit: limit)
        XCTAssertEqual(Double(twice ?? 0), 0.5.squareRoot() * 0.95, accuracy: 1e-9)
        XCTAssertEqual(VideoPreparer.retryScale(estimated: 1_000_000, actual: 40_000_000, limit: limit), 0.5)
        let justOver = VideoPreparer.retryScale(estimated: 1_000_000, actual: 1_260_000, limit: limit)
        XCTAssertEqual(Double(justOver ?? 0), (1 / 1.26).squareRoot() * 0.95, accuracy: 1e-9)
        let overLimit = VideoPreparer.retryScale(estimated: 1_000_000, actual: 1_000_001, limit: 1_000_000)
        XCTAssertEqual(Double(overLimit ?? 0), 0.95, accuracy: 1e-5, "just over the limit: a second pass all the same")
        // Over the limit, even close to the estimate: smaller, aiming under the limit.
        let over = VideoPreparer.retryScale(estimated: limit, actual: limit + (8 << 20), limit: limit)
        XCTAssertEqual(Double(over ?? 0), (Double(limit) / Double(limit + (8 << 20))).squareRoot() * 0.95,
                       accuracy: 1e-9)
    }

    func testScaled() {
        XCTAssertEqual(VideoPreparer.scaled(CGSize(width: 1280, height: 720), by: 1), CGSize(width: 1280, height: 720))
        XCTAssertEqual(VideoPreparer.scaled(CGSize(width: 1280, height: 720), by: 0.672),
                       CGSize(width: 860, height: 482))
        XCTAssertEqual(VideoPreparer.scaled(CGSize(width: 720, height: 1280), by: 0.5), CGSize(width: 360, height: 640))
        XCTAssertEqual(VideoPreparer.scaled(CGSize(width: 2, height: 2), by: 0.5), CGSize(width: 2, height: 2))
    }

    /// A first pass far over the estimate (here made so by a probe that
    /// promises a quarter of what it writes) is made again: the smallest
    /// file is kept, it still fits the source's shape, and nothing of the
    /// other passes is left.
    func testOvershootIsMadeAgain() async throws {
        var options = VideoFixture.Options()
        options.size = CGSize(width: 1280, height: 720)
        options.seconds = 2
        let source = try await VideoFixture.write(options, to: dir)
        let real = try await VideoPreparer.probe(source)
        let first = try await VideoPreparer.prepare(source, probe: real, into: out, freeBytes: { _ in nil },
                                                    progress: { _ in })
        let firstBytes = try XCTUnwrap(try FileManager.default.attributesOfItem(atPath: first.url.path)[.size]
            as? NSNumber).uint64Value
        try FileManager.default.removeItem(at: first.url)
        let promised = VideoProbe(durationMs: real.durationMs, width: real.width, height: real.height,
                                  estimatedBytes: firstBytes / 4, blurhash: real.blurhash, stripped: real.stripped,
                                  videoBitRate: real.videoBitRate, audioBitRate: real.audioBitRate)
        let again = try await VideoPreparer.prepare(source, probe: promised, into: out, freeBytes: { _ in nil },
                                                    progress: { _ in })
        let againBytes = try XCTUnwrap(try FileManager.default.attributesOfItem(atPath: again.url.path)[.size]
            as? NSNumber).uint64Value
        XCTAssertLessThanOrEqual(againBytes, firstBytes, "the smallest pass is kept")
        XCTAssertEqual(Double(again.width) / Double(again.height), 16.0 / 9.0, accuracy: 0.02)
        XCTAssertEqual(again.width % 2, 0)
        XCTAssertEqual(again.height % 2, 0)
        let tracks = try await AVURLAsset(url: again.url).loadTracks(withMediaType: .video)
        let size = try await XCTUnwrap(tracks.first).load(.naturalSize)
        XCTAssertEqual(size, CGSize(width: CGFloat(again.width), height: CGFloat(again.height)))
        XCTAssertEqual(try MovieTimes.read(again.url), Array(repeating: 0, count: 10), "headers zeroed")
        XCTAssertEqual(try outputs(), [again.url.lastPathComponent])
    }

    /// ffmpeg writes its `mdta` keys under `udta`, where AVFoundation reads
    /// them as unnamed items: the header walk still names them, and the
    /// `mvhd` date counts too.
    func testFFmpegKeysCount() async throws {
        let source = try XCTUnwrap(Bundle(for: Self.self).url(forResource: "ffmpeg-mdta", withExtension: "mov"))
        let facts = try MovieTimes.facts(source)
        XCTAssertEqual(facts.keys, ["com.apple.quicktime.location.ISO6709", "com.apple.quicktime.make",
                                    "com.apple.quicktime.model", "creation_time"])
        XCTAssertNotEqual(facts.created, 0)
        XCTAssertEqual(VideoPreparer.headerBits(source), 7)
        let probe = try await VideoPreparer.probe(source)
        XCTAssertEqual(probe.stripped, 7)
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
        let source = try await VideoFixture.write(options, to: dir)
        let probe = try await VideoPreparer.probe(source)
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
        // No metadata item, but the writer stamped its `mvhd` with the time
        // it wrote the file, which the compression zeroes: a date.
        XCTAssertEqual(bareProbe.stripped, PhotoPreparer.strippedDate)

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

    /// A picked source is read as its extension says; a queued one (no
    /// extension) as the MIME given, once allowlisted.
    func testMimeOfSource() {
        XCTAssertEqual(VideoPreparer.mime(of: URL(filePath: "/a/clip.mov")), "video/quicktime")
        XCTAssertEqual(VideoPreparer.mime(of: URL(filePath: "/a/clip.mp4")), "video/mp4")
        XCTAssertEqual(VideoPreparer.mime(of: URL(filePath: "/a/7/source")), "video/mp4")
        XCTAssertEqual(VideoPreparer.mime(of: URL(filePath: "/a/7/source"), given: "video/quicktime"),
                       "video/quicktime")
        XCTAssertEqual(VideoPreparer.mime(of: URL(filePath: "/a/7/source"), given: "video/mp4"), "video/mp4")
        XCTAssertEqual(VideoPreparer.mime(of: URL(filePath: "/a/7/source"), given: "text/html"), "video/mp4",
                       "never trusted as is")
        XCTAssertEqual(VideoPreparer.mime(of: URL(filePath: "/a/clip.mov"), given: "application/x-evil"),
                       "video/quicktime")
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

    // MARK: Compression

    /// Collects the progress values from the writer's queue.
    private final class Recorder: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [Double] = []
        var values: [Double] { lock.withLock { stored } }
        func record(_ value: Double) { lock.withLock { stored.append(value) } }
    }

    private func outputs() throws -> [String] {
        try FileManager.default.contentsOfDirectory(atPath: out.path)
    }

    private func prepare(_ options: VideoFixture.Options = .init(),
                         progress: @escaping @Sendable (Double) -> Void = { _ in })
        async throws -> (probe: VideoProbe, prepared: PreparedVideo) {
        let source = try await VideoFixture.write(options, to: dir)
        let probe = try await VideoPreparer.probe(source)
        let prepared = try await VideoPreparer.prepare(source, probe: probe, into: out, progress: progress)
        return (probe, prepared)
    }

    private func expect(_ expected: VideoPreparationError, file: StaticString = #filePath, line: UInt = #line,
                        _ body: () async throws -> PreparedVideo) async {
        do {
            _ = try await body()
            XCTFail("expected \(expected)", file: file, line: line)
        } catch {
            XCTAssertEqual(error as? VideoPreparationError, expected, "\(error)", file: file, line: line)
        }
        XCTAssertEqual(try outputs(), [], "nothing left", file: file, line: line)
    }

    /// The raw-bytes half of Review Focus 2: none of the fixture's strings
    /// nor the atoms that would carry them.
    private func assertNoMetadataBytes(_ url: URL, file: StaticString = #filePath, line: UInt = #line) throws {
        let bytes = try Data(contentsOf: url)
        var needles: [(String, Data)] = [
            VideoFixture.location, VideoFixture.make, "Barking Test", VideoFixture.model, VideoFixture.created,
            "com.apple.quicktime.",
        ].map { ($0, Data($0.utf8)) }
        for atom in ["xyz", "mak", "mod", "swr", "day"] {
            needles.append(("©\(atom)", Data([0xA9]) + Data(atom.utf8)))
        }
        for (name, needle) in needles {
            XCTAssertNil(bytes.range(of: needle), "\(name) left in the file", file: file, line: line)
        }
    }

    /// The top-level atom types, walked from offset 0.
    private func topLevelAtoms(_ url: URL) throws -> [String] {
        let bytes = try Data(contentsOf: url)
        func uint(_ at: Int, _ count: Int) -> UInt64 {
            bytes[at..<at + count].reduce(0) { $0 << 8 | UInt64($1) }
        }
        var atoms: [String] = []
        var offset = 0
        while offset + 8 <= bytes.count {
            var size = uint(offset, 4)
            let type = String(decoding: bytes[offset + 4..<offset + 8], as: UTF8.self)
            if size == 1, offset + 16 <= bytes.count { size = uint(offset + 8, 8) }
            if size == 0 { size = UInt64(bytes.count - offset) }
            atoms.append(type)
            guard size >= 8 else { break }
            offset += Int(size)
        }
        return atoms
    }

    /// Review Focus 2: location, make, model, software, date and a timed
    /// location track in; none of it out, through AVFoundation and in bytes.
    func testNoMetadataLeft() async throws {
        let (_, prepared) = try await prepare()
        XCTAssertEqual(prepared.stripped, 7)
        let asset = AVURLAsset(url: prepared.url)
        let metadata = try await asset.load(.metadata)
        XCTAssertEqual(metadata, [])
        for format in try await asset.load(.availableMetadataFormats) {
            let items = try await asset.loadMetadata(for: format)
            XCTAssertEqual(items, [], "\(format.rawValue)")
        }
        let tracks = try await asset.load(.tracks)
        for track in tracks {
            let items = try await track.load(.metadata)
            XCTAssertEqual(items, [], "\(track.mediaType.rawValue)")
        }
        XCTAssertEqual(tracks.map(\.mediaType).sorted { $0.rawValue < $1.rawValue }, [.audio, .video])
        // Neither the source's capture date nor the writer's own clock: the
        // times of `mvhd`, both `tkhd` and both `mdhd` are zeroed.
        XCTAssertEqual(try MovieTimes.read(prepared.url), Array(repeating: 0, count: 10),
                       "mvhd, two tkhd and two mdhd, two times each")
        let created = try await asset.load(.creationDate)
        if let value = try await created?.load(.dateValue) {
            XCTAssertGreaterThan(abs(value.timeIntervalSinceNow), 86_400 * 365, "\(value)")
        }
        try assertNoMetadataBytes(prepared.url)
    }

    func testFaststartAndUpright() async throws {
        var options = VideoFixture.Options()
        options.transform = CGAffineTransform(rotationAngle: .pi / 2)
        let (_, prepared) = try await prepare(options)
        let atoms = try topLevelAtoms(prepared.url)
        let moov = try XCTUnwrap(atoms.firstIndex(of: "moov"), "\(atoms)")
        let mdat = try XCTUnwrap(atoms.firstIndex(of: "mdat"), "\(atoms)")
        XCTAssertLessThan(moov, mdat, "\(atoms)")
        let videos = try await AVURLAsset(url: prepared.url).loadTracks(withMediaType: .video)
        let video = try XCTUnwrap(videos.first)
        let (natural, transform) = try await video.load(.naturalSize, .preferredTransform)
        XCTAssertEqual(transform, .identity)
        XCTAssertEqual(natural, CGSize(width: 720, height: 1280))
        XCTAssertEqual(prepared.width, 720)
        XCTAssertEqual(prepared.height, 1280)
        XCTAssertEqual(prepared.mime, "video/mp4")
        XCTAssertEqual(prepared.url.pathExtension, "mp4")
        XCTAssertEqual(prepared.url.deletingLastPathComponent().standardizedFileURL, out.standardizedFileURL)
        let input = prepared.input
        XCTAssertEqual(input.kind, .video)
        XCTAssertEqual(input.durationMs, prepared.durationMs)
        XCTAssertNil(input.waveform)
        XCTAssertNil(input.fileName)
    }

    /// Review Focus 1: 60 fps in, at most 30 out; H.264 and AAC.
    func testFrameRateAndCodec() async throws {
        var options = VideoFixture.Options()
        options.size = CGSize(width: 1280, height: 720)
        options.fps = 60
        let (_, prepared) = try await prepare(options)
        let asset = AVURLAsset(url: prepared.url)
        let videos = try await asset.loadTracks(withMediaType: .video)
        let video = try XCTUnwrap(videos.first)
        let (rate, videoFormats) = try await video.load(.nominalFrameRate, .formatDescriptions)
        XCTAssertLessThanOrEqual(rate, 30.5)
        XCTAssertEqual(videoFormats.map(CMFormatDescriptionGetMediaSubType), [kCMVideoCodecType_H264])
        let audios = try await asset.loadTracks(withMediaType: .audio)
        let audio = try XCTUnwrap(audios.first)
        let audioFormats = try await audio.load(.formatDescriptions)
        XCTAssertEqual(audioFormats.map(CMFormatDescriptionGetMediaSubType), [kAudioFormatMPEG4AAC])
        let description = try XCTUnwrap(audioFormats.first.flatMap(CMAudioFormatDescriptionGetStreamBasicDescription))
        XCTAssertLessThanOrEqual(description.pointee.mChannelsPerFrame, 2)
    }

    /// Busy content: the output stays within the estimate and above half
    /// of it. Per-pixel noise hits the encoder's floor (~21.7 Mbit/s at
    /// 720p) whatever the target; the 200 MiB check after compression
    /// guards it instead (C-D-T4).
    func testSizeNearEstimate() async throws {
        var options = VideoFixture.Options()
        options.size = CGSize(width: 1280, height: 720)
        options.seconds = 12
        options.noise = true
        options.pattern = .blocks
        let (probe, prepared) = try await prepare(options)
        let bytes = try XCTUnwrap(try FileManager.default.attributesOfItem(atPath: prepared.url.path)[.size]
            as? NSNumber).uint64Value
        let ratio = Double(bytes) / Double(probe.estimatedBytes)
        XCTAssertLessThanOrEqual(bytes, probe.estimatedBytes, "ratio \(ratio)")
        XCTAssertGreaterThanOrEqual(bytes * 2, probe.estimatedBytes, "ratio \(ratio)")
    }

    func testNoAudioTrack() async throws {
        var options = VideoFixture.Options()
        options.audio = false
        let (probe, prepared) = try await prepare(options)
        XCTAssertNil(probe.audioBitRate)
        XCTAssertEqual(try MovieTimes.read(prepared.url), Array(repeating: 0, count: 6), "mvhd, tkhd, mdhd")
        let tracks = try await AVURLAsset(url: prepared.url).load(.tracks)
        XCTAssertEqual(tracks.map(\.mediaType), [.video])
    }

    func testProgressReportedAndEnds() async throws {
        let recorder = Recorder()
        _ = try await prepare(progress: { recorder.record($0) })
        let values = recorder.values
        XCTAssertGreaterThanOrEqual(values.count, 2, "\(values)")
        XCTAssertEqual(values.last, 1.0)
        XCTAssertEqual(values.filter { $0 == 1.0 }.count, 1, "\(values)")
        XCTAssertEqual(values, values.sorted(), "never decreases")
    }

    func testCancelLeavesNothing() async throws {
        var options = VideoFixture.Options()
        options.seconds = 8
        let source = try await VideoFixture.write(options, to: dir)
        let probe = try await VideoPreparer.probe(source)
        let started = expectation(description: "first progress")
        let once = Recorder()
        let output = out!
        let task = Task {
            try await VideoPreparer.prepare(source, probe: probe, into: output) { value in
                once.record(value)
                if once.values.count == 1 { started.fulfill() }
            }
        }
        await fulfillment(of: [started], timeout: 30)
        task.cancel()
        do {
            _ = try await task.value
            XCTFail("cancelled")
        } catch {
            XCTAssertTrue(error is CancellationError, "\(error)")
        }
        XCTAssertEqual(try outputs(), [])
    }

    /// An encoder failing on its own thread asks for no more data: the job
    /// still ends, as a failure, with nothing left (review I1).
    func testWriterFailingUnseenEnds() async throws {
        let source = try await VideoFixture.write(.init(), to: dir)
        let probe = try await VideoPreparer.probe(source)
        let output = out!
        let task = Task {
            try await VideoPreparer.prepare(source, probe: probe, into: output, freeBytes: { _ in nil },
                                            isActive: { false }, fault: .writerFailsUnseen(afterFrames: 5),
                                            progress: { _ in })
        }
        let ended = expectation(description: "ended")
        let watcher = Task {
            _ = await task.result
            ended.fulfill()
        }
        await fulfillment(of: [ended], timeout: 10)
        task.cancel()
        await watcher.value
        do {
            _ = try await task.value
            XCTFail("the writer failed")
        } catch {
            XCTAssertEqual(error as? VideoPreparationError, .interrupted, "\(error)")
        }
        XCTAssertEqual(try outputs(), [])
    }

    /// Cancelled while the writer finishes the file: not cancelled under
    /// it, still reported as cancelled, nothing left (review M2).
    func testCancelWhileFinishingLeavesNothing() async throws {
        let source = try await VideoFixture.write(.init(), to: dir)
        let probe = try await VideoPreparer.probe(source)
        do {
            _ = try await VideoPreparer.prepare(source, probe: probe, into: out, fault: .cancelledWhileFinishing,
                                                progress: { _ in })
            XCTFail("cancelled")
        } catch {
            XCTAssertTrue(error is CancellationError, "\(error)")
        }
        XCTAssertEqual(try outputs(), [])
    }

    /// What a reader or writer error means (review M3): the disk full is
    /// "no space", the system stopping it is an interruption.
    func testFailureKinds() {
        XCTAssertEqual(VideoPreparer.failureKind(AVError(.diskFull)), .noSpace)
        XCTAssertEqual(VideoPreparer.failureKind(NSError(domain: NSCocoaErrorDomain,
                                                         code: NSFileWriteOutOfSpaceError)), .noSpace)
        let underlying = NSError(domain: AVFoundationErrorDomain, code: AVError.Code.diskFull.rawValue,
                                 userInfo: [NSUnderlyingErrorKey: NSError(domain: NSPOSIXErrorDomain,
                                                                          code: Int(ENOSPC))])
        XCTAssertEqual(VideoPreparer.failureKind(underlying), .noSpace)
        XCTAssertEqual(VideoPreparer.failureKind(NSError(domain: NSPOSIXErrorDomain, code: Int(ENOSPC))), .noSpace)
        XCTAssertEqual(VideoPreparer.failureKind(AVError(.operationInterrupted)), .interrupted)
        XCTAssertEqual(VideoPreparer.failureKind(AVError(.unknown)), .other)
        XCTAssertEqual(VideoPreparer.failureKind(nil), .other)
    }

    func testRefusals() async throws {
        let source = try await VideoFixture.write(.init(), to: dir)
        let probe = try await VideoPreparer.probe(source)
        let output = out!

        // Over 200 MiB by the estimate: refused before anything is read or written.
        let huge = VideoProbe(durationMs: probe.durationMs, width: probe.width, height: probe.height,
                              estimatedBytes: VideoPreparer.maxBytes + 1, blurhash: probe.blurhash,
                              stripped: probe.stripped, videoBitRate: probe.videoBitRate,
                              audioBitRate: probe.audioBitRate)
        XCTAssertTrue(huge.tooLarge)
        await expect(.tooLarge) {
            try await VideoPreparer.prepare(source, probe: huge, into: output, progress: { _ in
                XCTFail("no progress for a refused video")
            })
        }

        await expect(.noSpace) {
            try await VideoPreparer.prepare(source, probe: probe, into: output, freeBytes: { _ in 1 << 20 },
                                            progress: { _ in })
        }

        // The writer failing while the app is not active: interrupted, not failed (F34).
        await expect(.interrupted) {
            try await VideoPreparer.prepare(source, probe: probe, into: output, freeBytes: { _ in nil },
                                            isActive: { false }, fault: .writerFails(afterFrames: 5), progress: { _ in })
        }
        // The same failure while active is a failure.
        await expect(.unreadable) {
            try await VideoPreparer.prepare(source, probe: probe, into: output, freeBytes: { _ in nil },
                                            isActive: { true }, fault: .writerFails(afterFrames: 5), progress: { _ in })
        }

        let garbage = dir.appending(path: "garbage.mp4")
        try Data((0..<65_536).map { _ in UInt8.random(in: 0...255) }).write(to: garbage)
        await expect(.unreadable) {
            try await VideoPreparer.prepare(garbage, probe: probe, into: output, progress: { _ in })
        }

        // Over the limit once compressed (an encoder's overshoot): refused
        // and removed. The limit is lowered for the test (F34).
        await expect(.tooLarge) {
            try await VideoPreparer.prepare(source, probe: probe, into: output, freeBytes: { _ in nil },
                                            fault: nil, maxOutputBytes: 1024, progress: { _ in })
        }

        // Unknown free space: go ahead (F34).
        let prepared = try await VideoPreparer.prepare(source, probe: probe, into: output, freeBytes: { _ in nil },
                                                       progress: { _ in })
        XCTAssertTrue(FileManager.default.fileExists(atPath: prepared.url.path))
    }

    /// Spec: no metadata in a sent video, checked on the file the core
    /// imported, not only on the prepared one.
    func testImportedVideoHasNoMetadata() async throws {
        let alice = try createDevice(config: TestDevice.config(), deviceName: "Alice-phone").device
        let bob = try createDevice(config: TestDevice.config(), deviceName: "Bob-phone").device
        try alice.setDisplayName(name: "Alice")
        try bob.setDisplayName(name: "Bob")
        let bobFp = try alice.addContactBytes(card: try bob.contactCardBytes(), alias: nil)
        _ = try bob.addContactBytes(card: try alice.contactCardBytes(), alias: nil)

        let (_, prepared) = try await prepare()
        let ids = try alice.sendAttachments(contacts: [bobFp], items: [prepared.input], caption: "",
                                            replyTo: nil, ttlSecs: nil)
        let id = try XCTUnwrap(ids.first)
        let path = try XCTUnwrap(try alice.attachments(messageId: id).first?.path)
        let imported = URL(fileURLWithPath: path)
        XCTAssertNotEqual(imported.standardizedFileURL, prepared.url.standardizedFileURL, "moved into the attachments")
        try assertNoMetadataBytes(imported)
    }
}
