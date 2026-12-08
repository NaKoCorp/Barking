import AVFoundation
import AVKit
import BarkingKit
import Observation
import UIKit

/// A video, played full screen by the system player (plan Decisions "tap to
/// play, never autoplay"). It is presented through UIKit, from the topmost
/// screen, so its Done button dismisses it; it plays because the user asked,
/// never by itself. While it is up the video is heard with the ring switch
/// off, and nothing leaves the app: no Picture in Picture, nothing on the
/// lock screen. One at a time, in the whole app.
@MainActor
enum VideoPlayback {
    /// The message whose video is up; nil when none is.
    private(set) static var showing: Int64?
    private static weak var shown: PlayerController?

    /// The player for the file at `url`, paused. Only a file that is
    /// complete here is given (a `path`, never a `headPath`); its MIME goes
    /// through `VideoPoster`'s allowlist.
    static func controller(url: URL, mime: String) -> AVPlayerViewController {
        playerController(url: url, mime: mime)
    }

    /// Shows the video full screen and starts it once shown. `onClose` runs
    /// when it goes, however it goes (Done, a swipe, `dismiss`); at once
    /// when it cannot be shown (another is up, no screen to show it from).
    static func present(url: URL, mime: String, messageId: Int64, onClose: @escaping () -> Void) {
        guard showing == nil, let top = topmost() else {
            onClose()
            return
        }
        let controller = playerController(url: url, mime: mime)
        // Under Reduce Motion it fades in, as the viewer does, rather than
        // sliding up.
        if UIAccessibility.isReduceMotionEnabled { controller.modalTransitionStyle = .crossDissolve }
        controller.onGone = {
            VideoPlayback.showing = nil
            VideoPlayback.shown = nil
            VideoPlayback.session(active: false)
            onClose()
        }
        showing = messageId
        shown = controller
        session(active: true)
        top.present(controller, animated: !UITestFlags.noAnimations) { controller.player?.play() }
    }

    /// Closes the player of `messageId` (its message was deleted, or an
    /// ephemeral erased); nothing when another or none is up.
    static func dismiss(messageId: Int64) {
        guard showing == messageId, let shown else { return }
        shown.player?.pause()
        shown.dismiss(animated: false)
    }

    /// The conversation's rule: the player shown goes once its message is
    /// no longer among `items`.
    static func shouldClose(showing: Int64?, items: [Int64]) -> Bool {
        showing.map { !items.contains($0) } ?? false
    }

    /// Closes the player of `messageId` once `ids` no longer holds it, for
    /// as long as it is up. `ids` is read from an observable model: SwiftUI
    /// does not update a view that a full-screen UIKit presentation covers,
    /// so a view's `onChange` would only see the change once the player had
    /// gone. `showing` and `close` are for tests.
    static func closeWhenGone(messageId: Int64, ids: @escaping @MainActor @Sendable () -> [Int64],
                              showing: @escaping @MainActor @Sendable () -> Int64? = { VideoPlayback.showing },
                              close: @escaping @MainActor @Sendable (Int64) -> Void = { dismiss(messageId: $0) }) {
        guard showing() == messageId else { return }
        let current = withObservationTracking { ids() } onChange: {
            Task { @MainActor in closeWhenGone(messageId: messageId, ids: ids, showing: showing, close: close) }
        }
        if shouldClose(showing: messageId, items: current) { close(messageId) }
    }

    private static func playerController(url: URL, mime: String) -> PlayerController {
        let controller = PlayerController()
        controller.player = AVPlayer(playerItem: AVPlayerItem(asset: VideoPoster.asset(url: url, mime: mime)))
        controller.allowsPictureInPicturePlayback = false
        controller.updatesNowPlayingInfoCenter = false
        controller.modalPresentationStyle = .fullScreen
        return controller
    }

    /// The screen on top of the key window, which presents the player.
    private static func topmost() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard var top = scenes.flatMap(\.windows).first(where: \.isKeyWindow)?.rootViewController else { return nil }
        while let next = top.presentedViewController, !next.isBeingDismissed { top = next }
        return top
    }

    /// `.playback` while a video is up; let go at the end, so that music
    /// the video interrupted resumes. Off the main thread, in order:
    /// `setActive` blocks for a moment (as `ClipAudio` does).
    private static func session(active: Bool) {
        sessionQueue.async { applySession(active: active) }
    }

    nonisolated private static func applySession(active: Bool) {
        let session = AVAudioSession.sharedInstance()
        if active {
            try? session.setCategory(.playback, mode: .moviePlayback)
            try? session.setActive(true)
        } else {
            try? session.setCategory(.ambient, mode: .default)
            try? session.setActive(false, options: .notifyOthersOnDeactivation)
        }
    }

    nonisolated private static let sessionQueue = DispatchQueue(label: "barking.video.session", qos: .userInitiated)
}

/// The system player, told when it goes: dismissed itself, or with a screen
/// under it. Covered by another screen, it stays.
final class PlayerController: AVPlayerViewController {
    var onGone: (() -> Void)?

    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        guard leaving, let onGone else { return }
        self.onGone = nil
        onGone()
    }

    /// It, or a screen it was presented from, is being dismissed.
    private var leaving: Bool {
        if isBeingDismissed || presentingViewController == nil { return true }
        var below = presentingViewController
        while let screen = below {
            if screen.isBeingDismissed { return true }
            below = screen.presentingViewController
        }
        return false
    }
}
