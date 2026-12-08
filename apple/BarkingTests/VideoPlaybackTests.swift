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
        let thread = Thread(ids: [11, 12], showing: 12)
        VideoPlayback.closeWhenGone(messageId: 12, ids: { thread.ids }, showing: { thread.showing },
                                    close: { thread.closed.append($0) })
        thread.ids = [11, 12, 13]
        await settle()
        XCTAssertEqual(thread.closed, [], "still there")
        thread.ids = [11, 13]
        await settle()
        XCTAssertEqual(thread.closed, [12])

        // Closed meanwhile (Done): nothing more is watched.
        let other = Thread(ids: [12], showing: 12)
        VideoPlayback.closeWhenGone(messageId: 12, ids: { other.ids }, showing: { other.showing },
                                    close: { other.closed.append($0) })
        other.showing = nil
        other.ids = []
        await settle()
        XCTAssertEqual(other.closed, [])
    }

    /// F3: a player up keeps the conversation under a cover, as the preview
    /// sheet, the camera and the viewer do.
    @MainActor
    func testPlayerIsACover() {
        XCTAssertTrue(ConversationView.presentsCover(preview: false, viewing: false, capturing: false, playing: true))
        XCTAssertFalse(ConversationView.presentsCover(preview: false, viewing: false, capturing: false,
                                                      playing: false))
        XCTAssertTrue(ConversationView.presentsCover(preview: true, viewing: false, capturing: false, playing: false))
        XCTAssertTrue(ConversationView.presentsCover(preview: false, viewing: true, capturing: false, playing: false))
        XCTAssertTrue(ConversationView.presentsCover(preview: false, viewing: false, capturing: true, playing: false))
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

/// A conversation's messages and its player, as `closeWhenGone` sees them.
@MainActor @Observable
private final class Thread {
    var ids: [Int64]
    var showing: Int64?
    var closed: [Int64] = []

    init(ids: [Int64], showing: Int64?) {
        self.ids = ids
        self.showing = showing
    }
}
