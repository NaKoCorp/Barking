import AVFoundation
import XCTest
@testable import Barking

/// One owner for the audio session (plan Decisions "one audio owner"): a
/// role taken pre-empts the holder, an automatic clip never pre-empts a
/// voice, a video or a recording, and letting go hands the sound back.
@MainActor
final class AudioFocusTests: XCTestCase {
    private var applied: [AudioFocus.Role?] = []

    private func focus() -> AudioFocus {
        AudioFocus { [weak self] role in self?.applied.append(role) }
    }

    func testConfigurationPerRole() {
        let voice = AudioFocus.configuration(.voice)
        XCTAssertEqual(voice.0, .playback)
        XCTAssertEqual(voice.1, .spokenAudio)
        XCTAssertEqual(voice.2, [])

        let recording = AudioFocus.configuration(.recording)
        XCTAssertEqual(recording.0, .playAndRecord)
        XCTAssertEqual(recording.1, .default)
        XCTAssertTrue(recording.2.contains(.defaultToSpeaker))
        XCTAssertTrue(recording.2.contains(.allowBluetoothHFP))

        let ambient = AudioFocus.configuration(.clip(ambient: true))
        XCTAssertEqual(ambient.0, .ambient)
        XCTAssertEqual(ambient.1, .default)

        let tapped = AudioFocus.configuration(.clip(ambient: false))
        XCTAssertEqual(tapped.0, .playback)
        XCTAssertEqual(tapped.1, .default)

        let video = AudioFocus.configuration(.video)
        XCTAssertEqual(video.0, .playback)
        XCTAssertEqual(video.1, .moviePlayback)
    }

    func testTakePreemptsHolder() {
        let f = focus()
        var preempted = 0
        XCTAssertNotNil(f.take(.voice) { preempted += 1 })
        XCTAssertNotNil(f.take(.video) {})
        XCTAssertEqual(preempted, 1)
        XCTAssertEqual(f.holder, .video)
        XCTAssertEqual(applied, [.voice, .video])
    }

    /// An automatic clip is refused while a voice holds; a tapped one
    /// pre-empts it. A clip replaces a clip (pre-flight F6).
    func testAutomaticClipNeverPreempts() {
        let f = focus()
        var preempted = 0
        XCTAssertNotNil(f.take(.voice) { preempted += 1 })
        XCTAssertNil(f.take(.clip(ambient: true)) {})
        XCTAssertEqual(f.holder, .voice)
        XCTAssertEqual(preempted, 0)
        XCTAssertEqual(applied, [.voice])

        XCTAssertNotNil(f.take(.clip(ambient: false)) {})
        XCTAssertEqual(preempted, 1)
        XCTAssertEqual(f.holder, .clip(ambient: false))

        let other = focus()
        var clipPreempted = 0
        XCTAssertNotNil(other.take(.clip(ambient: true)) { clipPreempted += 1 })
        XCTAssertNotNil(other.take(.clip(ambient: true)) {})
        XCTAssertEqual(clipPreempted, 1)
        XCTAssertEqual(other.holder, .clip(ambient: true))
    }

    /// The recorder and the player wait for the session (pre-flight F5).
    func testActivatedResumes() async {
        let f = focus()
        XCTAssertNotNil(f.take(.voice) {})
        await f.activated()
        XCTAssertEqual(applied, [.voice])
    }

    /// Letting go deactivates (music resumes); a stale token changes
    /// nothing (Review Focus 3).
    func testReleaseNotifiesOthers() throws {
        let f = focus()
        let voice = try XCTUnwrap(f.take(.voice) {})
        f.release(voice)
        XCTAssertNil(f.holder)
        XCTAssertEqual(applied, [.voice, nil])

        let stale = try XCTUnwrap(f.take(.voice) {})
        XCTAssertNotNil(f.take(.recording) {})
        f.release(stale)
        XCTAssertEqual(f.holder, .recording)
        XCTAssertEqual(applied, [.voice, nil, .voice, .recording])
    }
}
