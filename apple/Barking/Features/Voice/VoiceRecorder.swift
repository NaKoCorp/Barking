import AVFoundation
import BarkingKit
import OSLog
import UIKit

/// Whether the app may use the microphone.
enum MicAccess: Equatable {
    case allowed, ask, denied

    static func of(_ permission: AVAudioApplication.recordPermission) -> MicAccess {
        switch permission {
        case .granted: .allowed
        case .undetermined: .ask
        case .denied: .denied
        @unknown default: .denied
        }
    }

    static func current() -> MicAccess {
        of(AVAudioApplication.shared.recordPermission)
    }

    /// Asks once (the system shows its prompt only while undetermined);
    /// true when granted.
    static func request() async -> Bool {
        await AVAudioApplication.requestRecordPermission()
    }
}

/// What records a voice message: the microphone, or a fake one in tests.
@MainActor
protocol VoiceRecorderEngine: AnyObject {
    /// Records into `url` once the session is set for recording (pre-flight
    /// F5). Throws when recording cannot start, or when `stop` came first.
    func start(to url: URL) async throws
    /// Ends the recording: the finished file, nil when nothing was written.
    func stop() -> URL?
    /// How long it has recorded.
    var elapsedMs: UInt32 { get }
    /// The live meter, 0…15.
    func level() -> UInt8
    /// The 30-minute cap was reached and the recording ended by itself.
    var onFinished: (@MainActor () -> Void)? { get set }
}

enum VoiceRecorderError: Error {
    /// `stop`, or another role taking the session, came while the session
    /// was being set: nothing recorded.
    case stopped
    /// The recorder would not prepare or record.
    case refused
}

/// The microphone, through `AVAudioRecorder`, in the voice format, 30
/// minutes at most. Holds `.recording` from `start` to `stop`.
@MainActor
final class AudioRecorderEngine: NSObject, VoiceRecorderEngine {
    typealias MakeRecorder = @MainActor (_ url: URL, _ settings: [String: Any]) throws -> AVAudioRecorder

    var onFinished: (@MainActor () -> Void)?

    private let focus: AudioFocus
    private let onPreempted: @MainActor () -> Void
    private let makeRecorder: MakeRecorder
    private var token: AudioFocus.Token?
    private var recorder: AVAudioRecorder?
    private var url: URL?
    /// Changes at each `start` and `stop`: a start that finds it changed
    /// after waiting for the session was stopped meanwhile.
    private var generation = 0
    /// Set when the recorder ended by itself; a `didFinish` after our own
    /// `stop` finds the recorder gone.
    private var finishedMs: UInt32?
    private var stoppedMs: UInt32 = 0

    /// What the recorder is made with: the voice format (F10).
    var settings: [String: Any] { VoiceFormat.recorderSettings }

    /// `onPreempted`: another role took the session (a call, a voice
    /// played); the caller stops into review.
    init(focus: AudioFocus, onPreempted: @escaping @MainActor () -> Void,
         makeRecorder: @escaping MakeRecorder = { try AVAudioRecorder(url: $0, settings: $1) }) {
        self.focus = focus
        self.onPreempted = onPreempted
        self.makeRecorder = makeRecorder
    }

    /// The safety net when the model went without `stop`: the recorder
    /// ends (its file stays for the draft store's own sweep) and the
    /// session goes back.
    isolated deinit {
        if let recorder {
            recorder.delegate = nil
            if recorder.isRecording { recorder.stop() }
        }
        if let token { focus.release(token) }
    }

    func start(to url: URL) async throws {
        generation += 1
        let current = generation
        // Nothing of the previous recording shows while this one waits.
        stoppedMs = 0
        finishedMs = nil
        token = focus.take(.recording) { [weak self] in self?.preempted() }
        // `.ambient` has no input: record only once `.recording` is applied.
        await focus.activated()
        // Stopped meanwhile: `stop` let the session go, and a later start
        // may hold it now.
        guard current == generation else { throw VoiceRecorderError.stopped }
        // Taken by another role meanwhile: nothing to let go.
        guard token != nil else { throw VoiceRecorderError.stopped }
        do {
            let made = try makeRecorder(url, settings)
            made.delegate = self
            made.isMeteringEnabled = true
            guard made.prepareToRecord(),
                  made.record(forDuration: TimeInterval(VoiceFormat.maxDurationMs) / 1000)
            else { throw VoiceRecorderError.refused }
            recorder = made
            self.url = url
            finishedMs = nil
            stoppedMs = 0
        } catch {
            // The code only: no path.
            Self.log.error("recording not started: \((error as NSError).code, privacy: .public)")
            // `prepareToRecord` may have made the file: none is left.
            try? FileManager.default.removeItem(at: url)
            letGo()
            throw error
        }
    }

