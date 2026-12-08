#if BARKING_DEV
import AVFoundation
import CoreVideo
import Foundation

/// A generated video for tests and the UI-test seed (plan Task 2, F14): the
/// one frame writer of the app. Its frames are one colour per second, noise
/// that no encoder can shrink, or a sliding block texture an encoder can
/// hold; a sine tone goes with them when asked.
/// It writes no metadata: `VideoFixture` (tests) adds some through `prepare`.
enum SampleVideo {
    struct Options {
        /// The stored size, before `transform`.
        var size = CGSize(width: 1280, height: 720)
        var seconds = 3.0
        var fps: Int32 = 30
        var transform = CGAffineTransform.identity
        /// A 440 Hz tone, AAC at 44.1 kHz.
        var audio = true
        /// 1 or 2.
        var channels = 2
        /// Random frames instead of one colour per second.
        var noise = false
        /// The noise's kind.
        var pattern = Pattern.pixels
        /// `moov` before `mdat` (`shouldOptimizeForNetworkUse`).
        var faststart = false
        /// `.mov` or `.mp4`.
        var fileType = AVFileType.mov
    }

    enum Pattern {
        /// One random value per byte: no encoder can shrink it.
        case pixels
        /// A fixed texture of 16 px blocks of random colours sliding 4 px
        /// a frame: busy, moving content an encoder can still hold at a
        /// phone's bit rates.
        case blocks
    }

    enum WriteError: Error {
        /// The writer refused an input or its settings.
        case setup
        /// The writer failed while writing.
        case failed
    }

    static let sampleRate = 44_100

