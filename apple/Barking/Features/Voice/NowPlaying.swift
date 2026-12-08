import BarkingKit
import Foundation
import MediaPlayer

/// What the lock screen's and the headphones' commands do to the player.
struct NowPlayingCommands: Sendable {
    let play: @MainActor () -> Void
    let pause: @MainActor () -> Void
    let toggle: @MainActor () -> Void
    /// To a position in ms.
    let seek: @MainActor (UInt32) -> Void
}

extension NowPlayingCommands {
    /// Commands for `holder`'s player, which is made after them (it takes
    /// the `NowPlaying` they go into).
    static func driving(_ holder: VoicePlayerHolder) -> NowPlayingCommands {
        NowPlayingCommands(
            play: { Task { await holder.player?.resume() } },
            pause: { holder.player?.pause() },
            toggle: { Task { await holder.player?.togglePlaying() } },
            seek: { ms in holder.player?.seek(toMs: ms) })
    }
}

/// The player, set once it exists; weak, so it goes with its view.
@MainActor
final class VoicePlayerHolder {
    weak var player: VoicePlayer?
}

/// The lock screen's Now Playing and remote commands for a voice message
/// (plan Task 9). It names no one: only "Voice message", with the duration,
/// the elapsed time and the rate. The lock screen is public, as with hidden
/// notification previews (Review Focus 2).
@MainActor
final class NowPlaying: NowPlayingUpdating {
    /// A remote command, its position read before the hop (pre-flight F7c).
    enum Remote: Sendable {
        case play, pause, toggle
        case seek(TimeInterval)
    }

    private let center: MPNowPlayingInfoCenter
    private let commands: MPRemoteCommandCenter
    private let locale: Locale
    private let handler: NowPlayingCommands
    /// The targets added at the first `show` since the last `clear`.
    private var targets: [(command: MPRemoteCommand, target: Any)] = []

    init(center: MPNowPlayingInfoCenter = .default(), commands: MPRemoteCommandCenter = .shared(),
         locale: Locale = .current, handler: NowPlayingCommands) {
        self.center = center
        self.commands = commands
        self.locale = locale
        self.handler = handler
        // One voice at a time: nothing to skip to.
        for command in [commands.nextTrackCommand, commands.previousTrackCommand,
                        commands.skipForwardCommand, commands.skipBackwardCommand] {
            command.isEnabled = false
        }
    }

    /// The title, duration, elapsed time, rate (0 when paused) and media
    /// type; nothing else, so no contact, artist or artwork.
    nonisolated static func info(durationMs: UInt32?, positionMs: UInt32, rate: Double, playing: Bool,
                                 locale: Locale) -> [String: Any] {
        // `ATTACHMENT_VOICE` lives in BarkingKit's bundle (pre-flight F23).
        let title = NotificationContent.attachmentText(
            AttachmentPreview(kind: .voice, count: 1, mixed: false), caption: "",
            bundle: NotificationContent.strings(for: locale))
        // Typed: in an `Any` literal a bare 0 would be an `Int`.
        let shownRate: Double = playing ? rate : 0
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: title,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: Double(positionMs) / 1000,
            MPNowPlayingInfoPropertyPlaybackRate: shownRate,
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
        ]
        if let durationMs { info[MPMediaItemPropertyPlaybackDuration] = Double(durationMs) / 1000 }
        return info
    }

    func show(durationMs: UInt32?, positionMs: UInt32, rate: Double, playing: Bool) {
        attach()
        center.nowPlayingInfo = Self.info(durationMs: durationMs, positionMs: positionMs, rate: rate,
                                          playing: playing, locale: locale)
    }

    func clear() {
        for entry in targets {
            entry.command.removeTarget(entry.target)
            entry.command.isEnabled = false
        }
        targets = []
        center.nowPlayingInfo = nil
    }

    /// What a target does: hop to the main actor, answer at once.
    func handle(_ remote: Remote) -> MPRemoteCommandHandlerStatus {
        Self.dispatch(remote, to: handler)
    }

    var targetCount: Int { targets.count }

    // MARK: Targets

    private func attach() {
        guard targets.isEmpty else { return }
        let actions = handler
        add(commands.playCommand) { _ in Self.dispatch(.play, to: actions) }
        add(commands.pauseCommand) { _ in Self.dispatch(.pause, to: actions) }
        add(commands.togglePlayPauseCommand) { _ in Self.dispatch(.toggle, to: actions) }
        add(commands.changePlaybackPositionCommand) { event in
            // Read here, on the caller's thread: the event does not cross.
            guard let seconds = (event as? MPChangePlaybackPositionCommandEvent)?.positionTime else {
                return .commandFailed
            }
            return Self.dispatch(.seek(seconds), to: actions)
        }
    }

    /// The handlers are plain blocks called on the main thread without
    /// isolation: `@Sendable`, they hop (pre-flight F7c).
    private func add(_ command: MPRemoteCommand,
                     _ action: @escaping @Sendable (MPRemoteCommandEvent) -> MPRemoteCommandHandlerStatus) {
        command.isEnabled = true
        targets.append((command, command.addTarget(handler: action)))
    }

    private nonisolated static func dispatch(_ remote: Remote,
                                             to actions: NowPlayingCommands) -> MPRemoteCommandHandlerStatus {
        Task { @MainActor in
            switch remote {
            case .play: actions.play()
            case .pause: actions.pause()
            case .toggle: actions.toggle()
            case .seek(let seconds): actions.seek(ms(seconds))
            }
        }
        return .success
    }

    private nonisolated static func ms(_ seconds: TimeInterval) -> UInt32 {
        guard seconds.isFinite else { return 0 }
        return UInt32(min(max(0, seconds * 1000).rounded(), Double(UInt32.max)))
    }
}
