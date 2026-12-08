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
                      active: FakeActive = FakeActive()) -> AttachmentSender {
        AttachmentSender(core: CoreService(device: device, runner: DirectRunner()),
                         preparePhoto: preparations.prepare, probeVideo: videos.probe, prepareVideo: videos.prepare,
                         isActive: active.read, background: { _, _ in {} },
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
}

/// The fraction a test gives as an album's progress.
@MainActor
private final class Fraction {
    var value = 0.0
}
