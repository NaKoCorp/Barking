import AVFoundation

/// The format of a voice message (spec partie E, plan Decisions "recording
/// format"): AAC-LC, mono, 24 kHz, 32 kbit/s constant, in an `.m4a`, about
/// 240 000 bytes a minute, 30 minutes at most.
public enum VoiceFormat {
    public static let sampleRate: Double = 24_000
    public static let bitRate = 32_000
    public static let channels = 1
    public static let mime = "audio/mp4"
    public static let fileExtension = "m4a"
    /// `MAX_VOICE_MS`, the core's limit.
    public static let maxDurationMs: UInt32 = 1_800_000

    /// What `AVAudioRecorder` (and the test tone's `AVAudioFile`) writes
    /// with. Computed: a `[String: Any]` is no shared global under Swift 6.
    /// Integers throughout, as the settings keys expect (F10).
    public static var recorderSettings: [String: Any] {
        [
            AVFormatIDKey: Int(kAudioFormatMPEG4AAC),
            AVSampleRateKey: sampleRate,
            AVNumberOfChannelsKey: channels,
            AVEncoderBitRateKey: bitRate,
            AVEncoderBitRateStrategyKey: AVAudioBitRateStrategy_Constant,
            AVEncoderAudioQualityKey: AVAudioQuality.high.rawValue,
        ]
    }
}

/// A voice message's waveform (plan Decisions "waveform"): 64 values of
/// 0…15, packed two to a byte, high nibble first, in 32 bytes.
public enum VoiceWaveform {
    public static let count = 64
    /// The packed length the reference carries.
    static let bytes = count / 2
    /// An RMS below this (about −80 dBFS) is silence: what an encoder
    /// leaves of digital silence never reads as a full bar.
    static let silence: Float = 1e-4

    /// Value `i` in byte `i / 2`, high nibble for an even `i`.
    public static func pack(_ values: [UInt8]) -> Data {
        precondition(values.count == count && values.allSatisfy { $0 <= 15 }, "64 values of 0...15")
        var packed = Data(count: bytes)
        for (index, value) in values.enumerated() {
            packed[index / 2] |= index.isMultiple(of: 2) ? value << 4 : value
        }
        return packed
    }

    /// The 64 values of `data`; 64 zeros (flat bars) when it is missing or
    /// not exactly 32 bytes, as a modified client may send.
    public static func unpack(_ data: Data?) -> [UInt8] {
        guard let data, data.count == bytes else { return [UInt8](repeating: 0, count: count) }
        var values: [UInt8] = []
        values.reserveCapacity(count)
        for byte in data {
            values.append(byte >> 4)
            values.append(byte & 0x0F)
        }
        return values
    }

    /// Each RMS as `round(15 × rms / peak)`; all zeros when the loudest is
    /// silence. One value per RMS given.
    public static func levels(rms: [Float]) -> [UInt8] {
        let peak = rms.lazy.filter(\.isFinite).max() ?? 0
        guard peak > silence else { return [UInt8](repeating: 0, count: rms.count) }
        return rms.map { value in
            guard value.isFinite, value > 0 else { return 0 }
            return UInt8(min(15, (15 * value / peak).rounded()))
        }
    }

    /// The live meter: [−50, 0] dB mapped onto 0…15, clamped; a level
    /// that is not a number is 0.
    public static func meter(db: Float) -> UInt8 {
        guard !db.isNaN else { return 0 }
        let clamped = min(0, max(-50, db))
        return UInt8(((clamped + 50) * 15 / 50).rounded())
    }

    /// The waveform of the audio file at `url`: its PCM read in 64 equal
    /// time buckets, each giving its RMS, then `levels`. Throws when the
    /// file cannot be read as audio.
    public static func compute(_ url: URL) async throws -> [UInt8] {
        let file = try AVAudioFile(forReading: url)
        let format = file.processingFormat
        let total = file.length
        guard total > 0, format.channelCount > 0 else { return [UInt8](repeating: 0, count: count) }
        let chunk: AVAudioFrameCount = 8192
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: chunk) else {
            throw VoicePreparationError.unreadable
        }
        var squares = [Double](repeating: 0, count: count)
        var frames = [Int64](repeating: 0, count: count)
        var position: Int64 = 0
        while position < total {
            try Task.checkCancellation()
            try file.read(into: buffer, frameCount: chunk)
            let read = Int(buffer.frameLength)
            guard read > 0, let channels = buffer.floatChannelData else { break }
            for frame in 0..<read {
                var square: Double = 0
                for channel in 0..<Int(format.channelCount) {
                    let sample = Double(channels[channel][frame])
                    square += sample * sample
                }
                // Each frame's bucket by its place in the whole file.
                let bucket = min(count - 1, Int((position + Int64(frame)) * Int64(count) / total))
                squares[bucket] += square / Double(format.channelCount)
                frames[bucket] += 1
            }
            position += Int64(read)
        }
        let rms = zip(squares, frames).map { sum, frameCount in
            frameCount > 0 ? Float((sum / Double(frameCount)).squareRoot()) : 0
        }
        return levels(rms: rms)
    }
}

