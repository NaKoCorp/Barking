import AVFoundation
import ImageIO
import UniformTypeIdentifiers
import XCTest
@testable import Barking
@testable import BarkingKit

/// The voice format, its waveform and its preparation (plan Task 3,
/// Decisions "recording format", "metadata" and "waveform"; pre-flight F10,
/// F11): the 32-byte packing and what a hostile length draws, the levels and
/// the live meter, the file the recording settings make, and a prepared
/// voice's duration, waveform, reference and refusals.
final class VoicePreparerTests: XCTestCase {
    /// The sources.
    private var dir: URL!
    /// The outputs, apart so "nothing left" is "empty".
    private var out: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "voice-\(UUID().uuidString)")
        out = dir.appending(path: "out")
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private func outContents() throws -> [String] {
        try FileManager.default.contentsOfDirectory(atPath: out.path)
    }

    // MARK: Waveform

    func testPackUnpack() {
        let packed = VoiceWaveform.pack([1, 2] + [UInt8](repeating: 0, count: 62))
        XCTAssertEqual(packed.count, 32)
        XCTAssertEqual(packed.first, 0x12)
        XCTAssertEqual(Array(packed.dropFirst()), [UInt8](repeating: 0, count: 31))

        let values = (0..<64).map { UInt8($0 % 16) }
        XCTAssertEqual(VoiceWaveform.unpack(VoiceWaveform.pack(values)), values)
    }

    /// Review Focus 4: a received waveform of the wrong length draws flat.
    func testUnpackRejectsWrongLength() {
        let flat = [UInt8](repeating: 0, count: 64)
        XCTAssertEqual(VoiceWaveform.unpack(nil), flat)
        XCTAssertEqual(VoiceWaveform.unpack(Data(repeating: 0xFF, count: 31)), flat)
        XCTAssertEqual(VoiceWaveform.unpack(Data(repeating: 0xFF, count: 33)), flat)
        XCTAssertEqual(VoiceWaveform.unpack(Data(count: 31)), flat)
        XCTAssertEqual(VoiceWaveform.unpack(Data(count: 33)), flat)
    }

    func testLevels() {
        let levels = VoiceWaveform.levels(rms: [0, 0.5, 1] + [Float](repeating: 0, count: 61))
        XCTAssertEqual(levels.count, 64)
        XCTAssertEqual(Array(levels.prefix(3)), [0, 8, 15])
        XCTAssertEqual(Array(levels.dropFirst(3)), [UInt8](repeating: 0, count: 61))
        XCTAssertEqual(VoiceWaveform.levels(rms: [Float](repeating: 0, count: 64)),
                       [UInt8](repeating: 0, count: 64))
    }

    func testMeter() {
        XCTAssertEqual(VoiceWaveform.meter(db: -60), 0)
        XCTAssertEqual(VoiceWaveform.meter(db: -25), 8)
        XCTAssertEqual(VoiceWaveform.meter(db: 0), 15)
        XCTAssertEqual(VoiceWaveform.meter(db: 3), 15)
        XCTAssertEqual(VoiceWaveform.meter(db: -.infinity), 0)
        XCTAssertEqual(VoiceWaveform.meter(db: .nan), 0)
    }

    // MARK: Format

    func testFormatOfAFile() async throws {
        let url = try VoiceFixture.write(seconds: 10, to: dir)
        let tracks = try await AVURLAsset(url: url).loadTracks(withMediaType: .audio)
        let track = try XCTUnwrap(tracks.first)
        let descriptions = try await track.load(.formatDescriptions)
        let description = try XCTUnwrap(descriptions.first)
        let basic = try XCTUnwrap(CMAudioFormatDescriptionGetStreamBasicDescription(description)?.pointee)
        XCTAssertEqual(basic.mFormatID, kAudioFormatMPEG4AAC)
        XCTAssertEqual(basic.mChannelsPerFrame, 1)
        XCTAssertEqual(basic.mSampleRate, 24_000)

        // The encoded audio alone: the writer also pads the file's header
        // to 32 KiB, which a 10 s file would count as 26 kbit/s.
        let audioBytes = Double(try await track.load(.totalSampleDataLength))
        let bitRate = audioBytes * 8 / 10
        XCTAssertTrue((28_000...40_000).contains(bitRate), "\(bitRate) bit/s")
        let fileBytes = try XCTUnwrap(try FileManager.default.attributesOfItem(atPath: url.path)[.size] as? NSNumber)
            .doubleValue
        let container = fileBytes - audioBytes
        XCTAssertTrue((0...40_000).contains(container), "\(container) bytes of container")
        // One minute stays near 240 000 bytes of audio, plus the container.
        let minute = audioBytes * 6 + container
        XCTAssertTrue((210_000...300_000).contains(minute), "\(minute) bytes a minute")
    }

    // MARK: Preparation

    func testPrepare() async throws {
        let source = try VoiceFixture.write(seconds: 3, to: dir)
        let voice = try await VoicePreparer.prepare(source, into: out)
        XCTAssertTrue((2950...3050).contains(voice.durationMs), "\(voice.durationMs) ms")
        XCTAssertEqual(voice.waveform.count, 32)
        XCTAssertEqual(voice.url.deletingLastPathComponent().standardizedFileURL, out.standardizedFileURL)
        XCTAssertEqual(voice.url.pathExtension, "m4a")
        XCTAssertNotNil(UUID(uuidString: voice.url.deletingPathExtension().lastPathComponent))
        XCTAssertTrue(FileManager.default.fileExists(atPath: source.path), "the recording is not moved")
        let size = try FileManager.default.attributesOfItem(atPath: voice.url.path)[.size] as? NSNumber
        XCTAssertEqual(voice.bytes, size?.uint64Value)

        let values = VoiceWaveform.unpack(voice.waveform)
        for (earlier, later) in zip(values, values.dropFirst()) {
            XCTAssertGreaterThanOrEqual(Int(later) + 1, Int(earlier), "\(values)")
        }
        XCTAssertGreaterThanOrEqual(values.last ?? 0, 14, "\(values)")

        let input = voice.input
        XCTAssertEqual(input.kind, .voice)
        XCTAssertEqual(input.mime, "audio/mp4")
        XCTAssertEqual(input.path, voice.url.path)
        XCTAssertEqual(input.width, 0)
        XCTAssertEqual(input.height, 0)
        XCTAssertEqual(input.durationMs, voice.durationMs)
        XCTAssertEqual(input.waveform, voice.waveform)
        XCTAssertNil(input.blurhash)
        XCTAssertNil(input.fileName)
        XCTAssertEqual(input.originalBytes, voice.bytes)
        XCTAssertEqual(input.stripped, 0)
    }

    /// F11: nothing that names a place, a time or a device, and the one
    /// audio track.
    func testNoMetadata() async throws {
        let source = try VoiceFixture.write(seconds: 2, to: dir)
        let voice = try await VoicePreparer.prepare(source, into: out)
        let asset = AVURLAsset(url: voice.url)

        var items = try await asset.load(.metadata)
        for format in try await asset.load(.availableMetadataFormats) {
            items += try await asset.loadMetadata(for: format)
        }
        let tracks = try await asset.load(.tracks)
        for track in tracks { items += try await track.load(.metadata) }

        let identifying: Set<AVMetadataIdentifier> = [
            .commonIdentifierLocation, .commonIdentifierCreationDate, .commonIdentifierMake,
            .commonIdentifierModel, .commonIdentifierSoftware,
            .quickTimeMetadataLocationISO6709, .quickTimeMetadataLocationName, .quickTimeMetadataLocationBody,
            .quickTimeMetadataLocationNote, .quickTimeMetadataLocationDate, .quickTimeMetadataCreationDate,
            .quickTimeMetadataMake, .quickTimeMetadataModel, .quickTimeMetadataSoftware,
            .quickTimeUserDataLocationISO6709, .quickTimeUserDataCreationDate, .quickTimeUserDataMake,
            .quickTimeUserDataModel, .quickTimeUserDataSoftware,
            .iTunesMetadataReleaseDate, .iTunesMetadataEncodingTool, .iTunesMetadataEncodedBy,
            .isoUserDataDate, .identifier3GPUserDataLocation,
        ]
        let found = items.compactMap(\.identifier).filter { identifying.contains($0) }
        XCTAssertEqual(found, [])
        let commonKeys: Set<AVMetadataKey> = [.commonKeyLocation, .commonKeyCreationDate, .commonKeyMake,
                                              .commonKeyModel, .commonKeySoftware]
        XCTAssertEqual(items.compactMap(\.commonKey).filter { commonKeys.contains($0) }, [])
        // Nothing else either, but the encoder's gapless playback info
        // (priming and padding frames): the fixture writes no item of its own.
        // An item without an identifier counts too (T3).
        let gapless = AVMetadataIdentifier(rawValue: "itlk/com.apple.iTunes.iTunSMPB")
        let others = items.filter { $0.identifier != gapless }
        XCTAssertEqual(others.map { $0.identifier?.rawValue ?? "<no identifier>" }, [])

        XCTAssertEqual(tracks.count, 1)
        XCTAssertEqual(tracks.first?.mediaType, .audio)
    }

    func testRefusals() async throws {
        let short = try VoiceFixture.write(seconds: 0.3, to: dir)
        do {
            _ = try await VoicePreparer.prepare(short, into: out)
            XCTFail("a 0.3 s voice is sent")
        } catch {
            XCTAssertEqual(error as? VoicePreparationError, .empty)
        }
        XCTAssertEqual(try outContents(), [])

        let image = try jpeg()
        do {
            _ = try await VoicePreparer.prepare(image, into: out)
            XCTFail("a JPEG is a voice")
        } catch {
            XCTAssertEqual(error as? VoicePreparationError, .unreadable)
        }
        XCTAssertEqual(try outContents(), [])

        do {
            _ = try await VoicePreparer.prepare(dir.appending(path: "missing.m4a"), into: out)
            XCTFail("a missing file is a voice")
        } catch {
            XCTAssertEqual(error as? VoicePreparationError, .unreadable)
        }
        XCTAssertEqual(try outContents(), [])
    }

    /// Final review I2: the recorder's clock (creation and modification
    /// times in `mvhd`, `tkhd`, `mdhd`) is zeroed; the size stays.
    func testHeaderTimesZeroed() async throws {
        let source = try VoiceFixture.write(seconds: 2, to: dir)
        let before = try MovieTimes.read(source)
        XCTAssertEqual(before.count, 6, "mvhd, tkhd and mdhd, two times each")
        XCTAssertTrue(before.contains { $0 != 0 }, "the writer sets its clock: \(before)")
        let voice = try await VoicePreparer.prepare(source, into: out)
        XCTAssertEqual(try MovieTimes.read(voice.url), [0, 0, 0, 0, 0, 0])
        let sizes = try [source, voice.url].map {
            try FileManager.default.attributesOfItem(atPath: $0.path)[.size] as? NSNumber
        }
        XCTAssertEqual(sizes[0], sizes[1])
        XCTAssertEqual(try MovieTimes.read(source), before, "the recording itself is left as it is")
    }

    /// A version-1 (64-bit) movie is zeroed too, in place.
    func testHeaderTimesVersionOne() throws {
        let url = dir.appending(path: "v1.mp4")
        try Self.movie(version: 1).write(to: url)
        XCTAssertEqual(try MovieTimes.read(url), [1, 2, 3, 4, 5, 6])
        try MovieTimes.zero(url)
        XCTAssertEqual(try MovieTimes.read(url), [0, 0, 0, 0, 0, 0])
        XCTAssertEqual(try Data(contentsOf: url).count, Self.movie(version: 1).count)
    }

    /// A truncated or malformed file is refused, never sent with its times,
    /// and nothing is left behind.
    func testMalformedHeadersRefused() async throws {
        let source = try VoiceFixture.write(seconds: 2, to: dir)
        let whole = try Data(contentsOf: source)
        // Cut inside its `moov`.
        let movie = try XCTUnwrap(whole.firstRange(of: Data("moov".utf8))).lowerBound
        var cases: [Data] = [
            whole.prefix(movie + 64),
            Self.movie(version: 2),
            Self.movie(version: 0).prefix(Self.movie(version: 0).count - 3),
        ]
        // A box that says it runs past its parent.
        var overrun = Self.movie(version: 0)
        overrun[overrun.count - 28 - 3] = 0xFF
        cases.append(overrun)
        for (index, data) in cases.enumerated() {
            let url = dir.appending(path: "bad-\(index).m4a")
            try data.write(to: url)
            XCTAssertThrowsError(try MovieTimes.zero(url), "case \(index)")
            do {
                _ = try await VoicePreparer.prepare(url, into: out)
                XCTFail("case \(index) is prepared")
            } catch {
                XCTAssertEqual(error as? VoicePreparationError, .unreadable, "case \(index)")
            }
            XCTAssertEqual(try outContents(), [], "case \(index)")
        }
    }

    /// `ftyp`, then `moov` › `mvhd`, `trak` › (`tkhd`, `mdia` › `mdhd`),
    /// whose times are 1…6.
    private static func movie(version: UInt8) -> Data {
        func box(_ type: String, _ body: Data) -> Data {
            var data = Data()
            withUnsafeBytes(of: UInt32(8 + body.count).bigEndian) { data.append(contentsOf: $0) }
            data.append(contentsOf: Array(type.utf8))
            data.append(body)
            return data
        }
        func header(_ times: (UInt64, UInt64), tail: Int) -> Data {
            var data = Data([version, 0, 0, 0])
            if version == 1 {
                withUnsafeBytes(of: times.0.bigEndian) { data.append(contentsOf: $0) }
                withUnsafeBytes(of: times.1.bigEndian) { data.append(contentsOf: $0) }
            } else {
                withUnsafeBytes(of: UInt32(times.0).bigEndian) { data.append(contentsOf: $0) }
                withUnsafeBytes(of: UInt32(times.1).bigEndian) { data.append(contentsOf: $0) }
            }
            data.append(Data(count: tail))
            return data
        }
        let mdia = box("mdia", box("mdhd", header((5, 6), tail: 12)))
        let trak = box("trak", box("tkhd", header((3, 4), tail: 60)) + mdia)
        let moov = box("moov", box("mvhd", header((1, 2), tail: 80)) + trak)
        return box("ftyp", Data("M4A \0\0\0\0".utf8)) + moov
    }

    /// A small JPEG in `dir`.
    private func jpeg() throws -> URL {
        let url = dir.appending(path: "photo.jpg")
        let context = try XCTUnwrap(CGContext(
            data: nil, width: 64, height: 48, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue))
        context.setFillColor(red: 0, green: 0, blue: 1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 64, height: 48))
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(
            url as CFURL, UTType.jpeg.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, try XCTUnwrap(context.makeImage()), nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return url
    }

    func testSilentFile() async throws {
        let source = try VoiceFixture.write(seconds: 2, silent: true, to: dir)
        let voice = try await VoicePreparer.prepare(source, into: out)
        XCTAssertEqual(VoiceWaveform.unpack(voice.waveform), [UInt8](repeating: 0, count: 64))
        let computed = try await VoiceWaveform.compute(source)
        XCTAssertEqual(computed, [UInt8](repeating: 0, count: 64))
    }
}
