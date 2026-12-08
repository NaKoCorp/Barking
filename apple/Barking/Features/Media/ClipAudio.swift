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

    /// The app's one audio owner; `token` is the clip's turn with it.
    @ObservationIgnored private let focus: AudioFocus
    @ObservationIgnored private var token: AudioFocus.Token?

    init(focus: AudioFocus) {
        self.focus = focus
    }

    /// `explicit`: a tap on the speaker button. Automatic sound uses
    /// `.ambient` (the silent switch mutes it, other audio keeps playing)
    /// and is refused while a video, a voice or a recording is heard; a tap
    /// uses `.playback` and takes the sound from them. Another clip's sound
    /// is replaced (pre-flight F6).
    func turnOn(_ id: Int64, explicit: Bool) {
        let granted = focus.take(.clip(ambient: !explicit)) { [weak self] in
            // Mutes this clip only, never one that has the sound since.
            guard let self, self.sounding == id else { return }
            self.sounding = nil
            self.token = nil
        }
        guard let granted else { return }
        token = granted
        sounding = id
    }

    /// Mutes `id`; nothing when another clip has the sound.
    func turnOff(_ id: Int64) {
        guard sounding == id else { return }
        sounding = nil
        if let token { focus.release(token) }
        token = nil
    }

    /// The bubble of `id` left the screen.
    func disappeared(_ id: Int64) { turnOff(id) }
}
