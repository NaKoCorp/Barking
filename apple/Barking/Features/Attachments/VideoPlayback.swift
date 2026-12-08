import AVFoundation
import AVKit
import BarkingKit
import Observation
import OSLog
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
    /// Closed while it was still sliding up: it goes once shown instead of
    /// playing (an erasure during the presentation is not lost).
    private static var closesOnceShown = false
    nonisolated private static let log = Logger(subsystem: "barking", category: "video-playback")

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
        guard showing == nil else {
            onClose()
            return
        }
        present(playerController(url: url, mime: mime), from: topmost(), messageId: messageId, onClose: onClose)
    }

    /// `present` from `top`. Nothing is kept unless UIKit takes the
    /// presentation: it refuses one from a screen already presenting,
    /// being dismissed or out of the window, and then `onClose` runs at
    /// once, so the conversation's cover ends and the next video can play.
    static func present(_ controller: PlayerController, from top: UIViewController?, messageId: Int64,
                        onClose: @escaping () -> Void) {
        guard showing == nil, let top else {
            onClose()
            return
        }
        // Under Reduce Motion it fades in, as the viewer does, rather than
        // sliding up.
        if UIAccessibility.isReduceMotionEnabled { controller.modalTransitionStyle = .crossDissolve }
        controller.onGone = {
            VideoPlayback.showing = nil
            VideoPlayback.shown = nil
            VideoPlayback.closesOnceShown = false
            VideoPlayback.session(active: false)
            onClose()
        }
        closesOnceShown = false
        top.present(controller, animated: !UITestFlags.noAnimations) {
            if VideoPlayback.closesOnceShown {
                VideoPlayback.closesOnceShown = false
                controller.presentingViewController?.dismiss(animated: false)
            } else if controller.presentingViewController != nil {
                controller.player?.play()
            }
        }
        guard controller.presentingViewController != nil else {
            controller.onGone = nil
            onClose()
            return
        }
        showing = messageId
        shown = controller
        session(active: true)
    }

    /// Closes the player of `messageId` (its message was deleted, or an
    /// ephemeral erased), with whatever it presents (the AirPlay list);
    /// nothing when another or none is up. Still sliding up, it goes once
    /// shown.
    static func dismiss(messageId: Int64) {
        guard showing == messageId, let shown else { return }
        shown.player?.pause()
        if shown.isBeingPresented {
            closesOnceShown = true
        } else {
            shown.presentingViewController?.dismiss(animated: false)
        }
    }

    /// The conversation's rule: the player shown goes once its message is
    /// no longer among `items`.
    static func shouldClose(showing: Int64?, items: [Int64]) -> Bool {
        showing.map { !items.contains($0) } ?? false
    }

    /// Closes the player of `messageId` once `model`'s `ids` no longer hold
    /// it, for as long as that player is up. The model is observed: SwiftUI
    /// does not update a view that a full-screen UIKit presentation covers,
    /// so a view's `onChange` would only see the change once the player had
    /// gone. It is held weakly (a model gone has nothing left to show), and
    /// nothing is watched again once the player has closed. `showing` and
    /// `close` are for tests.
    static func closeWhenGone<Model: AnyObject & Sendable>(
        messageId: Int64, in model: Model, ids: @escaping @MainActor @Sendable (Model) -> [Int64],
        showing: @escaping @MainActor @Sendable () -> Int64? = { VideoPlayback.showing },
        close: @escaping @MainActor @Sendable (Int64) -> Void = { dismiss(messageId: $0) }
    ) {
        watch(messageId, Weak(model), ids, showing, close)
    }

    private static func watch<Model: AnyObject & Sendable>(
        _ messageId: Int64, _ weakModel: Weak<Model>, _ ids: @escaping @MainActor @Sendable (Model) -> [Int64],
        _ showing: @escaping @MainActor @Sendable () -> Int64?, _ close: @escaping @MainActor @Sendable (Int64) -> Void
    ) {
        guard showing() == messageId else { return }
        guard let model = weakModel.object else {
            close(messageId)
            return
        }
        let current = withObservationTracking { ids(model) } onChange: {
            Task { @MainActor in watch(messageId, weakModel, ids, showing, close) }
        }
        if shouldClose(showing: messageId, items: current) { close(messageId) }
    }

    /// An object referred to without being kept.
    private struct Weak<Object: AnyObject & Sendable>: Sendable {
        weak var object: Object?

        init(_ object: Object) { self.object = object }
    }

    private static func playerController(url: URL, mime: String) -> PlayerController {
        let controller = PlayerController()
        controller.player = AVPlayer(playerItem: AVPlayerItem(asset: VideoPoster.asset(url: url, mime: mime)))
        controller.allowsPictureInPicturePlayback = false
        controller.updatesNowPlayingInfoCenter = false
        // No Visual Look Up on a paused frame: nothing of the video can be
        // lifted, copied or shared from it (an ephemeral one included).
        controller.allowsVideoFrameAnalysis = false
        controller.modalPresentationStyle = .fullScreen
        return controller
    }

    /// The screen on top of the key window, which presents the player.
    private static func topmost() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard var top = scenes.flatMap(\.windows).first(where: \.isKeyWindow)?.rootViewController else { return nil }
        while let next = top.presentedViewController { top = next }
        // Going away: nothing can be presented from it, nor from under it
        // while it goes.
        return top.isBeingDismissed ? nil : top
    }

    /// `.playback` while a video is up; let go at the end, so that music
    /// the video interrupted resumes. Off the main thread, in order:
    /// `setActive` blocks for a moment (as `ClipAudio` does).
    private static func session(active: Bool) {
        sessionQueue.async { applySession(active: active) }
    }

    nonisolated private static func applySession(active: Bool) {
        let session = AVAudioSession.sharedInstance()
        do {
            if active {
                try session.setCategory(.playback, mode: .moviePlayback)
                try session.setActive(true)
            } else {
                try session.setCategory(.ambient, mode: .default)
                try session.setActive(false, options: .notifyOthersOnDeactivation)
            }
        } catch {
            // The code only: an audio session error names no file.
            log.error("audio session not \(active ? "taken" : "let go", privacy: .public): \((error as NSError).code, privacy: .public)")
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
