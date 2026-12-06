import AVFoundation
import Observation

/// Which clip has sound (spec §7.1): one at a time, in the whole app. A
/// clip makes sound only after a tap on its speaker button, or on its own
/// with "clip sound" and auto-play on. Starting one mutes the previous;
/// the sound stops when its bubble leaves the screen. One instance, passed
/// down the environment.
@MainActor @Observable
final class ClipAudio {
    /// The clip of the message sheet: it takes the sound from the
    /// conversation's while it plays with sound.
    static let sheetID: Int64 = -1

    /// The clip playing with sound; nil when all are muted.
    private(set) var sounding: Int64?

    /// Sets the audio session for a category, or lets it go (nil). Tests
    /// record it instead.
    @ObservationIgnored var session: (AVAudioSession.Category?) -> Void = { category in
        // Off the main thread: setActive blocks for a moment (longest when
        // it deactivates), and the speaker icon must change at the tap.
        // One serial queue keeps the changes in the order of the taps.
        ClipAudio.sessionQueue.async { ClipAudio.applySession(category) }
    }

    nonisolated private static let sessionQueue = DispatchQueue(label: "barking.clip.session", qos: .userInitiated)

    /// `explicit`: a tap on the speaker button. Automatic sound uses
    /// `.ambient` (the silent switch mutes it, other audio keeps playing);
    /// a tap uses `.playback`.
    func turnOn(_ id: Int64, explicit: Bool) {
        sounding = id
        session(explicit ? .playback : .ambient)
    }

    /// Mutes `id`; nothing when another clip has the sound.
    func turnOff(_ id: Int64) {
        guard sounding == id else { return }
        sounding = nil
        session(nil)
    }

    /// The bubble of `id` left the screen.
    func disappeared(_ id: Int64) { turnOff(id) }

    nonisolated private static func applySession(_ category: AVAudioSession.Category?) {
        let session = AVAudioSession.sharedInstance()
        if let category {
            try? session.setCategory(category, mode: .default)
            try? session.setActive(true)
        } else {
            // Back to the quiet default; music a tap interrupted resumes.
            try? session.setCategory(.ambient, mode: .default)
            try? session.setActive(false, options: .notifyOthersOnDeactivation)
        }
    }
}
