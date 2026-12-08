import XCTest
@testable import Barking
@testable import BarkingKit

/// A sent album whose video still compresses asks iOS 26 to let the
/// compression carry on in the background (plan, Decisions "background";
/// pre-flight F16, F24, F31, F32).
@MainActor
final class ContinuedCompressionTests: XCTestCase {
    private func make(_ device: FakeDevice, _ submit: FakeSubmit, videos: FakeVideos = FakeVideos(),
                      preparations: FakePreparations = FakePreparations(),
                      active: FakeActive = FakeActive(),
                      background: FakeBackground = FakeBackground()) -> AttachmentSender {
        AttachmentSender(core: CoreService(device: device, runner: DirectRunner()),
                         preparePhoto: preparations.prepare, probeVideo: videos.probe, prepareVideo: videos.prepare,
                         isActive: active.read, background: background.begin,
                         continued: ContinuedCompression(submit: submit.submit))
    }

    private func album(_ ids: [UUID], kinds: [AttachmentKind]) -> PendingAlbum {
        PendingAlbum(id: UUID(), contact: "b",
                     items: zip(ids, kinds).map { id, kind in
                         PreviewItem(id: id, kind: kind, size: CGSize(width: 40, height: 30), source: nil,
                                     state: .preparing(progress: nil))
                     },
                     caption: "", replyTo: nil, ttlSecs: nil)
    }

    private func photo(_ name: String) -> PreviewSource {
        .file(FileManager.default.temporaryDirectory.appending(path: "\(name).jpg"))
    }

    /// Photos alone ask nothing; a video still compressing asks once,
    /// under an identifier the app's Info.plist permits.
    func testSubmittedOnlyForCompressingVideo() async {
        let submit = FakeSubmit()
        let preparations = FakePreparations(held: true)
        let videos = FakeVideos(held: true)
        let sender = make(FakeDevice(), submit, videos: videos, preparations: preparations)
        let photos = [UUID(), UUID()]
        sender.enqueue(photo("a"), id: photos[0], size: .zero)
        sender.enqueue(photo("b"), id: photos[1], size: .zero)
        sender.send(album(photos, kinds: [.photo, .photo]))
        XCTAssertTrue(submit.identifiers.isEmpty, "photos only")

        let movie = UUID()
        let still = UUID()
        sender.enqueue(FakeVideos.movie("v"), id: movie, size: .zero)
        sender.enqueue(photo("c"), id: still, size: .zero)
        await poll { videos.running == 1 }
        let sent = album([still, movie], kinds: [.photo, .video])
        sender.send(sent)
        XCTAssertEqual(submit.identifiers, ["com.nakocorp.barking.compress.\(sent.id.uuidString)"])
        XCTAssertEqual(submit.titles, ["Preparing a video"])
        XCTAssertTrue(submit.identifiers[0].hasPrefix("com.nakocorp.barking.compress."))
        XCTAssertEqual(submit.tasks.first?.progress.totalUnitCount, 100)
        videos.releaseAll()
        preparations.releaseAll()
        await sender.settle()
        XCTAssertEqual(submit.identifiers.count, 1)
    }

    /// The album's compression progress shows in the system's, every tick.
    func testProgressMirrored() async {
        let submit = FakeSubmit()
        let continued = ContinuedCompression(submit: submit.submit)
        let album = UUID()
        let fraction = Fraction()
        continued.begin(album: album, progress: { fraction.value }, onExpiry: {})
        guard let task = submit.tasks.first else { return XCTFail("not launched") }
        XCTAssertEqual(task.progress.totalUnitCount, 100)
        XCTAssertEqual(task.progress.completedUnitCount, 0)
        fraction.value = 0.42
        await poll { task.progress.completedUnitCount == 42 }
        XCTAssertEqual(task.progress.completedUnitCount, 42)
        XCTAssertEqual(task.subtitles.last, 0.42.formatted(.percent.precision(.fractionLength(0))))
        // The system's progress never goes back (an interrupted video
        // starts again at 0).
        fraction.value = 0.1
        try? await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(task.progress.completedUnitCount, 42, "never lowered")
        XCTAssertEqual(task.subtitles.count, 1)
        continued.end(album: album, success: true)
        fraction.value = 0.9
        try? await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(task.progress.completedUnitCount, 42, "no tick once ended")
    }

