import AVFoundation
import BarkingKit
import XCTest
@testable import Barking

/// The voice player (plan Task 8; Review Focus 2, 3 and 4).
@MainActor
final class VoicePlayerTests: XCTestCase {
    /// The focus's session changes ("voice", "nil") and the engine's calls
    /// ("load", "play:1.0", "pause", "seek:12000", "stop"), in order.
    private var log: [String] = []
    private var defaults: UserDefaults!
    private var suite = ""
    private var center: NotificationCenter!

    override func setUp() async throws {
        log = []
        suite = "test.\(UUID())"
        defaults = UserDefaults(suiteName: suite)
        center = NotificationCenter()
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
    }

    // MARK: Helpers

    private func focus() -> AudioFocus {
        AudioFocus { [weak self] role in self?.log.append(role.map { "\($0)" } ?? "nil") }
    }

    private func make(_ device: FakeDevice = FakeDevice(), focus: AudioFocus? = nil,
                      engine: FakeEngine? = nil) -> (VoicePlayer, FakeEngine, AudioFocus) {
        let engine = engine ?? FakeEngine { [weak self] in self?.log.append($0) }
        let focus = focus ?? self.focus()
        let core = CoreService(device: device, runner: DirectRunner())
        let player = VoicePlayer(core: core, focus: focus, engine: { engine }, defaults: defaults,
                                 notifications: center)
        return (player, engine, focus)
    }

    private func track(_ id: Int64, incoming: Bool = true, contact: String? = "b") -> VoiceTrack {
        VoiceTrack(key: VoiceKey(messageId: id, index: 0), contact: contact,
                   url: URL(fileURLWithPath: "/tmp/v\(id).m4a"), durationMs: 60_000, incoming: incoming)
    }

    private func draft() -> VoiceTrack {
        VoiceTrack(key: nil, contact: nil, url: URL(fileURLWithPath: "/tmp/draft.m4a"), durationMs: 5_000,
                   incoming: false)
    }

    private func voice(_ phase: AttachmentPhase, path: String? = "/tmp/next.m4a", unplayed: Bool = false) -> AttachmentInfo {
        AttachmentInfo(index: 0, kind: .voice, rawKind: 3, phase: phase, size: 40_000, doneBytes: 0,
                       mime: "audio/mp4", width: 0, height: 0, durationMs: 12_000, waveform: nil,
                       fileName: nil, blurhash: nil, path: path, holders: 3, expiresAt: 0, erasedAt: nil,
                       originalBytes: nil, stripped: 0, auto: true, asksLeft: 3, unplayed: unplayed)
    }

