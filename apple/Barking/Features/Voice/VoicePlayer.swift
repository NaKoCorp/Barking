import AVFoundation
import BarkingKit
import Observation
import OSLog

/// A voice of a message: its message and its place in it.
struct VoiceKey: Hashable {
    let messageId: Int64
    let index: UInt8
}

/// What the player plays: a message's voice (`key`, `contact`), or a draft
/// (`key == nil`, never marked nor chained).
struct VoiceTrack: Equatable {
    let key: VoiceKey?
    let contact: String?
    let url: URL
    let durationMs: UInt32?
    /// Received from the contact: marked played at its first start, and
    /// followed by the next unplayed one when it ends.
    let incoming: Bool
}

/// What plays a file: `AVAudioPlayer`, or a fake one in tests.
@MainActor
protocol VoicePlaybackEngine: AnyObject {
    /// Opens `url` from its start; its duration in ms. Throws for a file
    /// that is not audio.
    func load(_ url: URL) throws -> UInt32
    func play(rate: Float)
    func pause()
    func seek(toMs: UInt32)
    /// Lets the file go; no `onEnded` follows.
    func stop()
    var positionMs: UInt32 { get }
    /// The file played to its end by itself.
    var onEnded: (@MainActor () -> Void)? { get set }
}

/// The lock screen's Now Playing (`NowPlaying`).
@MainActor
protocol NowPlayingUpdating: AnyObject {
    func show(durationMs: UInt32?, positionMs: UInt32, rate: Double, playing: Bool)
    func clear()
}

/// `AVAudioPlayer` with its speed enabled.
@MainActor
final class AudioPlayerEngine: NSObject, VoicePlaybackEngine {
    var onEnded: (@MainActor () -> Void)?

    private var player: AVAudioPlayer?
    /// Changes at each load, play, pause, seek and stop; `playedAt` is its
    /// value at the last `play`. An end that arrives once something else
    /// happened was not this playing's end (F7b).
    private var generation = 0
    private var playedAt = -1

    func load(_ url: URL) throws -> UInt32 {
        stop()
        let made = try AVAudioPlayer(contentsOf: url)
        made.enableRate = true
        made.delegate = self
        // No `prepareToPlay`: it would set the session up here, on the main
        // thread; `play` comes once `AudioFocus` has (pre-flight F5).
        player = made
        return Self.ms(made.duration)
    }

    func play(rate: Float) {
        guard let player else { return }
        generation += 1
        playedAt = generation
        player.rate = rate
        player.play()
    }

    func pause() {
        generation += 1
        player?.pause()
    }

    func seek(toMs ms: UInt32) {
        guard let player else { return }
        let playing = player.isPlaying
        generation += 1
        player.currentTime = TimeInterval(ms) / 1000
        // Still playing: an end after the seek is this playing's end.
        if playing { playedAt = generation }
    }

    func stop() {
        generation += 1
        player?.delegate = nil
        player?.stop()
        player = nil
    }

    var positionMs: UInt32 { Self.ms(player?.currentTime ?? 0) }

    /// After the hop: only the current player, ended while playing as we
    /// left it.
    fileprivate func finished(_ id: ObjectIdentifier) {
        guard let player, ObjectIdentifier(player) == id, playedAt == generation, !player.isPlaying else { return }
        generation += 1
        onEnded?()
    }

    private static func ms(_ seconds: TimeInterval) -> UInt32 {
        guard seconds.isFinite else { return 0 }
        return UInt32(min(max(0, seconds * 1000).rounded(), Double(UInt32.max)))
    }
}

extension AudioPlayerEngine: AVAudioPlayerDelegate {
    // May come off the main thread (F7b): only the player's identity
    // crosses the hop.
    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        let id = ObjectIdentifier(player)
        Task { @MainActor in self.finished(id) }
    }

    /// A file that stops decoding ends there.
    nonisolated func audioPlayerDecodeErrorDidOccur(_ player: AVAudioPlayer, error: (any Error)?) {
        let id = ObjectIdentifier(player)
        Task { @MainActor in self.finished(id) }
    }
}

/// What pauses a voice: an interruption beginning (a call, Siri, an alarm),
/// or the headphones going (a route change `.oldDeviceUnavailable`).
/// Nothing resumes it (Review Focus 3). Parsed on `.main` (F7d).
enum PlaybackPause {
    static let notifications: [Notification.Name] = [
        AVAudioSession.interruptionNotification,
        AVAudioSession.routeChangeNotification,
    ]

    static func pauses(_ note: Notification) -> Bool {
        switch note.name {
        case AVAudioSession.interruptionNotification:
            guard let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt else { return false }
            return AVAudioSession.InterruptionType(rawValue: raw) == .began
        case AVAudioSession.routeChangeNotification:
            guard let raw = note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt else { return false }
            return AVAudioSession.RouteChangeReason(rawValue: raw) == .oldDeviceUnavailable
        default:
            return false
        }
    }
}

/// Plays voice messages, one at a time, in the whole app (plan Decisions
/// "playback" and "chaining"). Lives with its core (pre-flight F16).
@MainActor @Observable
final class VoicePlayer {
    static let rateKey = "barking.voiceRate"