    /// The task ends once its album is in the core, a success; dropped,
    /// a failure.
    func testCompletedOnHandOver() async {
        let d = FakeDevice()
        let submit = FakeSubmit()
        let videos = FakeVideos(held: true)
        let sender = make(d, submit, videos: videos)
        let movie = UUID()
        sender.enqueue(FakeVideos.movie("h"), id: movie, size: .zero)
        await poll { videos.running == 1 }
        sender.send(album([movie], kinds: [.video]))
        XCTAssertEqual(submit.tasks.first?.completions, [])
        videos.releaseAll()
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertEqual(submit.tasks.first?.completions, [true])

        let videos2 = FakeVideos(held: true)
        let submit2 = FakeSubmit()
        let sender2 = make(FakeDevice(), submit2, videos: videos2)
        let other = UUID()
        sender2.enqueue(FakeVideos.movie("d"), id: other, size: .zero)
        await poll { videos2.running == 1 }
        let dropped = album([other], kinds: [.video])
        sender2.send(dropped)
        sender2.cancel(album: dropped.id)
        await sender2.settle()
        XCTAssertEqual(submit2.tasks.first?.completions, [false])
    }

    /// iOS takes the continued time back: the compression is interrupted,
    /// never failed, and starts again when the app is active.
    func testExpiryInterrupts() async {
        let d = FakeDevice()
        let submit = FakeSubmit()
        let videos = FakeVideos(held: true)
        videos.progress = [0.5]
        let active = FakeActive()
        let sender = make(d, submit, videos: videos, active: active)
        let movie = UUID()
        sender.enqueue(FakeVideos.movie("x"), id: movie, size: .zero)
        await poll { sender.state(of: movie) == .preparing(progress: 0.5) }
        sender.send(album([movie], kinds: [.video]))
        guard let task = submit.tasks.first else { return XCTFail("not launched") }
        active.value = false
        task.expirationHandler?()
        await sender.settle()
        XCTAssertEqual(videos.cancelled, 1)
        XCTAssertEqual(sender.state(of: movie), .preparing(progress: 0))
        XCTAssertEqual(task.completions, [false])
        XCTAssertTrue(d.attachmentSends.isEmpty)
        XCTAssertNil(sender.failure(for: "b"))
        active.value = true
        videos.releaseAll()
        sender.resumeInterrupted()
        await sender.settle()
        XCTAssertEqual(videos.started, ["x.mov", "x.mov"])
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertEqual(task.completions, [false], "completed once")
    }

    /// iOS refusing the request changes nothing to the send.
    func testSubmitRefusedIsHarmless() async {
        let d = FakeDevice()
        let submit = FakeSubmit()
        submit.refusing = true
        let videos = FakeVideos(held: true)
        let sender = make(d, submit, videos: videos)
        let movie = UUID()
        sender.enqueue(FakeVideos.movie("n"), id: movie, size: .zero)
        await poll { videos.running == 1 }
        sender.send(album([movie], kinds: [.video]))
        XCTAssertEqual(submit.identifiers.count, 1)
        videos.releaseAll()
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertNil(sender.failure(for: "b"))
    }

    /// iOS launches the task after its album ended: it is completed at
    /// once, a failure, and only once.
    func testLateLaunchCompletedAtOnce() {
        let submit = FakeSubmit()
        submit.deferred = true
        let continued = ContinuedCompression(submit: submit.submit)
        let album = UUID()
        continued.begin(album: album, progress: { 0.5 }, onExpiry: { XCTFail("no expiry") })
        XCTAssertTrue(submit.tasks.isEmpty, "not launched yet")
        continued.end(album: album, success: true)
        let late = submit.launchDeferred()
        XCTAssertEqual(late?.completions, [false])
        XCTAssertNil(late?.expirationHandler)
        continued.end(album: album, success: true)
        XCTAssertEqual(late?.completions, [false], "completed once")
    }

    /// While the continued task carries the compression, the UIKit
    /// background task's expiry only ends that task: the compression goes
    /// on. Without one (refused), it still interrupts.
    func testCompressTaskExpiryLeavesACarriedCompression() async {
        let submit = FakeSubmit()
        let videos = FakeVideos(held: true)
        let active = FakeActive()
        let background = FakeBackground()
        let sender = make(FakeDevice(), submit, videos: videos, active: active, background: background)
        let movie = UUID()
        sender.enqueue(FakeVideos.movie("k"), id: movie, size: .zero)
        await poll { videos.running == 1 }
        sender.send(album([movie], kinds: [.video]))
        XCTAssertEqual(background.names, ["compress-video", "send-attachments"])
        active.value = false
        background.expiries[0]()
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(videos.running, 1, "still compressing")
        XCTAssertEqual(videos.cancelled, 0)
        XCTAssertEqual(background.ended, 1, "the UIKit task ended")
        XCTAssertEqual(submit.tasks.first?.completions, [])
        videos.releaseAll()
        await sender.settle()
        XCTAssertEqual(videos.started, ["k.mov"])
        XCTAssertEqual(submit.tasks.first?.completions, [true])

        let refused = FakeSubmit()
        refused.refusing = true
        let videos2 = FakeVideos(held: true)
        let active2 = FakeActive()
        let background2 = FakeBackground()
        let sender2 = make(FakeDevice(), refused, videos: videos2, active: active2, background: background2)
        let other = UUID()
        sender2.enqueue(FakeVideos.movie("r"), id: other, size: .zero)
        await poll { videos2.running == 1 }
        sender2.send(album([other], kinds: [.video]))
        active2.value = false
        background2.expiries[0]()
        await poll { videos2.cancelled == 1 }
        XCTAssertEqual(videos2.cancelled, 1, "interrupted as before")
        await poll { sender2.state(of: other) == .preparing(progress: 0) }
        XCTAssertEqual(sender2.state(of: other), .preparing(progress: 0))
        sender2.cancel(album: sender2.pending(for: "b")[0].id)
        await sender2.settle()
    }