    private func waitUntil(_ condition: () -> Bool, _ message: String = "condition never met") async {
        let deadline = Date().addingTimeInterval(3)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(5)) }
        XCTAssertTrue(condition(), message)
    }

    // MARK: Tests

    /// F5 and the played marker: the session has `.voice` before the
    /// engine plays; an incoming voice is marked once.
    func testPlayMarksOnceAtStart() async throws {
        let d = FakeDevice()
        let (player, _, _) = make(d)
        let m1 = track(1)
        await player.toggle(m1)
        XCTAssertEqual(log, ["voice", "load", "play:1.0"])
        XCTAssertTrue(player.playing)
        XCTAssertEqual(player.current, m1)
        XCTAssertEqual(d.voiceCalls, ["played:1:0"])
        let key = try XCTUnwrap(m1.key)
        XCTAssertTrue(player.playedNow.contains(key))
        XCTAssertFalse(player.isUnplayed(voice(.ready, unplayed: true), key: key))
        XCTAssertTrue(player.isUnplayed(voice(.ready, unplayed: true), key: VoiceKey(messageId: 2, index: 0)))

        await player.toggle(m1)
        XCTAssertFalse(player.playing)
        await player.toggle(m1)
        XCTAssertTrue(player.playing)
        XCTAssertEqual(d.voiceCalls, ["played:1:0"], "marked once")
        XCTAssertFalse(log.contains("nil"), "a pause keeps the session")
    }

    /// My own voice and a draft are never marked.
    func testOutgoingAndDraftNotMarked() async {
        let d = FakeDevice()
        let (player, _, _) = make(d)
        await player.toggle(track(4, incoming: false))
        await player.toggle(draft())
        XCTAssertTrue(player.playing)
        XCTAssertEqual(d.voiceCalls, [])
    }

    /// F5: the engine plays only once the session change was applied. The
    /// fake change waits on the focus's queue until the test lets it
    /// through; without the wait for `activated()` it would play at once.
    func testPlaysOnlyOnceActivated() async throws {
        let gate = DispatchSemaphore(value: 0)
        defer { gate.signal() }
        let focus = AudioFocus { _ in AudioFocus.queue.async { gate.wait() } }
        let (player, engine, _) = make(focus: focus)
        let started = Task { await player.toggle(self.track(1)) }
        await waitUntil({ focus.holder == .voice && engine.loads == 1 })
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(engine.rates, [], "taken, not yet applied: nothing plays")
        XCTAssertFalse(player.playing)
        gate.signal()
        await started.value
        XCTAssertEqual(engine.rates, [1.0])
        XCTAssertTrue(player.playing)
    }

    func testRateCyclesAndPersists() async {
        let (player, engine, _) = make()
        XCTAssertEqual(player.rate, .normal)
        await player.toggle(track(1))
        player.cycleRate()
        XCTAssertEqual(player.rate, .fast)
        player.cycleRate()
        XCTAssertEqual(player.rate, .faster)
        XCTAssertEqual(engine.rates.last, 2.0)

        let (again, _, _) = make()
        XCTAssertEqual(again.rate, .faster)
        again.cycleRate()
        XCTAssertEqual(again.rate, .normal)
    }

    /// Review Focus 2: a received voice that ends goes on to the next
    /// unplayed one without letting the session go.
    func testChainsNextUnplayedOnlyAfterReceivedEnds() async throws {
        let d = FakeDevice()
        d.nextUnplayed = [1: 2]
        d.attachmentList[2] = [voice(.ready, path: "/tmp/v2.m4a", unplayed: true)]
        let (player, engine, _) = make(d)
        await player.toggle(track(1))
        log = []
        engine.end()
        await waitUntil({ player.current?.key == VoiceKey(messageId: 2, index: 0) && player.playing })
        XCTAssertEqual(player.current?.url, URL(fileURLWithPath: "/tmp/v2.m4a"))
        XCTAssertFalse(log.contains("nil"), "the session is kept between tracks: \(log)")
        XCTAssertEqual(d.voiceCalls, ["played:1:0", "next:b:1", "played:2:0"])

        // The last one: nothing after it, the session goes.
        engine.end()
        await waitUntil({ player.current == nil })
        XCTAssertEqual(log.last, "nil")
        XCTAssertEqual(d.voiceCalls.last, "next:b:2")

        // My own voice ending: no next asked.
        await player.toggle(track(5, incoming: false))
        let calls = d.voiceCalls.count
        engine.end()
        await waitUntil({ player.current == nil })
        XCTAssertEqual(d.voiceCalls.count, calls)
        XCTAssertEqual(log.last, "nil")

        // A draft ending: none either.
        await player.toggle(draft())
        engine.end()
        await waitUntil({ player.current == nil })
        XCTAssertEqual(d.voiceCalls.count, calls)
    }

    /// The next one is not downloaded yet: nothing plays and the session goes.
    func testNextNotReadyStops() async {
        let d = FakeDevice()
        d.nextUnplayed = [1: 3]
        d.attachmentList[3] = [voice(.downloading, path: nil, unplayed: true)]
        let (player, engine, _) = make(d)
        await player.toggle(track(1))
        engine.end()
        await waitUntil({ player.current == nil })
        XCTAssertFalse(player.playing)
        XCTAssertEqual(engine.loads, 1)
        XCTAssertEqual(log.last, "nil")
    }

    /// A pause before the end: the end never comes, nothing chains.
    func testPausedNeverChains() async {
        let d = FakeDevice()
        d.nextUnplayed = [1: 2]
        d.attachmentList[2] = [voice(.ready, unplayed: true)]
        let (player, engine, _) = make(d)
        await player.toggle(track(1))
        await player.toggle(track(1))
        engine.end()
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(player.current?.key?.messageId, 1)
        XCTAssertFalse(d.voiceCalls.contains { $0.hasPrefix("next") })
    }

    /// Review Focus 2: an expired or deleted message stops its voice; my
    /// own voice, still on file, survives a reload (F15).
    func testStopsWhenExpired() async {
        let d = FakeDevice()
        let core = CoreService(device: d, runner: DirectRunner())
        let engine = FakeEngine { [weak self] in self?.log.append($0) }
        let player = VoicePlayer(core: core, focus: focus(), engine: { engine }, defaults: defaults,
                                 notifications: center)

        await player.toggle(track(1))
        d.expiring = [1]
        _ = try? await core.expireEphemeral()
        await waitUntil({ player.current == nil }, "expired")
        XCTAssertEqual(log.last, "nil")

        // Deleted: a reload finds no voice there.
        await player.toggle(track(2))
        try? await core.cancelAttachment(2, index: 0, contact: "b")
        await waitUntil({ player.current == nil }, "deleted")

        // My own sent voice keeps its file: it plays on.
        d.attachmentList[3] = [voice(.sent, path: "/tmp/v3.m4a")]
        await player.toggle(track(3, incoming: false))
        try? await core.cancelAttachment(9, index: 0, contact: "b")
        await waitUntil({ d.attachmentReads.contains(3) })
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(player.current?.key?.messageId, 3)
        XCTAssertTrue(player.playing)

        // Another contact's reload: its message still there, it plays on.
        // (The `.contacts` that comes with it re-reads it: R1.)
        try? await core.cancelAttachment(9, index: 0, contact: "c")
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertTrue(player.playing)
    }

    /// Review Focus 3: a call pauses, and its end never resumes.
    func testInterruptionPausesNoResume() async {
        let (player, engine, _) = make()
        await player.toggle(track(1))
        center.post(name: AVAudioSession.interruptionNotification, object: nil,
                    userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue])
        await waitUntil({ !player.playing })
        XCTAssertEqual(engine.pauses, 1)
        center.post(name: AVAudioSession.interruptionNotification, object: nil,
                    userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.ended.rawValue,
                               AVAudioSessionInterruptionOptionKey: AVAudioSession.InterruptionOptions.shouldResume.rawValue])
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(player.playing)
        XCTAssertEqual(engine.rates.count, 1)
        XCTAssertNotNil(player.current)
    }

    /// Review Focus 3: headphones out pause; headphones in change nothing.
    func testRouteLossPauses() async {
        let (player, engine, _) = make()
        await player.toggle(track(1))
        center.post(name: AVAudioSession.routeChangeNotification, object: nil,
                    userInfo: [AVAudioSessionRouteChangeReasonKey: AVAudioSession.RouteChangeReason.newDeviceAvailable.rawValue])
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertTrue(player.playing)
        center.post(name: AVAudioSession.routeChangeNotification, object: nil,
                    userInfo: [AVAudioSessionRouteChangeReasonKey: AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue])
        await waitUntil({ !player.playing })
        XCTAssertEqual(engine.pauses, 1)
    }

    /// A recording (or a video) takes the session: one pause; that stale
    /// pre-emption never touches a later playing.
    func testPreemptedByRecordingPauses() async {
        let (player, engine, focus) = make()
        await player.toggle(track(1))
        let recording = focus.take(.recording) {}
        XCTAssertFalse(player.playing)
        XCTAssertEqual(engine.pauses, 1)
        XCTAssertEqual(focus.holder, .recording)
        if let recording { focus.release(recording) }

        // Played again: the session is taken anew, and a video pre-empts
        // that playing once.
        await player.toggle(track(1))
        XCTAssertTrue(player.playing)
        XCTAssertEqual(focus.holder, .voice)
        _ = focus.take(.video) {}
        XCTAssertFalse(player.playing)
        XCTAssertEqual(engine.pauses, 2)
        // The video's pre-emption is done: playing again works.
        await player.toggle(track(1))
        XCTAssertTrue(player.playing)
        XCTAssertEqual(engine.pauses, 2)
    }

    /// Review Focus 4: a file that is not audio fails, says so, and lets
    /// the session go; nothing is marked.
    func testUnplayableFileFails() async {
        let d = FakeDevice()
        let engine = FakeEngine { [weak self] in self?.log.append($0) }
        engine.refuses = true
        let (player, _, focus) = make(d, engine: engine)
        await player.toggle(track(1))
        XCTAssertEqual(player.failed, VoiceKey(messageId: 1, index: 0))
        XCTAssertFalse(player.playing)
        XCTAssertNil(focus.holder)
        XCTAssertEqual(log.last, "nil")
        XCTAssertEqual(d.voiceCalls, [])
        XCTAssertEqual(engine.rates, [])
    }

    /// T8: an engine that will not play fails the voice, as a file that
    /// is not audio; nothing is marked.
    func testPlayRefusedFails() async {
        let d = FakeDevice()
        let engine = FakeEngine { [weak self] in self?.log.append($0) }
        engine.playRefuses = true
        let (player, _, focus) = make(d, engine: engine)
        await player.toggle(track(1))
        XCTAssertEqual(player.failed, VoiceKey(messageId: 1, index: 0))
        XCTAssertFalse(player.playing)
        XCTAssertNil(focus.holder)
        XCTAssertEqual(d.voiceCalls, [])
    }

    /// T8: a decode error is a failure, not an end: said, and nothing chains.
    func testDecodeErrorFailsWithoutChain() async {
        let d = FakeDevice()
        d.nextUnplayed = [1: 2]
        d.attachmentList[2] = [voice(.ready, path: "/tmp/v2.m4a", unplayed: true)]
        let (player, engine, focus) = make(d)
        await player.toggle(track(1))
        engine.decodeError()
        XCTAssertEqual(player.failed, VoiceKey(messageId: 1, index: 0))
        XCTAssertNil(player.current)
        XCTAssertNil(focus.holder)
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(d.voiceCalls.contains { $0.hasPrefix("next") })
    }

    /// T8: an `onPreempted` from an earlier take of the session changes
    /// nothing in a later playing.
    func testStalePreemptionIgnored() async {
        let (player, engine, focus) = make()
        await player.toggle(track(1))
        // Take 1 is pre-empted by a video, which then lets go.
        let video = focus.take(.video) {}
        XCTAssertEqual(engine.pauses, 1)
        if let video { focus.release(video) }
        // Take 2.
        await player.toggle(track(1))
        XCTAssertTrue(player.playing)
        // Take 1's callback, late: nothing.
        player.preempted(1)
        XCTAssertTrue(player.playing)
        XCTAssertEqual(engine.pauses, 1)
        XCTAssertEqual(focus.holder, .voice)
    }

    /// Final review R1: a removed or blocked contact takes its messages; a
    /// `.contacts` change stops the voice whose message went.
    func testContactsChangeStopsGoneVoice() async {
        let d = FakeDevice()
        d.contactList = [Contact(fingerprint: "b", alias: "bob", displayName: "Bob", verified: false, inviteLine: .none),
                         Contact(fingerprint: "c", alias: "cid", displayName: "Cid", verified: false, inviteLine: .none)]
        d.attachmentList[1] = [voice(.ready, path: "/tmp/v1.m4a")]
        let core = CoreService(device: d, runner: DirectRunner())
        let engine = FakeEngine { [weak self] in self?.log.append($0) }
        let player = VoicePlayer(core: core, focus: focus(), engine: { engine }, defaults: defaults,
                                 notifications: center)
        await player.toggle(track(1))
        // A contacts change that keeps the message: it plays on.
        try? await core.blockContact("c")
        await waitUntil({ d.attachmentReads.contains(1) })
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertTrue(player.playing)
        // The contact goes with its messages: the voice stops.
        d.attachmentList[1] = []
        try? await core.removeContact("b")
        await waitUntil({ player.current == nil }, "stopped")
        XCTAssertEqual(log.last, "nil")
    }

    /// T9: an end shows the lock screen paused at once; while the next is
    /// looked up, the remote play and toggle do nothing.
    func testEndShowsPausedAndIgnoresRemoteWhileChaining() async {
        let d = FakeDevice()
        d.nextUnplayed = [1: 2]
        d.attachmentList[2] = [voice(.ready, path: "/tmp/v2.m4a", unplayed: true)]
        let shown = RecordingShows()
        let core = CoreService(device: d, runner: DirectRunner())
        let engine = FakeEngine { [weak self] in self?.log.append($0) }
        let player = VoicePlayer(core: core, focus: focus(), engine: { engine }, defaults: defaults,
                                 notifications: center, nowPlaying: shown)
        await player.toggle(track(1))
        engine.end()
        XCTAssertEqual(shown.last?.playing, false, "paused on the lock screen before the lookup")
        let rates = engine.rates.count
        await player.togglePlaying()
        await player.resume()
        XCTAssertEqual(engine.rates.count, rates, "the ended voice is not resumed")
        await waitUntil({ player.current?.key?.messageId == 2 && player.playing })
    }

    /// T9: `resume` while playing plays nothing more.
    func testResumeWhilePlayingDoesNothing() async {
        let (player, engine, _) = make()
        await player.toggle(track(1))
        await player.resume()
        XCTAssertEqual(engine.rates.count, 1)
    }

    func testSeekAndPosition() async {
        let d = FakeDevice()
        d.nextUnplayed = [1: 2]
        let (player, engine, _) = make(d)
        await player.toggle(track(1))
        player.seek(toMs: 12_000)
        XCTAssertEqual(engine.seeks, [12_000])
        XCTAssertEqual(player.positionMs, 12_000)
        XCTAssertTrue(player.playing)

        // To the end: it stops there, and nothing chains.
        player.seek(toMs: 90_000)
        XCTAssertEqual(engine.seeks.last, 60_000)
        XCTAssertEqual(player.positionMs, 60_000)
        XCTAssertFalse(player.playing)
        engine.end()
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(d.voiceCalls.contains { $0.hasPrefix("next") })
    }

    /// Stop lets everything go: the file, the session.
    func testStopLetsGo() async {
        let (player, engine, focus) = make()
        await player.toggle(track(1))
        player.stop()
        XCTAssertNil(player.current)
        XCTAssertFalse(player.playing)
        XCTAssertNil(focus.holder)
        XCTAssertEqual(log.suffix(2), ["stop", "nil"])
        XCTAssertEqual(engine.loads, 1)
    }

    /// A wipe stops the voice before its files are erased (F16).
    func testWipeStopsPlaybackFirst() async throws {
        let (player, _, focus) = make()
        await player.toggle(track(1))
        let router = AppRouter(start: .onboarding)
        router.player = player
        var playingAtWipe = true
        try await router.eraseAndRestart { _ in playingAtWipe = player.current != nil }
        XCTAssertFalse(playingAtWipe)
        XCTAssertNil(focus.holder)
    }

    func testPauseNotifications() {
        func note(_ name: Notification.Name, _ info: [AnyHashable: Any]?) -> Notification {
            Notification(name: name, object: nil, userInfo: info)
        }
        let interruption = AVAudioSession.interruptionNotification
        let route = AVAudioSession.routeChangeNotification
        XCTAssertTrue(PlaybackPause.pauses(note(interruption, [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue])))
        XCTAssertFalse(PlaybackPause.pauses(note(interruption, [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.ended.rawValue])))
        XCTAssertFalse(PlaybackPause.pauses(note(interruption, nil)))
        XCTAssertTrue(PlaybackPause.pauses(note(route, [AVAudioSessionRouteChangeReasonKey: AVAudioSession.RouteChangeReason.oldDeviceUnavailable.rawValue])))
        XCTAssertFalse(PlaybackPause.pauses(note(route, [AVAudioSessionRouteChangeReasonKey: AVAudioSession.RouteChangeReason.categoryChange.rawValue])))
    }

    /// The real engine: a file that is not audio throws; a real one loads
    /// with its own duration; an end from a player we stopped is ignored.
    func testAudioPlayerEngine() async throws {
        let dir = FileManager.default.temporaryDirectory.appending(path: "VoicePlayerTests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let html = dir.appending(path: "page.m4a")
        try Data("<html>not audio</html>".utf8).write(to: html)
        let engine = AudioPlayerEngine()
        XCTAssertThrowsError(try engine.load(html))

        let file = dir.appending(path: "voice.m4a")
        try SampleVoice.write(seconds: 1, to: file)
        let ms = try engine.load(file)
        XCTAssertTrue((900...1100).contains(ms), "\(ms)")
        var ended = 0
        engine.onEnded = { ended += 1 }
        let stale = try AVAudioPlayer(contentsOf: file)
        engine.audioPlayerDidFinishPlaying(stale, successfully: true)
        engine.stop()
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(ended, 0)
        XCTAssertEqual(engine.positionMs, 0)
    }
}