    private(set) var current: VoiceTrack?
    private(set) var playing = false
    private(set) var positionMs: UInt32 = 0
    /// The voice that could not be played ("Couldn’t play this voice message").
    private(set) var failed: VoiceKey?
    /// Received voices played in this run: no longer shown unplayed, before
    /// the core's `unplayed` follows at the next reload.
    private(set) var playedNow: Set<VoiceKey> = []
    /// App-wide, kept across launches.
    var rate: VoiceRate {
        didSet {
            defaults.set(rate.rawValue, forKey: Self.rateKey)
            if playing { engineIfMade?.play(rate: Float(rate.rawValue)) }
            showNowPlaying()
        }
    }

    @ObservationIgnored private let core: CoreService
    @ObservationIgnored private let focus: AudioFocus
    @ObservationIgnored private let makeEngine: @MainActor () -> any VoicePlaybackEngine
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let center: NotificationCenter
    @ObservationIgnored private let nowPlaying: NowPlayingUpdating?
    @ObservationIgnored private var engineIfMade: (any VoicePlaybackEngine)?
    @ObservationIgnored private var token: AudioFocus.Token?
    /// Changes at each take of the focus: an `onPreempted` of an earlier
    /// take changes nothing.
    @ObservationIgnored private var focusRun = 0
    /// Changes at each start, pause, seek to the end and stop: an await
    /// that finds it changed was overtaken.
    @ObservationIgnored private var generation = 0
    /// The loaded file's own duration (a modified client's reference may
    /// lie); 0 when nothing is loaded. The bubble shows it once loaded.
    private(set) var loadedMs: UInt32 = 0
    @ObservationIgnored private var ticker: Task<Void, Never>?
    @ObservationIgnored nonisolated(unsafe) private var watch: Task<Void, Never>?
    @ObservationIgnored nonisolated(unsafe) private var observers: [any NSObjectProtocol] = []

    init(core: CoreService, focus: AudioFocus,
         engine: @escaping @MainActor () -> any VoicePlaybackEngine = { AudioPlayerEngine() },
         defaults: UserDefaults = .standard, notifications: NotificationCenter = .default,
         nowPlaying: NowPlayingUpdating? = nil) {
        self.core = core
        self.focus = focus
        self.makeEngine = engine
        self.defaults = defaults
        self.center = notifications
        self.nowPlaying = nowPlaying
        rate = VoiceRate(rawValue: defaults.double(forKey: Self.rateKey)) ?? .normal
        // F7d: parsed on `.main` into a Bool, then on the main actor.
        observers = PlaybackPause.notifications.map { name in
            notifications.addObserver(forName: name, object: nil, queue: .main) { [weak self] note in
                let pauses = PlaybackPause.pauses(note)
                guard pauses else { return }
                MainActor.assumeIsolated { self?.pause() }
            }
        }
    }

    deinit {
        watch?.cancel()
        for observer in observers { center.removeObserver(observer) }
    }

    /// Whether the bubble shows the voice unplayed.
    func isUnplayed(_ info: AttachmentInfo, key: VoiceKey) -> Bool {
        info.unplayed && !playedNow.contains(key)
    }

    /// Plays `track` from its start, or pauses or resumes it when it is the
    /// current one. Views call it in a `Task`.
    func toggle(_ track: VoiceTrack) async {
        if let current, current.key == track.key, current.url == track.url {
            if playing { pause() } else { await resume() }
            return
        }
        await start(track)
    }

    /// The lock screen's and the headphones' play/pause.
    func togglePlaying() async {
        if playing { pause() } else { await resume() }
    }

    /// Moves the current voice; to its end, it stops there without the next.
    func seek(toMs ms: UInt32) {
        guard current != nil, let engine = engineIfMade else { return }
        let target = min(ms, loadedMs)
        if target >= loadedMs, playing {
            generation += 1
            playing = false
            stopTicker()
            engine.pause()
        }
        engine.seek(toMs: target)
        positionMs = target
        showNowPlaying()
    }

    /// 1× → 1,5× → 2× → 1×.
    func cycleRate() {
        rate = rate.next
    }

    /// Nothing plays any more and the session goes back.
    func stop() {
        generation += 1
        stopTicker()
        engineIfMade?.stop()
        current = nil
        playing = false
        positionMs = 0
        loadedMs = 0
        letGo()
    }

    // MARK: Playing

    private var engine: any VoicePlaybackEngine {
        if let engineIfMade { return engineIfMade }
        let made = makeEngine()
        made.onEnded = { [weak self] in self?.ended() }
        engineIfMade = made
        return made
    }

    private func start(_ track: VoiceTrack) async {
        generation += 1
        let run = generation
        stopTicker()
        engineIfMade?.stop()
        playing = false
        positionMs = 0
        current = track
        if failed != nil, failed == track.key { failed = nil }
        await watchChanges()
        guard run == generation else { return }
        takeFocus()
        do {
            loadedMs = try engine.load(track.url)
        } catch {
            // The code only: no path.
            Self.log.error("voice not loaded: \((error as NSError).code, privacy: .public)")
            fail(track)
            return
        }
        await play(run: run, track: track)
    }

