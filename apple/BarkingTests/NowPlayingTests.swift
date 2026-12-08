import BarkingKit
import MediaPlayer
import XCTest
@testable import Barking

/// The lock screen's Now Playing and remote commands (plan Task 9; Review
/// Focus 2: the lock screen never names the contact).
@MainActor
final class NowPlayingTests: XCTestCase {
    private let fr = Locale(identifier: "fr_FR")

    func testNowPlayingHasNoContact() throws {
        let info = NowPlaying.info(durationMs: 42_000, positionMs: 12_000, rate: 1.5, playing: true, locale: fr)
        XCTAssertEqual(Set(info.keys), [
            MPMediaItemPropertyTitle,
            MPMediaItemPropertyPlaybackDuration,
            MPNowPlayingInfoPropertyElapsedPlaybackTime,
            MPNowPlayingInfoPropertyPlaybackRate,
            MPNowPlayingInfoPropertyMediaType,
        ])
        XCTAssertEqual(info[MPMediaItemPropertyTitle] as? String, "Message vocal", "the kit's string, not its key (F23)")
        XCTAssertEqual(info[MPMediaItemPropertyPlaybackDuration] as? Double, 42.0)
        XCTAssertEqual(info[MPNowPlayingInfoPropertyElapsedPlaybackTime] as? Double, 12.0)
        XCTAssertEqual(info[MPNowPlayingInfoPropertyPlaybackRate] as? Double, 1.5)
        XCTAssertEqual(info[MPNowPlayingInfoPropertyMediaType] as? UInt, MPNowPlayingInfoMediaType.audio.rawValue)
        XCTAssertNil(info[MPMediaItemPropertyArtist])
        XCTAssertNil(info[MPMediaItemPropertyAlbumTitle])
        XCTAssertNil(info[MPMediaItemPropertyArtwork])

        let en = NowPlaying.info(durationMs: nil, positionMs: 0, rate: 1, playing: true,
                                 locale: Locale(identifier: "en_US"))
        XCTAssertEqual(en[MPMediaItemPropertyTitle] as? String, "Voice message")
        XCTAssertNil(en[MPMediaItemPropertyPlaybackDuration], "no duration known: none shown")
    }

    func testPausedRateZero() {
        let info = NowPlaying.info(durationMs: 42_000, positionMs: 12_000, rate: 1.5, playing: false, locale: fr)
        XCTAssertEqual(info[MPNowPlayingInfoPropertyPlaybackRate] as? Double, 0)
    }

    /// The player shows at play and pause, and clears when it lets the
    /// session go.
    func testPlayerDrivesNowPlaying() async {
        let shown = RecordingNowPlaying()
        let engine = SilentEngine()
        let focus = AudioFocus { _ in }
        let core = CoreService(device: FakeDevice(), runner: DirectRunner())
        let suite = "test.\(UUID())"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let player = VoicePlayer(core: core, focus: focus, engine: { engine }, defaults: defaults,
                                 notifications: NotificationCenter(), nowPlaying: shown)
        let track = VoiceTrack(key: VoiceKey(messageId: 1, index: 0), contact: "b",
                               url: URL(fileURLWithPath: "/tmp/v1.m4a"), durationMs: 60_000, incoming: true)

        await player.toggle(track)
        XCTAssertEqual(shown.calls.last, "show:60000:0:1.0:true")

        player.pause()
        XCTAssertEqual(shown.calls.last, "show:60000:0:1.0:false", "a pause keeps the lock screen, at rate 0")

        await player.resume()
        XCTAssertEqual(shown.calls.last, "show:60000:0:1.0:true")

        // The track ends; nothing comes after it.
        engine.end()
        let deadline = Date().addingTimeInterval(3)
        while player.current != nil, Date() < deadline { try? await Task.sleep(for: .milliseconds(5)) }
        XCTAssertNil(player.current)
        XCTAssertEqual(shown.calls.last, "clear")
    }