/// A voice ready to send: its file in the preparation directory and what
/// its reference says about it.
public struct PreparedVoice: Sendable, Equatable {
    /// `<dir>/<UUID>.m4a`.
    public let url: URL
    /// The file's, clamped to `VoiceFormat.maxDurationMs`.
    public let durationMs: UInt32
    /// 32 bytes (`VoiceWaveform.pack`).
    public let waveform: Data
    /// The file's size.
    public let bytes: UInt64

    /// What `sendAttachments` takes. Nothing stripped: the recording
    /// carries no identifying item (plan Decisions "metadata").
    public var input: AttachmentInput {
        AttachmentInput(path: url.path, kind: .voice, mime: VoiceFormat.mime, width: 0, height: 0,
                        durationMs: durationMs, waveform: waveform, fileName: nil, blurhash: nil,
                        originalBytes: bytes, stripped: 0)
    }
}

public enum VoicePreparationError: Error, Equatable {
    /// Not audio (no audio track, no duration, damaged, missing).
    case unreadable
    /// Under half a second: nothing is sent.
    case empty
}

/// Voice preparation (plan Decisions "recording format", "metadata",
/// "waveform"): the recording is already in the sent format, so it is
/// cloned as is, never re-muxed, and measured. Nonisolated, so the UI-test
/// seed can wait on it from the main thread (F24).
public enum VoicePreparer {
    /// A recording shorter than this is dropped.
    public static let minimumMs: UInt32 = 500

    /// Clones (or copies) `recording` to `<dir>/<UUID>.m4a`, readable until
    /// the first unlock after a restart, zeroes the times in its headers
    /// (`MovieTimes`), then reads its duration (clamped to
    /// `VoiceFormat.maxDurationMs`) and its waveform. The recording itself
    /// stays. Throws `.empty` under 500 ms and `.unreadable` for anything
    /// that is not audio; nothing is left in `dir` on any throw.
    public static func prepare(_ recording: URL, into dir: URL) async throws -> PreparedVoice {
        let url = dir.appending(path: "\(UUID().uuidString).\(VoiceFormat.fileExtension)")
        var kept = false
        defer { if !kept { try? FileManager.default.removeItem(at: url) } }
        do {
            // On APFS, `copyItem` clones: no byte is copied.
            try FileManager.default.copyItem(at: recording, to: url)
            try FileManager.default.setAttributes(
                [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: url.path)
        } catch {
            throw VoicePreparationError.unreadable
        }
        // The recording's clock goes (final review I2): its headers carry
        // when it was made, to the second. A file whose headers cannot be
        // walked is refused rather than sent with them.
        do {
            try MovieTimes.zero(url)
        } catch {
            throw VoicePreparationError.unreadable
        }
        let voice: PreparedVoice
        do {
            voice = try await measure(url)
        } catch let error as VoicePreparationError {
            throw error
        } catch let error as CancellationError {
            throw error
        } catch {
            throw VoicePreparationError.unreadable
        }
        kept = true
        return voice
    }

    private static func measure(_ url: URL) async throws -> PreparedVoice {
        let asset = AVURLAsset(url: url)
        guard try await !asset.loadTracks(withMediaType: .audio).isEmpty else {
            throw VoicePreparationError.unreadable
        }
        let duration = try await asset.load(.duration)
        guard duration.isNumeric, duration.seconds.isFinite, duration.seconds >= 0 else {
            throw VoicePreparationError.unreadable
        }
        // Compared before rounding: 499.6 ms is under the minimum (T3).
        let exact = duration.seconds * 1000
        guard exact >= Double(minimumMs) else { throw VoicePreparationError.empty }
        // A file longer than 30 min comes only from outside the recorder,
        // which stops at the cap. Its duration is clamped for the core,
        // while the waveform spans the whole file: the bars then run a
        // little ahead of the clock, which is harmless (T3).
        let durationMs = UInt32(min(exact.rounded(), Double(VoiceFormat.maxDurationMs)))
        let waveform = VoiceWaveform.pack(try await VoiceWaveform.compute(url))
        let size = try FileManager.default.attributesOfItem(atPath: url.path)[.size] as? NSNumber
        guard let bytes = size?.uint64Value else { throw VoicePreparationError.unreadable }
        return PreparedVoice(url: url, durationMs: durationMs, waveform: waveform, bytes: bytes)
    }
}
