import AVFoundation
import Observation
import OSLog

/// The one owner of the audio session (plan Decisions "one audio owner"):
/// a clip, a video, a voice or a recording takes it, one at a time, in the
/// whole app. Taking it pre-empts the holder, whose `onPreempted` runs (a
/// clip mutes, a voice pauses). An automatic clip never pre-empts a video,
/// a voice or a recording; a clip replaces a clip. Letting go deactivates
/// the session, so music it interrupted resumes. One instance, made by the
/// app.
@MainActor @Observable
final class AudioFocus {
    enum Role: Equatable {
        /// `ambient`: sound on its own, which the silent switch mutes and
        /// which mixes with other audio; otherwise after a tap.
        case clip(ambient: Bool)
        case video, voice, recording

        var isClip: Bool {
            if case .clip = self { return true }
            return false
        }
    }

    /// Proof of a role taken; letting go needs it.
    struct Token: Hashable {
        let id: UUID
    }

    /// The role that has the session; nil when none.
    private(set) var holder: Role?
    @ObservationIgnored private var token: Token?
    @ObservationIgnored private var onPreempted: (@MainActor () -> Void)?
    /// Applies a role to the session, or lets it go (nil). Tests record it
    /// instead.
    @ObservationIgnored private let apply: (Role?) -> Void

    init(apply: @escaping (Role?) -> Void = AudioFocus.systemApply) {
        self.apply = apply
    }

    /// Takes the session for `role`, pre-empting the holder. Nil only for an
    /// automatic clip while a video, a voice or a recording holds.
    func take(_ role: Role, onPreempted: @escaping @MainActor () -> Void) -> Token? {
        if role == .clip(ambient: true), let holder, !holder.isClip { return nil }
        let preempted = self.onPreempted
        let granted = Token(id: UUID())
        holder = role
        token = granted
        self.onPreempted = onPreempted
        apply(role)
        // After the hand-over: a holder letting go from its callback holds
        // a stale token, which changes nothing.
        preempted?()
        return granted
    }

    /// Lets the session go; nothing when `token` is no longer the holder's.
    func release(_ token: Token) {
        guard token == self.token else { return }
        holder = nil
        self.token = nil
        onPreempted = nil
        apply(nil)
    }

    /// Returns once the session has the holder's role: the changes are
    /// applied later, in order, on one queue (pre-flight F5). The recorder
    /// and the player wait for it before recording or playing.
    func activated() async {
        await withCheckedContinuation { (applied: CheckedContinuation<Void, Never>) in
            AudioFocus.queue.async { applied.resume() }
        }
    }

    /// The session for `role`, or the quiet default (nil). Off the main
    /// thread: `setActive` blocks for a moment (longest when it
    /// deactivates), and a speaker icon must change at the tap. One serial
    /// queue keeps the changes in the order they were asked.
    nonisolated static func systemApply(_ role: Role?) {
        queue.async {
            let session = AVAudioSession.sharedInstance()
            do {
                if let role {
                    let (category, mode, options) = configuration(role)
                    try session.setCategory(category, mode: mode, options: options)
                    // Or the haptics of locking and cancelling a recording
                    // are never felt (pre-flight F9). Never set back to
                    // false: the flag matters only while recording, and the
                    // other roles' categories do not record (T2).
                    if role == .recording { try session.setAllowHapticsAndSystemSoundsDuringRecording(true) }
                    try session.setActive(true)
                } else {
                    try session.setCategory(.ambient, mode: .default)
                    try session.setActive(false, options: .notifyOthersOnDeactivation)
                }
            } catch {
                // The code only: an audio session error names nothing.
                log.error("audio session not \(role == nil ? "let go" : "taken", privacy: .public): \((error as NSError).code, privacy: .public)")
            }
        }
    }

    /// The category, mode and options of each role.
    nonisolated static func configuration(
        _ role: Role
    ) -> (AVAudioSession.Category, AVAudioSession.Mode, AVAudioSession.CategoryOptions) {
        switch role {
        case .clip(ambient: true): (.ambient, .default, [])
        case .clip(ambient: false): (.playback, .default, [])
        case .video: (.playback, .moviePlayback, [])
        case .voice: (.playback, .spokenAudio, [])
        // Hands-free on the loudspeaker, or a Bluetooth headset's
        // microphone (pre-flight F8).
        case .recording: (.playAndRecord, .default, [.defaultToSpeaker, .allowBluetoothHFP])
        }
    }

    /// Internal, not private: a test's `apply` enqueues on it to stand for
    /// a session change that takes a moment (pre-flight F5).
    nonisolated static let queue = DispatchQueue(label: "barking.audio.session", qos: .userInitiated)
    nonisolated private static let log = Logger(subsystem: "barking", category: "audio-focus")
}