    /// The remote commands drive the player; skip and track commands stay
    /// off; `clear` removes the targets and the info.
    func testCommandsDriveAndClear() async {
        let seen = RemoteCalls()
        let center = MPNowPlayingInfoCenter.default()
        let commands = MPRemoteCommandCenter.shared()
        let nowPlaying = NowPlaying(center: center, commands: commands, locale: fr, handler: NowPlayingCommands(
            play: { seen.calls.append("play") },
            pause: { seen.calls.append("pause") },
            toggle: { seen.calls.append("toggle") },
            seek: { ms in seen.calls.append("seek:\(ms)") }))
        defer { nowPlaying.clear() }
        XCTAssertFalse(commands.nextTrackCommand.isEnabled)
        XCTAssertFalse(commands.previousTrackCommand.isEnabled)
        XCTAssertFalse(commands.skipForwardCommand.isEnabled)
        XCTAssertFalse(commands.skipBackwardCommand.isEnabled)

        nowPlaying.show(durationMs: 42_000, positionMs: 0, rate: 1, playing: true)
        XCTAssertEqual(center.nowPlayingInfo?[MPMediaItemPropertyTitle] as? String, "Message vocal")
        XCTAssertTrue(commands.playCommand.isEnabled)
        XCTAssertTrue(commands.pauseCommand.isEnabled)
        XCTAssertTrue(commands.togglePlayPauseCommand.isEnabled)
        XCTAssertTrue(commands.changePlaybackPositionCommand.isEnabled)
        // Shown again: the targets are not added twice.
        nowPlaying.show(durationMs: 42_000, positionMs: 1_000, rate: 1, playing: false)
        XCTAssertEqual(nowPlaying.targetCount, 4)

        XCTAssertEqual(nowPlaying.handle(.play), .success)
        XCTAssertEqual(nowPlaying.handle(.pause), .success)
        XCTAssertEqual(nowPlaying.handle(.toggle), .success)
        XCTAssertEqual(nowPlaying.handle(.seek(12.5)), .success)
        let deadline = Date().addingTimeInterval(3)
        while seen.calls.count < 4, Date() < deadline { try? await Task.sleep(for: .milliseconds(5)) }
        XCTAssertEqual(seen.calls, ["play", "pause", "toggle", "seek:12500"])

        nowPlaying.clear()
        XCTAssertNil(center.nowPlayingInfo)
        XCTAssertEqual(nowPlaying.targetCount, 0)
        XCTAssertFalse(commands.playCommand.isEnabled)
    }

    func testBackgroundAudioMode() {
        let modes = Bundle.main.object(forInfoDictionaryKey: "UIBackgroundModes") as? [String] ?? []
        XCTAssertTrue(modes.contains("audio"), "\(modes)")
        XCTAssertTrue(modes.contains("remote-notification"))
        XCTAssertTrue(modes.contains("fetch"))
    }
}

/// What the remote commands reached.
@MainActor
private final class RemoteCalls {
    var calls: [String] = []
}

/// Records what the player asks of the lock screen.
@MainActor
private final class RecordingNowPlaying: NowPlayingUpdating {
    private(set) var calls: [String] = []

    func show(durationMs: UInt32?, positionMs: UInt32, rate: Double, playing: Bool) {
        calls.append("show:\(durationMs.map(String.init) ?? "nil"):\(positionMs):\(rate):\(playing)")
    }

    func clear() {
        calls.append("clear")
    }
}

/// An engine that plays nothing and ends when told.
@MainActor
private final class SilentEngine: VoicePlaybackEngine {
    var onEnded: (@MainActor () -> Void)?
    var onFailed: (@MainActor () -> Void)?
    private(set) var positionMs: UInt32 = 0

    func load(_ url: URL) throws -> UInt32 { 60_000 }
    func play(rate: Float) -> Bool { true }
    func pause() {}
    func seek(toMs ms: UInt32) { positionMs = ms }
    func stop() {}

    func end() {
        positionMs = 60_000
        onEnded?()
    }
}
