import AVFoundation
import AVKit
import Observation
import XCTest
@testable import Barking
@testable import BarkingKit

/// Playing a video (plan Task 10, Decisions "tap to play, never autoplay"):
/// the system player, built paused, with neither Picture in Picture nor the
/// lock screen; it closes when its message goes, and while it is up the
/// conversation is under one of its covers (pre-flight F3).
final class VideoPlaybackTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "playback-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    @MainActor
    func testControllerNeverAutoplays() async throws {
        let fixture = try await VideoFixture.write(.init(seconds: 1), to: dir)
        let controller = VideoPlayback.controller(url: fixture, mime: "video/mp4")
        let player = try XCTUnwrap(controller.player)
        XCTAssertEqual(player.rate, 0)
        XCTAssertNotEqual(player.timeControlStatus, .playing)
        XCTAssertFalse(controller.allowsPictureInPicturePlayback)
        XCTAssertFalse(controller.updatesNowPlayingInfoCenter)
        // A paused frame cannot be lifted, copied or shared through Visual
        // Look Up (an ephemeral video's included).
        XCTAssertFalse(controller.allowsVideoFrameAnalysis)
        XCTAssertEqual(controller.modalPresentationStyle, .fullScreen)
        let asset = try XCTUnwrap(player.currentItem?.asset as? AVURLAsset)
        XCTAssertEqual(asset.url, fixture)

        // The core keeps a received file without an extension: the MIME
        // given is what lets it load (F7; the allowlist is VideoPosterTests').
        let file = dir.appending(path: "file")
        try FileManager.default.copyItem(at: fixture, to: file)
        let kept = try XCTUnwrap(VideoPlayback.controller(url: file, mime: "video/mp4").player?.currentItem?.asset)
        let tracks = try await kept.loadTracks(withMediaType: .video)
        XCTAssertEqual(tracks.count, 1)
    }

    /// Deleted, or an ephemeral erased, while it plays: the player closes.
    @MainActor
    func testDismissWhenMessageGone() {
        XCTAssertTrue(VideoPlayback.shouldClose(showing: 12, items: [10, 11, 13]))
        XCTAssertFalse(VideoPlayback.shouldClose(showing: 12, items: [11, 12]))
        XCTAssertFalse(VideoPlayback.shouldClose(showing: nil, items: []))
    }

    /// The conversation's view is not updated under the player: the model
    /// is watched, and only while that player is up.
    @MainActor
    func testClosesWhenMessageGoesUnderThePlayer() async {
        let watched = Watched(ids: [11, 12])
        let player = Player(showing: 12)
        VideoPlayback.closeWhenGone(messageId: 12, in: watched, ids: { $0.ids }, showing: { player.showing },
                                    close: { player.closed.append($0) })
        watched.ids = [11, 12, 13]
        await settle()
        XCTAssertEqual(player.closed, [], "still there")
        watched.ids = [11, 13]
        await settle()
        XCTAssertEqual(player.closed, [12])

        // Closed meanwhile (Done): nothing more is watched.
        let other = Watched(ids: [12])
        let done = Player(showing: 12)
        VideoPlayback.closeWhenGone(messageId: 12, in: other, ids: { $0.ids }, showing: { done.showing },
                                    close: { done.closed.append($0) })
        done.showing = nil
        other.ids = []
        await settle()
        XCTAssertEqual(done.closed, [])
    }

    /// The watch does not keep the conversation's model alive (fix I2).
    @MainActor
    func testWatchLetsTheModelGo() async {
        var watched: Watched? = Watched(ids: [12])
        let observed = Weakly(watched)
        let player = Player(showing: 12)
        VideoPlayback.closeWhenGone(messageId: 12, in: watched!, ids: { $0.ids }, showing: { player.showing },
                                    close: { player.closed.append($0) })
        player.showing = nil
        watched = nil
        await settle()
        XCTAssertNil(observed.object, "the model went with its conversation")
        XCTAssertEqual(player.closed, [])
    }

    /// UIKit refuses the presentation (nothing to present from, or a screen
    /// not in a window): nothing is left showing and the conversation's
    /// cover ends (fix I1).
    @MainActor
    func testRefusedPresentationRollsBack() {
        var applied: [AudioFocus.Role?] = []
        let focus = AudioFocus { applied.append($0) }
        let previous = VideoPlayback.focus
        VideoPlayback.focus = focus
        defer { VideoPlayback.focus = previous }
        var closes = 0
        let detached = PlayerController()
        VideoPlayback.present(detached, from: UIViewController(), messageId: 7) { closes += 1 }
        XCTAssertNil(detached.presentingViewController)
        XCTAssertNil(VideoPlayback.showing)
        XCTAssertEqual(closes, 1)

        VideoPlayback.present(PlayerController(), from: nil, messageId: 8) { closes += 1 }
        XCTAssertNil(VideoPlayback.showing)
        XCTAssertEqual(closes, 2)
        // Nothing was shown: the session was never taken.
        XCTAssertNil(focus.holder)
        XCTAssertEqual(applied, [])
    }

    /// F3: a player up keeps the conversation under a cover, as the preview
    /// sheet, the camera and the viewer do.
    @MainActor
    func testPlayerIsACover() {
        XCTAssertTrue(ConversationView.presentsCover(preview: false, viewing: false, capturing: false, playing: true,
                                                     opening: false))
        XCTAssertFalse(ConversationView.presentsCover(preview: false, viewing: false, capturing: false,
                                                      playing: false, opening: false))
        XCTAssertTrue(ConversationView.presentsCover(preview: true, viewing: false, capturing: false, playing: false,
                                                     opening: false))
        XCTAssertTrue(ConversationView.presentsCover(preview: false, viewing: true, capturing: false, playing: false,
                                                     opening: false))
        XCTAssertTrue(ConversationView.presentsCover(preview: false, viewing: false, capturing: true, playing: false,
                                                     opening: false))
        // A file's Quick Look or share sheet (partie F, P15).
        XCTAssertTrue(ConversationView.presentsCover(preview: false, viewing: false, capturing: false, playing: false,
                                                     opening: true))
    }

    /// Lets the observation's tasks run.
    @MainActor
    private func settle() async {
        for _ in 0..<10 { await Task.yield() }
    }

    /// Nothing is up: nothing to dismiss, and a dismissal for no player
    /// does nothing.
    @MainActor
    func testNothingShowingAtRest() {
        XCTAssertNil(VideoPlayback.showing)
        VideoPlayback.dismiss(messageId: 12)
        XCTAssertNil(VideoPlayback.showing)
    }
}

/// A conversation's model, as `closeWhenGone` watches it.
@MainActor @Observable
private final class Watched {
    var ids: [Int64]

    init(ids: [Int64]) { self.ids = ids }
}

/// The player's side of a watch: up or not, and what was closed.
@MainActor
private final class Player {
    var showing: Int64?
    var closed: [Int64] = []

    init(showing: Int64?) { self.showing = showing }
}

/// Holds an object without keeping it.
private final class Weakly<Object: AnyObject> {
    weak var object: Object?

    init(_ object: Object?) { self.object = object }
}