    func stop() -> URL? {
        generation += 1
        let written = url
        if let recorder {
            stoppedMs = finishedMs ?? Self.ms(recorder.currentTime)
            if recorder.isRecording { recorder.stop() }
            recorder.delegate = nil
        }
        recorder = nil
        url = nil
        letGo()
        guard let written else { return nil }
        let size = try? FileManager.default.attributesOfItem(atPath: written.path)[.size] as? NSNumber
        guard let size, size.int64Value > 0 else {
            // Nothing recorded: an empty file is not left behind (T5).
            try? FileManager.default.removeItem(at: written)
            return nil
        }
        return written
    }

    var elapsedMs: UInt32 {
        guard let recorder else { return stoppedMs }
        return finishedMs ?? Self.ms(recorder.currentTime)
    }

    func level() -> UInt8 {
        guard let recorder, recorder.isRecording else { return 0 }
        recorder.updateMeters()
        return VoiceWaveform.meter(db: recorder.averagePower(forChannel: 0))
    }

    private func preempted() {
        token = nil
        onPreempted()
    }

    private func letGo() {
        if let token { focus.release(token) }
        token = nil
    }

    /// After the hop: only the current recorder, not stopped by us.
    /// The cap only when it ended successfully (`record(forDuration:)`
    /// reached 30:00); an encoding error keeps what the recorder still says.
    /// A `didFinish` from a recorder still recording is not its end (T5);
    /// an encoding error always is.
    private func finished(_ id: ObjectIdentifier, successfully: Bool, error: Bool = false) {
        guard let recorder, ObjectIdentifier(recorder) == id, finishedMs == nil,
              error || !recorder.isRecording
        else { return }
        finishedMs = successfully ? VoiceFormat.maxDurationMs : Self.ms(recorder.currentTime)
        onFinished?()
    }

    private static func ms(_ seconds: TimeInterval) -> UInt32 {
        UInt32(min(max(0, seconds * 1000).rounded(), Double(VoiceFormat.maxDurationMs)))
    }

    private static let log = Logger(subsystem: "barking", category: "voice-recorder")
}

extension AudioRecorderEngine: AVAudioRecorderDelegate {
    // The delegate may be called off the main thread (F7b): only the
    // recorder's identity crosses the hop.
    nonisolated func audioRecorderDidFinishRecording(_ recorder: AVAudioRecorder, successfully flag: Bool) {
        let id = ObjectIdentifier(recorder)
        Task { @MainActor in self.finished(id, successfully: flag) }
    }

    nonisolated func audioRecorderEncodeErrorDidOccur(_ recorder: AVAudioRecorder, error: (any Error)?) {
        let id = ObjectIdentifier(recorder)
        Task { @MainActor in self.finished(id, successfully: false, error: true) }
    }
}

#if BARKING_DEV
/// A microphone for tests and `-BarkingUITestFakeMic`: the time from an
/// injected clock, a meter cycling 0…15, and at `stop` a `SampleVoice` of
/// the elapsed length written to the URL.
@MainActor
final class FakeMicEngine: VoiceRecorderEngine {
    var onFinished: (@MainActor () -> Void)?

    private let now: @MainActor () -> Date
    private var startedAt: Date?
    private var url: URL?
    private var stoppedMs: UInt32 = 0
    private var meter: UInt8 = 0

    init(now: @escaping @MainActor () -> Date = { Date() }) {
        self.now = now
    }

    func start(to url: URL) async throws {
        self.url = url
        startedAt = now()
        stoppedMs = 0
    }

    func stop() -> URL? {
        let elapsed = elapsedMs
        let written = url
        startedAt = nil
        url = nil
        stoppedMs = elapsed
        guard let written, elapsed > 0 else { return nil }
        do {
            try SampleVoice.write(seconds: Double(elapsed) / 1000, to: written)
        } catch {
            return nil
        }
        return written
    }

    var elapsedMs: UInt32 {
        guard let startedAt else { return stoppedMs }
        let seconds = now().timeIntervalSince(startedAt)
        return UInt32(min(max(0, seconds * 1000).rounded(), Double(VoiceFormat.maxDurationMs)))
    }

    func level() -> UInt8 {
        defer { meter = (meter + 1) % 16 }
        return meter
    }
}
#endif

/// What stops a recording into review: an interruption beginning (a call,
/// Siri, an alarm), the app going to the background, the media services
/// resetting. Observers use `queue: .main`, parse the notification here,
/// then `MainActor.assumeIsolated` (F7d).
enum RecordingStop {
    static let notifications: [Notification.Name] = [
        AVAudioSession.interruptionNotification,
        UIApplication.didEnterBackgroundNotification,
        AVAudioSession.mediaServicesWereResetNotification,
    ]

    /// True for an interruption that begins (or carries no type), false for
    /// one that ends; true for the other names.
    static func stops(_ note: Notification) -> Bool {
        guard note.name == AVAudioSession.interruptionNotification else { return true }
        guard let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt,
              let type = AVAudioSession.InterruptionType(rawValue: raw)
        else { return true }
        return type == .began
    }
}