    /// Resumes the current voice (also the lock screen's play).
    func resume() async {
        guard current != nil else { return }
        generation += 1
        let run = generation
        takeFocus()
        guard let track = current else { return }
        await play(run: run, track: track)
    }

    /// Plays once the session has `.voice` (pre-flight F5); a received
    /// voice is marked at its first start.
    private func play(run: Int, track: VoiceTrack) async {
        await focus.activated()
        // Stopped, paused or replaced meanwhile; or another role took the
        // session, which paused it.
        guard run == generation, token != nil else { return }
        engine.play(rate: Float(rate.rawValue))
        playing = true
        startTicker()
        showNowPlaying()
        guard track.incoming, let key = track.key, playedNow.insert(key).inserted else { return }
        do {
            _ = try await core.markVoicePlayed(key.messageId, index: key.index)
        } catch {
            Self.log.error("voice not marked played: \((error as NSError).code, privacy: .public)")
        }
    }

    /// Pauses, keeping the session so the lock screen can resume it.
    func pause() {
        guard playing else { return }
        generation += 1
        playing = false
        stopTicker()
        engineIfMade?.pause()
        positionMs = engineIfMade?.positionMs ?? positionMs
        showNowPlaying()
    }

    private func fail(_ track: VoiceTrack) {
        stop()
        failed = track.key
    }

    /// A received voice that ended chains to the next unplayed one of its
    /// contact, keeping the session; anything else stops.
    private func ended() {
        guard let track = current, playing else { return }
        generation += 1
        let run = generation
        playing = false
        stopTicker()
        positionMs = loadedMs
        guard track.incoming, let key = track.key, let contact = track.contact else { return stop() }
        Task { await self.chain(after: key, contact: contact, run: run) }
    }

    private func chain(after key: VoiceKey, contact: String, run: Int) async {
        let next: VoiceTrack?
        do {
            next = try await nextTrack(contact: contact, after: key.messageId)
        } catch {
            Self.log.error("next voice not read: \((error as NSError).code, privacy: .public)")
            next = nil
        }
        guard run == generation else { return }
        guard let next else { return stop() }
        await start(next)
    }

    /// The next unplayed voice of `contact`, when it is ready to play.
    private func nextTrack(contact: String, after messageId: Int64) async throws -> VoiceTrack? {
        guard let id = try await core.nextUnplayedVoice(contact: contact, after: messageId) else { return nil }
        let items = try await core.attachments(of: id)
        guard let voice = items.first(where: { $0.kind == .voice }), voice.phase == .ready,
              let path = voice.path
        else { return nil }
        return VoiceTrack(key: VoiceKey(messageId: id, index: voice.index), contact: contact,
                          url: URL(fileURLWithPath: path), durationMs: voice.durationMs, incoming: true)
    }

    // MARK: The session

    private func takeFocus() {
        guard token == nil else { return }
        focusRun += 1
        let run = focusRun
        token = focus.take(.voice) { [weak self] in self?.preempted(run) }
    }

    /// Recording, a video or a tapped clip took the session: pause.
    private func preempted(_ run: Int) {
        guard run == focusRun, token != nil else { return }
        token = nil
        nowPlaying?.clear()
        pause()
    }

    private func letGo() {
        if let token { focus.release(token) }
        token = nil
        nowPlaying?.clear()
    }

    private func showNowPlaying() {
        guard current != nil, token != nil else { return }
        nowPlaying?.show(durationMs: loadedMs, positionMs: positionMs, rate: rate.rawValue, playing: playing)
    }

    // MARK: Position

    /// Every 100 ms while playing.
    private func startTicker() {
        stopTicker()
        ticker = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(100))
                guard !Task.isCancelled, let self, self.playing, let engine = self.engineIfMade else { return }
                self.positionMs = engine.positionMs
            }
        }
    }

    private func stopTicker() {
        ticker?.cancel()
        ticker = nil
    }

    // MARK: Gone messages

    /// Subscribes once, at the first start: from then on an expiry or a
    /// reload that took the current voice's file stops it.
    private func watchChanges() async {
        guard watch == nil else { return }
        let changes = await core.changes
        guard watch == nil else { return }
        watch = Task { [weak self] in
            for await change in changes {
                guard let self else { return }
                await self.changed(change)
            }
        }
    }

    private func changed(_ change: CoreChange) async {
        guard let track = current, let key = track.key else { return }
        switch change {
        case .expired(let ids) where ids.contains(key.messageId):
            stop()
        case .messages(let contact) where contact == track.contact:
            // Gone: no voice with a file at that index any more. My own
            // voice is `Uploading` or `Sent`, never `Ready`, and stays
            // (pre-flight F15).
            let items = try? await core.attachments(of: key.messageId)
            let kept = items?.contains { $0.index == key.index && $0.kind == .voice && $0.path != nil } ?? false
            guard current == track, !kept else { return }
            stop()
        default:
            break
        }
    }

    private static let log = Logger(subsystem: "barking", category: "voice-player")
}