    /// The continued task ends while the app is active (the user stopped
    /// it in the system's UI): the compression carries on in the
    /// foreground, not restarted.
    func testExpiryWhileActiveKeepsCompressing() async {
        let d = FakeDevice()
        let submit = FakeSubmit()
        let videos = FakeVideos(held: true)
        let sender = make(d, submit, videos: videos)
        let movie = UUID()
        sender.enqueue(FakeVideos.movie("f"), id: movie, size: .zero)
        await poll { videos.running == 1 }
        sender.send(album([movie], kinds: [.video]))
        guard let task = submit.tasks.first else { return XCTFail("not launched") }
        task.expirationHandler?()
        XCTAssertEqual(task.completions, [false])
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(videos.cancelled, 0)
        XCTAssertEqual(videos.running, 1)
        videos.releaseAll()
        await sender.settle()
        XCTAssertEqual(videos.started, ["f.mov"], "never restarted")
        XCTAssertEqual(d.attachmentSends.count, 1)
    }

    /// The system's percent agrees with the bubble's: rounded down, so it
    /// never says 100 % before the compression is done (final review M1).
    func testProgressRoundsDown() async {
        let submit = FakeSubmit()
        let continued = ContinuedCompression(submit: submit.submit)
        let album = UUID()
        let fraction = Fraction()
        fraction.value = 0.996
        continued.begin(album: album, progress: { fraction.value }, onExpiry: {})
        guard let task = submit.tasks.first else { return XCTFail("not launched") }
        XCTAssertEqual(task.progress.completedUnitCount, 99, "never 100 early")
        XCTAssertEqual(task.subtitles.last, DurationText.percent(0.996, locale: .current))
        continued.end(album: album, success: true)

        let other = UUID()
        let exact = Fraction()
        exact.value = 0.29
        continued.begin(album: other, progress: { exact.value }, onExpiry: {})
        XCTAssertEqual(submit.tasks.last?.progress.completedUnitCount, 29, "0.29 × 100 is not 28")
        continued.end(album: other, success: true)
    }

    /// The album's progress is the bubble's: its videos weighted by their
    /// duration (final review M1).
    func testProgressWeightedByDuration() async {
        let submit = FakeSubmit()
        let videos = FakeVideos(held: true)
        videos.progress = [0.5]
        let sender = make(FakeDevice(), submit, videos: videos)
        let short = UUID()
        let long = UUID()
        videos.durationMs = 1000
        sender.enqueue(FakeVideos.movie("s1"), id: short, size: .zero)
        await poll { sender.probe(of: short) != nil }
        videos.durationMs = 3000
        sender.enqueue(FakeVideos.movie("l3"), id: long, size: .zero)
        await poll { sender.probe(of: long) != nil && sender.state(of: short) == .preparing(progress: 0.5) }
        XCTAssertEqual(sender.state(of: long), .preparing(progress: 0), "one video at a time")
        sender.send(album([short, long], kinds: [.video, .video]))
        guard let task = submit.tasks.first else { return XCTFail("not launched") }
        // (1 s × 0.5 + 3 s × 0) / 4 s, not (0.5 + 0) / 2.
        XCTAssertEqual(task.progress.completedUnitCount, 12)
        guard let pending = sender.pending(for: "b").first,
              case .preparing(let shown?) = AlbumPhase.preparing(pending.items.map(ConversationModel.localItem))
        else { return XCTFail("no bubble progress") }
        XCTAssertEqual(task.subtitles.last, DurationText.percent(shown, locale: .current))
        videos.releaseAll()
        await sender.settle()
    }
}

/// The fraction a test gives as an album's progress.
@MainActor
private final class Fraction {
    var value = 0.0
}