    /// Writes the video to `url`. `prepare` runs once the video and audio
    /// inputs are added, before writing starts (metadata, more inputs); the
    /// closure it returns runs once the session has started at 0.
    static func write(_ options: Options, to url: URL,
                      prepare: (AVAssetWriter) throws -> (() throws -> Void)? = { _ in nil }) async throws {
        let width = Int(options.size.width), height = Int(options.size.height)
        let writer = try AVAssetWriter(outputURL: url, fileType: options.fileType)
        writer.shouldOptimizeForNetworkUse = options.faststart
        // Any throw or cancellation leaves no partial file behind.
        var completed = false
        defer {
            if !completed {
                if writer.status == .writing { writer.cancelWriting() }
                try? FileManager.default.removeItem(at: url)
            }
        }

        let video = AVAssetWriterInput(mediaType: .video, outputSettings: [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: width,
            AVVideoHeightKey: height,
        ])
        video.expectsMediaDataInRealTime = false
        video.transform = options.transform
        let pixels = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: video, sourcePixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: width,
            kCVPixelBufferHeightKey as String: height,
        ])
        guard writer.canAdd(video) else { throw WriteError.setup }
        writer.add(video)

        var audio: (input: AVAssetWriterInput, format: CMAudioFormatDescription)?
        if options.audio {
            let input = AVAssetWriterInput(mediaType: .audio, outputSettings: [
                AVFormatIDKey: kAudioFormatMPEG4AAC,
                AVSampleRateKey: sampleRate,
                AVNumberOfChannelsKey: options.channels,
                AVEncoderBitRateKey: 64_000 * options.channels,
            ])
            input.expectsMediaDataInRealTime = false
            guard writer.canAdd(input) else { throw WriteError.setup }
            writer.add(input)
            audio = (input, try pcmFormat(channels: options.channels))
        }

        let started = try prepare(writer)
        guard writer.startWriting() else { throw WriteError.setup }
        writer.startSession(atSourceTime: .zero)
        try started?()

        let frames = Int((options.seconds * Double(options.fps)).rounded())
        let samples = Int((options.seconds * Double(sampleRate)).rounded())
        let samplesPerBuffer = 1024
        var frame = 0, sample = 0
        while frame < frames || (audio != nil && sample < samples) {
            guard writer.status == .writing else { throw WriteError.failed }
            var appended = false
            if frame < frames, video.isReadyForMoreMediaData {
                guard let pool = pixels.pixelBufferPool else { throw WriteError.failed }
                let buffer = try pixelBuffer(pool: pool, frame: frame, fps: Int(options.fps),
                                             noise: options.noise ? options.pattern : nil)
                guard pixels.append(buffer, withPresentationTime: CMTime(value: CMTimeValue(frame),
                                                                         timescale: options.fps))
                else { throw WriteError.failed }
                frame += 1
                // Finished as soon as it is done: the writer would otherwise
                // wait on it to interleave the other input, and stall.
                if frame == frames { video.markAsFinished() }
                appended = true
            }
            if let audio, sample < samples, audio.input.isReadyForMoreMediaData {
                let count = min(samplesPerBuffer, samples - sample)
                let buffer = try tone(from: sample, count: count, channels: options.channels, format: audio.format)
                guard audio.input.append(buffer) else { throw WriteError.failed }
                sample += count
                if sample == samples { audio.input.markAsFinished() }
                appended = true
            }
            if !appended { try await Task.sleep(for: .milliseconds(2)) }
        }
        if frames == 0 { video.markAsFinished() }
        if let audio, samples == 0 { audio.input.markAsFinished() }
        writer.endSession(atSourceTime: CMTime(value: CMTimeValue(frames), timescale: options.fps))
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            writer.finishWriting { done.resume() }
        }
        guard writer.status == .completed else { throw WriteError.failed }
        completed = true
    }

    /// The colour of each second, BGRA, in turn.
    private static let colours: [UInt32] = [0xFF20_40C0, 0xFF30_A040, 0xFFC0_5020, 0xFF80_8080, 0xFF20_C0C0]

    /// A plain frame of second `second`'s colour at `size` (not noise): the
    /// picture a BlurHash of the video's poster is drawn from.
    static func colourImage(second: Int, size: CGSize) -> CGImage? {
        let bgra = colours[second % colours.count]
        let channel = { (shift: UInt32) in CGFloat((bgra >> shift) & 0xFF) / 255 }
        let width = Int(size.width), height = Int(size.height)
        guard width > 0, height > 0,
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: CGColorSpaceCreateDeviceRGB(),
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.setFillColor(red: channel(16), green: channel(8), blue: channel(0), alpha: 1)
        context.fill(CGRect(origin: .zero, size: size))
        return context.makeImage()
    }

    private static let block = 16

    private static func pixelBuffer(pool: CVPixelBufferPool, frame: Int, fps: Int,
                                    noise: Pattern?) throws -> CVPixelBuffer {
        var made: CVPixelBuffer?
        guard CVPixelBufferPoolCreatePixelBuffer(nil, pool, &made) == kCVReturnSuccess, let buffer = made
        else { throw WriteError.failed }
        CVPixelBufferLockBaseAddress(buffer, [])
        defer { CVPixelBufferUnlockBaseAddress(buffer, []) }
        guard let base = CVPixelBufferGetBaseAddress(buffer) else { throw WriteError.failed }
        let rowBytes = CVPixelBufferGetBytesPerRow(buffer)
        let height = CVPixelBufferGetHeight(buffer)
        let bytes = rowBytes * height
        switch noise {
        case .pixels:
            arc4random_buf(base, bytes)
        case .blocks:
            let width = CVPixelBufferGetWidth(buffer)
            // One row of blocks drawn, then copied down the block.
            let shift = frame * 4
            for top in stride(from: 0, to: height, by: block) {
                let first = (base + top * rowBytes).assumingMemoryBound(to: UInt32.self)
                var left = 0
                while left < width {
                    let column = (left + shift) / block
                    let span = min(block - (left + shift) % block, width - left)
                    var colour = blockColour(column: column, row: top / block)
                    memset_pattern4(first + left, &colour, span * 4)
                    left += span
                }
                for row in top + 1..<min(top + block, height) {
                    memcpy(base + row * rowBytes, first, width * 4)
                }
            }
        case nil:
            var pattern = colours[frame / fps % colours.count]
            memset_pattern4(base, &pattern, bytes)
        }
        return buffer
    }

    /// The texture's colour at a block: a fixed hash, opaque.
    private static func blockColour(column: Int, row: Int) -> UInt32 {
        var hash = UInt32(truncatingIfNeeded: column &* 73_856_093 ^ row &* 19_349_663)
        hash = (hash ^ hash >> 16) &* 0x45D9_F3B
        hash = (hash ^ hash >> 16) &* 0x45D9_F3B
        return hash ^ hash >> 16 | 0xFF00_0000
    }

    private static func pcmFormat(channels: Int) throws -> CMAudioFormatDescription {
        let frameBytes = UInt32(2 * channels)
        var description = AudioStreamBasicDescription(
            mSampleRate: Double(sampleRate), mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kLinearPCMFormatFlagIsSignedInteger | kLinearPCMFormatFlagIsPacked,
            mBytesPerPacket: frameBytes, mFramesPerPacket: 1, mBytesPerFrame: frameBytes,
            mChannelsPerFrame: UInt32(channels), mBitsPerChannel: 16, mReserved: 0)
        var format: CMAudioFormatDescription?
        guard CMAudioFormatDescriptionCreate(allocator: kCFAllocatorDefault, asbd: &description, layoutSize: 0,
                                             layout: nil, magicCookieSize: 0, magicCookie: nil,
                                             extensions: nil, formatDescriptionOut: &format) == noErr,
              let format
        else { throw WriteError.setup }
        return format
    }

    /// `count` frames of a 440 Hz tone, from frame `start`, as 16-bit PCM.
    private static func tone(from start: Int, count: Int, channels: Int,
                             format: CMAudioFormatDescription) throws -> CMSampleBuffer {
        var pcm = [Int16](repeating: 0, count: count * channels)
        for index in 0..<count {
            let value = Int16(sin(2 * .pi * 440 * Double(start + index) / Double(sampleRate)) * 8000)
            for channel in 0..<channels { pcm[index * channels + channel] = value }
        }
        let length = pcm.count * MemoryLayout<Int16>.size
        var made: CMBlockBuffer?
        guard CMBlockBufferCreateWithMemoryBlock(allocator: kCFAllocatorDefault, memoryBlock: nil,
                                                 blockLength: length, blockAllocator: kCFAllocatorDefault,
                                                 customBlockSource: nil, offsetToData: 0, dataLength: length,
                                                 flags: 0, blockBufferOut: &made) == noErr,
              let block = made
        else { throw WriteError.failed }
        let copied = pcm.withUnsafeBytes { bytes in
            CMBlockBufferReplaceDataBytes(with: bytes.baseAddress!, blockBuffer: block,
                                          offsetIntoDestination: 0, dataLength: length)
        }
        var buffer: CMSampleBuffer?
        guard copied == noErr,
              CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                  allocator: kCFAllocatorDefault, dataBuffer: block, formatDescription: format,
                  sampleCount: count, presentationTimeStamp: CMTime(value: CMTimeValue(start),
                                                                    timescale: CMTimeScale(sampleRate)),
                  packetDescriptions: nil, sampleBufferOut: &buffer) == noErr,
              let buffer
        else { throw WriteError.failed }
        return buffer
    }
}
#endif
