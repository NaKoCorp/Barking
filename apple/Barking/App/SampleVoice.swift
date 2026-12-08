#if BARKING_DEV
import AVFoundation
import BarkingKit

/// A generated voice for tests and the UI-test seed (plan Task 3): the one
/// tone writer of the app. A 440 Hz sine whose amplitude rises linearly
/// over the duration, so its waveform never falls, encoded in the recording
/// format (`VoiceFormat.recorderSettings`). It writes no metadata.
enum SampleVoice {
    enum WriteError: Error {
        /// The buffer could not be made.
        case setup
    }

    /// The loudest sample, at the end.
    private static let peak: Float = 0.8

    /// Writes `seconds` of tone (or of silence) to `url`, an `.m4a`.
    static func write(seconds: Double, to url: URL, silent: Bool = false) throws {
        let file = try AVAudioFile(forWriting: url, settings: VoiceFormat.recorderSettings)
        let format = file.processingFormat
        let rate = format.sampleRate
        let total = max(0, Int((seconds * rate).rounded()))
        let chunk = 4096
        guard let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(chunk)),
              let channels = buffer.floatChannelData
        else { throw WriteError.setup }
        var written = 0
        while written < total {
            let frames = min(chunk, total - written)
            for frame in 0..<frames {
                let index = written + frame
                let amplitude = silent ? 0 : peak * Float(index + 1) / Float(total)
                let value = amplitude * Float(sin(2 * .pi * 440 * Double(index) / rate))
                for channel in 0..<Int(format.channelCount) { channels[channel][frame] = value }
            }
            buffer.frameLength = AVAudioFrameCount(frames)
            try file.write(from: buffer)
            written += frames
        }
        // Flushed and finished before it is read back.
        file.close()
    }
}
#endif