/// An engine that plays nothing: it notes what it was asked, and the test
/// ends the file by hand.
@MainActor
private final class FakeEngine: VoicePlaybackEngine {
    var onEnded: (@MainActor () -> Void)?
    var onFailed: (@MainActor () -> Void)?
    var refuses = false
    /// `play` answers false, as `AVAudioPlayer.play()` may.
    var playRefuses = false
    private(set) var loads = 0
    private(set) var rates: [Float] = []
    private(set) var pauses = 0
    private(set) var seeks: [UInt32] = []
    private(set) var positionMs: UInt32 = 0
    private let note: @MainActor (String) -> Void

    init(note: @escaping @MainActor (String) -> Void) {
        self.note = note
    }

    struct NotAudio: Error {}

    func load(_ url: URL) throws -> UInt32 {
        note("load")
        guard !refuses else { throw NotAudio() }
        loads += 1
        positionMs = 0
        return 60_000
    }

    @discardableResult func play(rate: Float) -> Bool {
        note("play:\(rate)")
        rates.append(rate)
        return !playRefuses
    }

    func pause() {
        note("pause")
        pauses += 1
    }

    func seek(toMs ms: UInt32) {
        note("seek:\(ms)")
        seeks.append(ms)
        positionMs = ms
    }

    func stop() {
        note("stop")
    }

    /// The file played to its end.
    func end() {
        positionMs = 60_000
        onEnded?()
    }

    /// The file stopped decoding.
    func decodeError() {
        onFailed?()
    }
}

/// The lock screen's states, in order.
@MainActor
private final class RecordingShows: NowPlayingUpdating {
    private(set) var all: [(positionMs: UInt32, playing: Bool)] = []
    var last: (positionMs: UInt32, playing: Bool)? { all.last }

    func show(durationMs: UInt32?, positionMs: UInt32, rate: Double, playing: Bool) {
        all.append((positionMs, playing))
    }

    func clear() {}
}
