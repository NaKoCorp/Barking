import XCTest
@testable import Barking
@testable import BarkingKit

/// The app-level sender (plan, Decisions "preparation runs in the app";
/// Review Focus 3): one preparation queue, an album sent once its photos
/// are ready, inside a background task, whoever asked.
@MainActor
final class AttachmentSenderTests: XCTestCase {
    private func source(_ name: String) -> PreviewSource {
        .file(FileManager.default.temporaryDirectory.appending(path: "\(name).jpg"))
    }

    private func make(_ device: FakeDevice = FakeDevice(), _ preparations: FakePreparations,
                      videos: FakeVideos = FakeVideos(), files: FakeFiles = FakeFiles(),
                      active: FakeActive = FakeActive(), background: FakeBackground? = nil) -> AttachmentSender {
        let core = CoreService(device: device, runner: DirectRunner())
        guard let background else {
            return AttachmentSender(core: core, preparePhoto: preparations.prepare, probeVideo: videos.probe,
                                    prepareVideo: videos.prepare, prepareFile: files.prepare, isActive: active.read,
                                    background: { _, _ in {} }, continued: ContinuedCompression(submit: { _, _, _ in }))
        }
        return AttachmentSender(core: core, preparePhoto: preparations.prepare, probeVideo: videos.probe,
                                prepareVideo: videos.prepare, prepareFile: files.prepare, isActive: active.read,
                                background: background.begin, continued: ContinuedCompression(submit: { _, _, _ in }))
    }

    private func album(_ ids: [UUID], kinds: [AttachmentKind]? = nil, caption: String = "", replyTo: Int64? = nil,
                       ttlSecs: UInt32? = nil) -> PendingAlbum {
        let kinds = kinds ?? ids.map { _ in .photo }
        return PendingAlbum(id: UUID(), contact: "b",
                            items: zip(ids, kinds).map { id, kind in
                                PreviewItem(id: id, kind: kind, size: CGSize(width: 40, height: 30), source: nil,
                                            state: .preparing(progress: nil))
                            },
                            caption: caption, replyTo: replyTo, ttlSecs: ttlSecs)
    }

    /// Sent while its photos are still prepared: the core gets the album
    /// once all are ready, in the order chosen, with what goes with it.
    func testAlbumSentOnceEveryPhotoIsReady() async {
        let d = FakeDevice()
        let preparations = FakePreparations(held: true)
        let sender = make(d, preparations)
        let ids = (0..<3).map { _ in UUID() }
        for (id, name) in zip(ids, ["a", "b", "c"]) { sender.enqueue(source(name), id: id, size: .zero) }
        sender.send(album(ids, caption: "Plage", replyTo: 7, ttlSecs: 3600))
        XCTAssertEqual(sender.pending(for: "b").count, 1)
        preparations.release("c.jpg")
        preparations.release("a.jpg")
        await poll {
            sender.state(of: ids[0]) != .preparing(progress: nil) && sender.state(of: ids[2]) != .preparing(progress: nil)
        }
        XCTAssertTrue(d.attachmentSends.isEmpty, "b is still prepared")
        preparations.release("b.jpg")
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
        let send = d.attachmentSends[0]
        XCTAssertEqual(send.items.map { URL(fileURLWithPath: $0.path).lastPathComponent },
                       ["prepared-a.jpg.jpg", "prepared-b.jpg.jpg", "prepared-c.jpg.jpg"])
        XCTAssertEqual(send.contacts, ["b"])
        XCTAssertEqual(send.caption, "Plage")
        XCTAssertEqual(send.replyTo, 7)
        XCTAssertEqual(send.ttlSecs, 3600)
        XCTAssertTrue(sender.pending(for: "b").isEmpty, "the core's row replaces it")
    }

    /// The conversation that sent it may go: the send does not.
    func testSendGoesOnAfterTheConversationLeaves() async {
        let d = FakeDevice()
        let preparations = FakePreparations(held: true)
        let sender = make(d, preparations)
        var model: ConversationModel? = ConversationModel(contact: "b", core: CoreService(device: d, runner: DirectRunner()),
                                                          sender: sender)
        weak var gone = model
        let preview = SendPreviewModel(sender: sender)
        preview.add([.image(FileManager.default.temporaryDirectory.appending(path: "left.jpg"))])
        XCTAssertEqual(model?.sendAlbum(preview), true)
        model = nil
        XCTAssertNil(gone)
        preparations.releaseAll()
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
    }

    func testEveryPhotoFailingSendsNothing() async {
        let d = FakeDevice()
        let preparations = FakePreparations()
        preparations.failing = ["a.jpg", "b.jpg"]
        let background = FakeBackground()
        let sender = make(d, preparations, background: background)
        let ids = [UUID(), UUID()]
        sender.enqueue(source("a"), id: ids[0], size: .zero)
        sender.enqueue(source("b"), id: ids[1], size: .zero)
        sender.send(album(ids))
        await sender.settle()
        XCTAssertTrue(d.attachmentSends.isEmpty)
        XCTAssertEqual(sender.failure(for: "b"), .notPrepared(.unreadable(.photo)))
        XCTAssertTrue(sender.pending(for: "b").isEmpty)
        XCTAssertEqual(background.begun, 1)
        XCTAssertEqual(background.ended, 1, "the dropped album ends its background task")
    }

    /// An erase: what runs is waited for and leaves nothing, what waits
    /// never starts, and nothing starts after.
    func testStopWaitsAndLeavesNothing() async throws {
        let d = FakeDevice()
        let preparations = FakePreparations(held: true, writes: true)
        let sender = make(d, preparations)
        let ids = (0..<3).map { _ in UUID() }
        let names = ["stop-a", "stop-b", "stop-c"]
        for (id, name) in zip(ids, names) { sender.enqueue(source(name), id: id, size: .zero) }
        sender.send(album(ids))
        await poll { preparations.running == 2 }
        // Through the router, as an erase does.
        let router = AppRouter(start: .onboarding)
        router.sender = sender
        var stopped = false
        let stopping = Task { await router.stopPreparing(); stopped = true }
        try await Task.sleep(for: .seconds(0.2))
        XCTAssertFalse(stopped, "two are still written")
        preparations.releaseAll()
        await stopping.value
        XCTAssertEqual(preparations.started.count, 2)
        for name in names {
            XCTAssertFalse(FileManager.default.fileExists(atPath: FakePreparations.output("\(name).jpg").path), name)
        }
        sender.enqueue(source("stop-d"), id: UUID(), size: .zero)
        XCTAssertEqual(preparations.started.count, 2)
        XCTAssertTrue(d.attachmentSends.isEmpty)
    }

    /// Two preparations at most, file and camera sources together.
    func testAtMostTwoPreparationsAtOnce() async {
        let preparations = FakePreparations(held: true)
        let sender = make(FakeDevice(), preparations)
        let ids = (0..<4).map { _ in UUID() }
        sender.enqueue(.camera(cameraShot(), metadata: nil), id: ids[0], size: .zero)
        sender.enqueue(source("a"), id: ids[1], size: .zero)
        sender.enqueue(source("b"), id: ids[2], size: .zero)
        sender.enqueue(source("c"), id: ids[3], size: .zero)
        await poll { preparations.running == 2 }
        try? await Task.sleep(for: .milliseconds(50))
        // The first two of the queue; side by side, either may begin first.
        XCTAssertEqual(preparations.started.sorted(), ["a.jpg", "camera"])
        preparations.release("camera")
        await poll { preparations.started.count == 3 }
        XCTAssertEqual(preparations.running, 2)
        preparations.releaseAll()
        await sender.settle()
        XCTAssertEqual(preparations.peak, 2)
        XCTAssertEqual(preparations.started.count, 4)
        for id in ids {
            guard case .ready? = sender.state(of: id) else { return XCTFail("\(id) not ready") }
        }
    }

    /// A camera photo still prepared when the sheet goes finishes anyway.
    func testCameraPhotoFinishesAfterTheSheetGoes() async {
        let preparations = FakePreparations(held: true)
        let sender = make(FakeDevice(), preparations)
        var preview: SendPreviewModel? = SendPreviewModel(sender: sender)
        preview?.add(camera: cameraShot(), metadata: nil)
        let id = preview?.items.first?.id
        weak var gone = preview
        preview = nil
        XCTAssertNil(gone)
        preparations.releaseAll()
        await sender.settle()
        guard let id, case .ready? = sender.state(of: id) else { return XCTFail("not prepared") }
    }

    func testThrowingPreparationMarksTheItemFailed() async {
        let preparations = FakePreparations()
        preparations.failing = ["a.jpg"]
        let sender = make(FakeDevice(), preparations)
        let id = UUID()
        sender.enqueue(source("a"), id: id, size: .zero)
        await sender.settle()
        XCTAssertEqual(sender.state(of: id), .failed(.unreadable(.photo)))
    }

    /// The core call runs inside the background task: begun before, ended after.
    func testSendRunsInABackgroundTask() async {
        let d = FakeDevice()
        let preparations = FakePreparations()
        let background = FakeBackground()
        background.atBegin = { d.attachmentSends.count }
        background.atEnd = { d.attachmentSends.count }
        let sender = make(d, preparations, background: background)
        let id = UUID()
        sender.enqueue(source("a"), id: id, size: .zero)
        sender.send(album([id]))
        await sender.settle()
        XCTAssertEqual(background.begun, 1)
        XCTAssertEqual(background.ended, 1)
        XCTAssertEqual(background.readAtBegin, [0], "begun before the core call")
        XCTAssertEqual(background.readAtEnd, [1], "ended after it")
    }

    /// The album's background time ran out while its items were prepared
    /// (iOS ended that task): the core call begins a fresh one.
    func testExpiredSendTaskBegunAgainForTheCoreCall() async {
        let d = FakeDevice()
        let preparations = FakePreparations(held: true)
        let background = FakeBackground()
        background.atBegin = { d.attachmentSends.count }
        background.atEnd = { d.attachmentSends.count }
        let sender = make(d, preparations, background: background)
        let id = UUID()
        sender.enqueue(source("x"), id: id, size: .zero)
        sender.send(album([id]))
        XCTAssertEqual(background.begun, 1)
        background.expiries[0]()
        preparations.releaseAll()
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertEqual(background.names, ["send-attachments", "send-attachments"])
        XCTAssertEqual(background.readAtBegin, [0, 0], "begun again before the core call")
        XCTAssertEqual(background.readAtEnd, [1], "the fresh one ended after it; iOS ended the first")
    }

    /// The picked copy in the preparation folder goes once prepared, both
    /// when it worked and when it failed; a file elsewhere stays.
    func testPickedCopyRemovedAfterPreparation() async throws {
        let original = FileManager.default.temporaryDirectory.appending(path: "orig-\(UUID().uuidString).jpg")
        try Data([1, 2, 3]).write(to: original)
        addTeardownBlock { try? FileManager.default.removeItem(at: original) }
        let good = try PickedImage.copy(original, into: try SharedPaths.preparing)
        let bad = try PickedImage.copy(original, into: try SharedPaths.preparing)
        XCTAssertTrue(PickedImage.isCopy(good))
        XCTAssertFalse(PickedImage.isCopy(original))
        let preparations = FakePreparations()
        preparations.failing = [bad.lastPathComponent]
        let sender = make(FakeDevice(), preparations)
        sender.enqueue(.file(good), id: UUID(), size: .zero)
        sender.enqueue(.file(bad), id: UUID(), size: .zero)
        sender.enqueue(.file(original), id: UUID(), size: .zero)
        await sender.settle()
        XCTAssertFalse(FileManager.default.fileExists(atPath: good.path), "after success")
        XCTAssertFalse(FileManager.default.fileExists(atPath: bad.path), "after failure")
        XCTAssertTrue(FileManager.default.fileExists(atPath: original.path), "not ours")
    }

    /// The core refuses the album: its prepared files go, the background
    /// task ends, and the conversation says it was not sent.
    func testCoreRefusalIsSaid() async {
        let d = FakeDevice()
        d.sendError = BarkingError.Locked
        let preparations = FakePreparations(writes: true)
        let background = FakeBackground()
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: preparations.prepare, background: background.begin)
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        let name = "refused-\(UUID().uuidString)"
        let id = UUID()
        sender.enqueue(source(name), id: id, size: .zero)
        sender.send(album([id]))
        await sender.settle()
        XCTAssertFalse(FileManager.default.fileExists(atPath: FakePreparations.output("\(name).jpg").path))
        XCTAssertEqual(background.ended, 1)
        XCTAssertTrue(sender.pending(for: "b").isEmpty)
        await poll { m.sendError != nil }
        XCTAssertEqual(m.sendError, "Not sent. Try again in a moment.")
    }

    /// Discarded while waiting: it never starts, and its picked copy goes.
    func testDiscardQueuedNeverStarts() async throws {
        let preparations = FakePreparations(held: true, writes: true)
        let sender = make(FakeDevice(), preparations)
        sender.enqueue(source("q1-\(UUID().uuidString)"), id: UUID(), size: .zero)
        sender.enqueue(source("q2-\(UUID().uuidString)"), id: UUID(), size: .zero)
        let original = FileManager.default.temporaryDirectory.appending(path: "orig-\(UUID().uuidString).jpg")
        try Data([1]).write(to: original)
        addTeardownBlock { try? FileManager.default.removeItem(at: original) }
        let copy = try PickedImage.copy(original, into: try SharedPaths.preparing)
        let id = UUID()
        sender.enqueue(.file(copy), id: id, size: .zero)
        sender.discard(id)
        XCTAssertNil(sender.state(of: id))
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.path), "its picked copy")
        preparations.releaseAll()
        await sender.settle()
        XCTAssertFalse(preparations.started.contains(copy.lastPathComponent), "never started")
        XCTAssertFalse(FileManager.default.fileExists(atPath: FakePreparations.output(copy.lastPathComponent).path))
    }

    /// Discarded while it runs: its output is removed when it ends.
    func testDiscardRunningRemovesItsOutput() async {
        let preparations = FakePreparations(held: true, writes: true)
        let sender = make(FakeDevice(), preparations)
        let name = "run-\(UUID().uuidString)"
        let id = UUID()
        sender.enqueue(source(name), id: id, size: .zero)
        await poll { preparations.running == 1 }
        sender.discard(id)
        preparations.releaseAll()
        await sender.settle()
        XCTAssertNil(sender.state(of: id))
        XCTAssertFalse(FileManager.default.fileExists(atPath: FakePreparations.output("\(name).jpg").path))
    }

    /// Discarded once ready: its prepared file is removed at once.
    func testDiscardReadyRemovesItsFile() async {
        let preparations = FakePreparations(writes: true)
        let sender = make(FakeDevice(), preparations)
        let name = "ready-\(UUID().uuidString)"
        let id = UUID()
        sender.enqueue(source(name), id: id, size: .zero)
        await sender.settle()
        let output = FakePreparations.output("\(name).jpg")
        XCTAssertTrue(FileManager.default.fileExists(atPath: output.path))
        sender.discard(id)
        XCTAssertNil(sender.state(of: id))
        XCTAssertFalse(FileManager.default.fileExists(atPath: output.path))
    }

    // MARK: Videos

    /// One compression at a time app-wide, while photos keep their two.
    func testOneVideoAtATimePhotosAlongside() async {
        let preparations = FakePreparations(held: true)
        let videos = FakeVideos(held: true)
        let sender = make(FakeDevice(), preparations, videos: videos)
        let movies = [UUID(), UUID()]
        let photos = [UUID(), UUID(), UUID()]
        sender.enqueue(FakeVideos.movie("v1"), id: movies[0], size: .zero)
        sender.enqueue(FakeVideos.movie("v2"), id: movies[1], size: .zero)
        for (id, name) in zip(photos, ["a", "b", "c"]) { sender.enqueue(source(name), id: id, size: .zero) }
        await poll { videos.running == 1 && preparations.running == 2 }
        try? await Task.sleep(for: .milliseconds(50))
        // The two probes run at once: the first to return takes the lane
        // (the cause of the old flake, which expected v1 every time).
        XCTAssertEqual(videos.started.count, 1)
        let first = videos.started.first == "v2.mov" ? 1 : 0
        XCTAssertEqual(preparations.running, 2)
        XCTAssertEqual(sender.state(of: movies[1 - first]), .preparing(progress: 0), "waits in the video lane")
        videos.releaseAll()
        preparations.releaseAll()
        await sender.settle()
        XCTAssertEqual(videos.peak, 1)
        XCTAssertEqual(preparations.peak, 2)
        XCTAssertEqual(Set(videos.started), ["v1.mov", "v2.mov"])
        XCTAssertEqual(videos.started.count, 2)
        for id in movies + photos {
            guard case .ready? = sender.state(of: id) else { return XCTFail("\(id) not ready") }
        }
        guard case .ready(let item)? = sender.state(of: movies[0]) else { return XCTFail("not ready") }
        XCTAssertEqual(item.kind, .video)
        XCTAssertEqual(sender.probe(of: movies[0])?.durationMs, 3000)
    }

    func testProgressPublished() async {
        let videos = FakeVideos(held: true)
        videos.progress = [0.3]
        let sender = make(FakeDevice(), FakePreparations(), videos: videos)
        let id = UUID()
        sender.enqueue(FakeVideos.movie("p"), id: id, size: .zero)
        await poll { sender.state(of: id) == .preparing(progress: 0.3) }
        XCTAssertEqual(sender.state(of: id), .preparing(progress: 0.3))
        videos.releaseAll()
        await sender.settle()
        guard case .ready? = sender.state(of: id) else { return XCTFail("not ready") }
    }

    /// Over 200 MiB by its estimate: refused at once, never compressed, its
    /// copy removed; an album holding it goes with the others, in order.
    func testTooLargeRefusedWithoutCompression() async throws {
        let d = FakeDevice()
        let videos = FakeVideos()
        let background = FakeBackground()
        let sender = make(d, FakePreparations(), videos: videos, background: background)
        let original = FileManager.default.temporaryDirectory.appending(path: "orig-\(UUID().uuidString).mov")
        try Data([1, 2, 3]).write(to: original)
        addTeardownBlock { try? FileManager.default.removeItem(at: original) }
        let copy = try PickedImage.copy(original, into: try SharedPaths.preparing)
        videos.tooLarge = [copy.lastPathComponent]
        let ids = [UUID(), UUID(), UUID()]
        sender.enqueue(source("first"), id: ids[0], size: .zero)
        sender.enqueue(.movie(copy), id: ids[1], size: .zero)
        sender.enqueue(source("last"), id: ids[2], size: .zero)
        await sender.settle()
        XCTAssertEqual(sender.state(of: ids[1]), .failed(.tooLarge(.video)))
        XCTAssertEqual(sender.probe(of: ids[1])?.tooLarge, true)
        XCTAssertTrue(videos.started.isEmpty, "never compressed")
        XCTAssertEqual(background.begun, 0, "no compression, no background task")
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.path), "its picked copy")
        sender.send(album(ids, kinds: [.photo, .video, .photo]))
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertEqual(d.attachmentSends.first?.items.map { URL(fileURLWithPath: $0.path).lastPathComponent },
                       ["prepared-first.jpg.jpg", "prepared-last.jpg.jpg"])
        XCTAssertNil(sender.failure(for: "b"))
    }

    /// A probe that cannot read the movie marks it failed as a video.
    func testUnreadableProbeFails() async {
        let videos = FakeVideos()
        videos.unreadable = ["bad.mov"]
        let sender = make(FakeDevice(), FakePreparations(), videos: videos)
        let id = UUID()
        sender.enqueue(FakeVideos.movie("bad"), id: id, size: .zero)
        await sender.settle()
        XCTAssertEqual(sender.state(of: id), .failed(.unreadable(.video)))
        XCTAssertNil(sender.probe(of: id))
        XCTAssertTrue(videos.started.isEmpty)
    }

    /// The compression's own refusals say why.
    func testCompressionRefusalsMapToTheirReasons() async {
        let videos = FakeVideos()
        videos.failures = ["big.mov": [VideoPreparationError.tooLarge], "full.mov": [VideoPreparationError.noSpace],
                           "odd.mov": [VideoPreparationError.writeFailed]]
        let sender = make(FakeDevice(), FakePreparations(), videos: videos)
        let ids = [UUID(), UUID(), UUID()]
        for (id, name) in zip(ids, ["big", "full", "odd"]) { sender.enqueue(FakeVideos.movie(name), id: id, size: .zero) }
        await sender.settle()
        XCTAssertEqual(ids.map { sender.state(of: $0) },
                       [.failed(.tooLarge(.video)), .failed(.noSpace(.video)), .failed(.unreadable(.video))])
    }

    /// iOS took the encoder back: never failed, back at the front at 0,
    /// and not tried again before the app is active.
    func testInterruptedResumesOnActive() async {
        let d = FakeDevice()
        let videos = FakeVideos()
        let active = FakeActive()
        active.value = false
        videos.failures = ["i.mov": [VideoPreparationError.interrupted]]
        let background = FakeBackground()
        let sender = make(d, FakePreparations(), videos: videos, active: active, background: background)
        let id = UUID()
        sender.enqueue(FakeVideos.movie("i"), id: id, size: .zero)
        sender.send(album([id], kinds: [.video]))
        await sender.settle()
        XCTAssertEqual(sender.state(of: id), .preparing(progress: 0))
        XCTAssertEqual(videos.activeSeen, [false], "the sender's flag reaches the compression")
        try? await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(videos.started, ["i.mov"], "paused until the app is active")
        XCTAssertTrue(d.attachmentSends.isEmpty)
        XCTAssertNil(sender.failure(for: "b"))
        XCTAssertEqual(sender.pending(for: "b").count, 1, "the album waits")
        active.value = true
        sender.resumeInterrupted()
        await sender.settle()
        XCTAssertEqual(videos.started, ["i.mov", "i.mov"])
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertEqual(d.attachmentSends.first?.items.first?.kind, .video)
        XCTAssertEqual(background.begun, background.ended, "every background task ended")
    }

    /// Interrupted while the app is active, no `didBecomeActive` comes to
    /// start it again: it starts again on its own, after a moment.
    func testInterruptedWhileActiveRestarts() async {
        let d = FakeDevice()
        let videos = FakeVideos()
        videos.failures = ["r.mov": [VideoPreparationError.interrupted]]
        let background = FakeBackground()
        let sender = make(d, FakePreparations(), videos: videos, background: background)
        sender.restartDelay = .milliseconds(10)
        let id = UUID()
        sender.enqueue(FakeVideos.movie("r"), id: id, size: .zero)
        sender.send(album([id], kinds: [.video]))
        await sender.settle()
        XCTAssertEqual(videos.started, ["r.mov", "r.mov"])
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertEqual(background.begun, background.ended)
    }

    /// The app goes inactive before the restart's pause is over: nothing
    /// starts in the background; the return to the foreground starts it.
    func testRestartWaitsWhenTheAppWentInactive() async throws {
        let d = FakeDevice()
        let videos = FakeVideos()
        videos.failures = ["w.mov": [VideoPreparationError.interrupted]]
        let active = FakeActive()
        let sender = make(d, FakePreparations(), videos: videos, active: active)
        // Long enough that the app is inactive before it is over, however
        // slow the machine; the wait below outlasts it.
        sender.restartDelay = .seconds(1)
        let id = UUID()
        sender.enqueue(FakeVideos.movie("w"), id: id, size: .zero)
        sender.send(album([id], kinds: [.video]))
        for _ in 0..<200 where videos.started.isEmpty { try await Task.sleep(for: .milliseconds(5)) }
        active.value = false
        try await Task.sleep(for: .milliseconds(1400))
        XCTAssertEqual(videos.started, ["w.mov"], "no restart while inactive")
        active.value = true
        sender.resumeInterrupted()
        await sender.settle()
        XCTAssertEqual(videos.started, ["w.mov", "w.mov"])
        XCTAssertEqual(d.attachmentSends.count, 1)
    }

    /// Interrupted over and over while active: three restarts, then the
    /// video fails as unreadable, said by the conversation; never stuck.
    func testInterruptedRepeatedlyWhileActiveFails() async {
        let d = FakeDevice()
        let videos = FakeVideos()
        videos.failures = ["s.mov": Array(repeating: VideoPreparationError.interrupted, count: 4)]
        let background = FakeBackground()
        let sender = make(d, FakePreparations(), videos: videos, background: background)
        sender.restartDelay = .milliseconds(10)
        let id = UUID()
        sender.enqueue(FakeVideos.movie("s"), id: id, size: .zero)
        sender.send(album([id], kinds: [.video]))
        await sender.settle()
        XCTAssertEqual(videos.started.count, 4, "the first run and three restarts")
        XCTAssertTrue(d.attachmentSends.isEmpty)
        XCTAssertEqual(sender.failure(for: "b"), .notPrepared(.unreadable(.video)))
        XCTAssertNil(sender.state(of: id))
        XCTAssertTrue(sender.pending(for: "b").isEmpty)
        XCTAssertEqual(background.begun, background.ended)
    }

    /// iOS's expiry of the compression's background task interrupts it: it
    /// is cancelled and waits at 0, not discarded (F2).
    func testExpiryInterruptsNotFails() async {
        let videos = FakeVideos(held: true)
        let background = FakeBackground()
        // iOS takes the time back from an app in the background.
        let active = FakeActive()
        active.value = false
        let sender = make(FakeDevice(), FakePreparations(), videos: videos, active: active, background: background)
        let id = UUID()
        sender.enqueue(FakeVideos.movie("e"), id: id, size: .zero)
        await poll { videos.running == 1 }
        XCTAssertEqual(background.begun, 1, "held while it compresses")
        background.expiries[0]()
        await sender.settle()
        XCTAssertEqual(videos.cancelled, 1)
        XCTAssertEqual(sender.state(of: id), .preparing(progress: 0))
        XCTAssertEqual(background.ended, 1)
        videos.releaseAll()
        sender.resumeInterrupted()
        await sender.settle()
        XCTAssertEqual(videos.started, ["e.mov", "e.mov"])
        guard case .ready? = sender.state(of: id) else { return XCTFail("not ready") }
    }

    /// The default `isActive` follows the app's state, read off the main
    /// actor (F1).
    func testActiveFlagFollowsNotifications() async {
        let sender = AttachmentSender(core: CoreService(device: FakeDevice(), runner: DirectRunner()))
        let read = sender.isActive
        NotificationCenter.default.post(name: UIApplication.willResignActiveNotification, object: nil)
        let resigned = await readOffMain(read, until: false)
        XCTAssertFalse(resigned)
        NotificationCenter.default.post(name: UIApplication.didBecomeActiveNotification, object: nil)
        let back = await readOffMain(read, until: true)
        XCTAssertTrue(back)
    }

    /// `read` called on a detached task until it gives `expected` (3 s at most).
    private func readOffMain(_ read: @escaping @Sendable () -> Bool, until expected: Bool) async -> Bool {
        let deadline = Date().addingTimeInterval(3)
        var value = await Task.detached { read() }.value
        while value != expected, Date() < deadline {
            try? await Task.sleep(for: .milliseconds(5))
            value = await Task.detached { read() }.value
        }
        return value
    }

    /// Cancelled album: its compression stops, nothing goes to the core,
    /// nothing is said, and no background task is left.
    func testCancelAlbumStopsCompression() async {
        let d = FakeDevice()
        let videos = FakeVideos(held: true)
        let background = FakeBackground()
        let sender = make(d, FakePreparations(), videos: videos, background: background)
        let id = UUID()
        sender.enqueue(FakeVideos.movie("c"), id: id, size: .zero)
        let pending = album([id], kinds: [.video])
        sender.send(pending)
        await poll { videos.running == 1 }
        sender.cancel(album: pending.id)
        await sender.settle()
        XCTAssertEqual(videos.cancelled, 1)
        XCTAssertTrue(d.attachmentSends.isEmpty)
        XCTAssertNil(sender.failure(for: "b"))
        XCTAssertTrue(sender.pending(for: "b").isEmpty)
        XCTAssertNil(sender.state(of: id))
        XCTAssertEqual(background.begun, 2, "the album's and the compression's")
        XCTAssertEqual(background.names, ["send-attachments", "compress-video"])
        XCTAssertEqual(background.ended, 2)
        videos.releaseAll()
        sender.resumeInterrupted()
        await sender.settle()
        XCTAssertEqual(videos.started, ["c.mov"], "not started again")
    }

    /// A progress that comes after its video was discarded brings no
    /// state back.
    func testLateProgressAfterDiscardLeavesNothing() async {
        let videos = FakeVideos(held: true)
        let sender = make(FakeDevice(), FakePreparations(), videos: videos)
        let id = UUID()
        sender.enqueue(FakeVideos.movie("late"), id: id, size: .zero)
        await poll { videos.running == 1 }
        sender.discard(id)
        videos.report(0.5)
        await sender.settle()
        try? await Task.sleep(for: .milliseconds(20))
        XCTAssertNil(sender.state(of: id))
        XCTAssertNil(sender.probe(of: id))
    }

    /// A movie picked into the preparation folder, as the picker copies it.
    private func pickedMovie() throws -> URL {
        let original = FileManager.default.temporaryDirectory.appending(path: "orig-\(UUID().uuidString).mov")
        try Data([1, 2, 3]).write(to: original)
        addTeardownBlock { try? FileManager.default.removeItem(at: original) }
        let copy = try PickedImage.copy(original, into: try SharedPaths.preparing)
        addTeardownBlock { try? FileManager.default.removeItem(at: copy) }
        return copy
    }

    /// Its album cancelled while it compresses: its copy goes, and the next
    /// video starts.
    func testCancelRunningVideoRemovesCopyAndStartsNext() async throws {
        let videos = FakeVideos(held: true)
        let sender = make(FakeDevice(), FakePreparations(), videos: videos)
        let (first, next) = (try pickedMovie(), try pickedMovie())
        let ids = [UUID(), UUID()]
        sender.enqueue(.movie(first), id: ids[0], size: .zero)
        let pending = album([ids[0]], kinds: [.video])
        sender.send(pending)
        await poll { videos.started == [first.lastPathComponent] }
        // Queued behind the running one (probes end in any order).
        sender.enqueue(.movie(next), id: ids[1], size: .zero)
        await poll { sender.state(of: ids[1]) != nil }
        sender.cancel(album: pending.id)
        await poll { videos.started.count == 2 }
        XCTAssertEqual(videos.started, [first.lastPathComponent, next.lastPathComponent])
        XCTAssertFalse(FileManager.default.fileExists(atPath: first.path))
        XCTAssertNil(sender.state(of: ids[0]))
        videos.releaseAll()
        await sender.settle()
        guard case .ready? = sender.state(of: ids[1]) else { return XCTFail("the next one not ready") }
    }

    /// Discarded while it waits in the lane: its copy goes at once and it
    /// never starts.
    func testDiscardQueuedVideoRemovesCopy() async throws {
        let videos = FakeVideos(held: true)
        let sender = make(FakeDevice(), FakePreparations(), videos: videos)
        let (first, queued) = (try pickedMovie(), try pickedMovie())
        let ids = [UUID(), UUID()]
        sender.enqueue(.movie(first), id: ids[0], size: .zero)
        await poll { videos.running == 1 }
        // Queued behind the running one (probes end in any order).
        sender.enqueue(.movie(queued), id: ids[1], size: .zero)
        await poll { sender.probe(of: ids[1]) != nil }
        sender.discard(ids[1])
        XCTAssertFalse(FileManager.default.fileExists(atPath: queued.path))
        XCTAssertNil(sender.state(of: ids[1]))
        videos.releaseAll()
        await sender.settle()
        XCTAssertEqual(videos.started, [first.lastPathComponent])
    }

    /// Discarded while paused at the front after an interruption: its copy
    /// goes, and the video behind it starts.
    func testDiscardPausedVideoRemovesCopyAndStartsNext() async throws {
        let videos = FakeVideos()
        let active = FakeActive()
        active.value = false
        let sender = make(FakeDevice(), FakePreparations(), videos: videos, active: active)
        let (paused, next) = (try pickedMovie(), try pickedMovie())
        videos.failures = [paused.lastPathComponent: [VideoPreparationError.interrupted]]
        let ids = [UUID(), UUID()]
        sender.enqueue(.movie(paused), id: ids[0], size: .zero)
        await sender.settle()
        sender.enqueue(.movie(next), id: ids[1], size: .zero)
        await sender.settle()
        XCTAssertEqual(videos.started, [paused.lastPathComponent], "behind the paused one")
        sender.discard(ids[0])
        XCTAssertFalse(FileManager.default.fileExists(atPath: paused.path))
        await sender.settle()
        XCTAssertEqual(videos.started, [paused.lastPathComponent, next.lastPathComponent])
        guard case .ready? = sender.state(of: ids[1]) else { return XCTFail("the next one not ready") }
    }

    /// Discarded while its probe runs: its copy goes once the probe ends,
    /// and nothing is compressed.
    func testDiscardWhileProbingRemovesCopy() async throws {
        let videos = FakeVideos()
        videos.probesHeld = true
        let sender = make(FakeDevice(), FakePreparations(), videos: videos)
        let movie = try pickedMovie()
        let id = UUID()
        sender.enqueue(.movie(movie), id: id, size: .zero)
        sender.discard(id)
        videos.probesHeld = false
        await sender.settle()
        XCTAssertFalse(FileManager.default.fileExists(atPath: movie.path))
        XCTAssertNil(sender.state(of: id))
        XCTAssertNil(sender.probe(of: id))
        XCTAssertTrue(videos.started.isEmpty)
    }

    /// The conversation that sent it goes mid-compression: the album still
    /// reaches the core, as a video with its duration.
    func testLeavingConversationKeepsCompressing() async {
        let d = FakeDevice()
        let videos = FakeVideos(held: true)
        let sender = make(d, FakePreparations(), videos: videos)
        var model: ConversationModel? = ConversationModel(contact: "b", core: CoreService(device: d, runner: DirectRunner()),
                                                          sender: sender)
        await model?.onAppear()
        weak var gone: ConversationModel?
        gone = model
        let id = UUID()
        sender.enqueue(FakeVideos.movie("l"), id: id, size: .zero)
        sender.send(album([id], kinds: [.video]))
        await poll { videos.running == 1 && model?.items.contains { $0.preparing != nil } == true }
        model = nil
        XCTAssertNil(gone)
        videos.releaseAll()
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
        XCTAssertEqual(d.attachmentSends.first?.items.first?.kind, .video)
        XCTAssertEqual(d.attachmentSends.first?.items.first?.durationMs, 3000)
    }

    /// An album whose only video is too large: dropped, and the
    /// conversation says why in the video's own words.
    func testAllFailedNoticeReason() async {
        let d = FakeDevice()
        let videos = FakeVideos()
        videos.tooLarge = ["big.mov"]
        let core = CoreService(device: d, runner: DirectRunner())
        let sender = AttachmentSender(core: core, preparePhoto: FakePreparations().prepare, probeVideo: videos.probe,
                                      prepareVideo: videos.prepare, background: { _, _ in {} },
                                      continued: ContinuedCompression(submit: { _, _, _ in }))
        let id = UUID()
        sender.enqueue(FakeVideos.movie("big"), id: id, size: .zero)
        sender.send(album([id], kinds: [.video]))
        await sender.settle()
        XCTAssertTrue(d.attachmentSends.isEmpty)
        XCTAssertEqual(sender.failure(for: "b"), .notPrepared(.tooLarge(.video)))
        let m = ConversationModel(contact: "b", core: core, sender: sender)
        await m.onAppear()
        XCTAssertEqual(m.notice, .notPrepared(.tooLarge(.video)))
        let english = Locale(identifier: "en")
        XCTAssertEqual(m.notice?.text(bundle: .strings(for: english), locale: english),
                       "This video is over 200 MB, even compressed")
    }

    /// A recorded voice is prepared already: it goes to the core at once,
    /// alone, without a caption, never through the video lane, inside a
    /// background task, and no failure is said (pre-flight F13).
    func testVoiceGoesStraightToCore() async {
        let d = FakeDevice()
        let videos = FakeVideos()
        let background = FakeBackground()
        let sender = make(d, FakePreparations(), videos: videos, background: background)
        let voice = PreparedVoice(url: FileManager.default.temporaryDirectory.appending(path: "\(UUID().uuidString).m4a"),
                                  durationMs: 3000, waveform: Data(repeating: 0x5A, count: 32), bytes: 12_000)
        let id = sender.sendVoice(voice, contact: "b", replyTo: nil, ttlSecs: nil)
        await sender.settle()
        XCTAssertEqual(d.attachmentSends.count, 1)
        let send = d.attachmentSends.first
        XCTAssertEqual(send?.items.count, 1)
        let item = send?.items.first
        XCTAssertEqual(item?.kind, .voice)
        XCTAssertEqual(item?.mime, "audio/mp4")
        XCTAssertEqual(item?.durationMs, 3000)
        XCTAssertEqual(item?.waveform?.count, 32)
        XCTAssertNil(item?.blurhash)
        XCTAssertEqual(send?.caption, "")
        XCTAssertEqual(send?.contacts, ["b"])
        XCTAssertTrue(videos.started.isEmpty, "never the video lane")
        XCTAssertNil(sender.probe(of: id), "never probed")
        XCTAssertEqual(background.begun, 1)
        XCTAssertEqual(background.ended, 1)
        XCTAssertNil(sender.failure(for: "b"))
        XCTAssertTrue(sender.pending(for: "b").isEmpty, "the core has it")
    }

    // MARK: Files

    /// A file outside our container, as the document picker hands it.
    private func usersFile() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appending(path: "user-docs-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appending(path: "Rapport.pdf")
        try Data("%PDF-1.4 user".utf8).write(to: file)
        return file
    }

    /// A file is one item, sent as is: kind `.file`, its name, nothing
    /// stripped, with the caption and the message answered.
    func testFileSendsAsOneItem() async {
        let d = FakeDevice()
        let files = FakeFiles()
        let sender = make(d, FakePreparations(), files: files)
        let id = UUID()
        sender.enqueue(.document(URL(fileURLWithPath: "/tmp/Rapport.pdf")), id: id, size: .zero)
        XCTAssertEqual(sender.state(of: id), .preparing(progress: nil))
        sender.send(album([id], kinds: [.file], caption: "Voici", replyTo: 7))
        await sender.settle()
        XCTAssertEqual(files.calls, 1)
        XCTAssertEqual(d.attachmentSends.count, 1)
        let send = d.attachmentSends.first
        XCTAssertEqual(send?.items.count, 1)
        let item = send?.items.first
        XCTAssertEqual(item?.kind, .file)
        XCTAssertEqual(item?.fileName, "Rapport.pdf")
        XCTAssertEqual(item?.mime, "application/pdf")
        XCTAssertEqual(item?.stripped, 0)
        XCTAssertEqual(item?.originalBytes, 2_411_725)
        XCTAssertNil(item?.blurhash)
        XCTAssertEqual(item?.path, files.outputs.first?.path)
        XCTAssertEqual(send?.caption, "Voici")
        XCTAssertEqual(send?.replyTo, 7)
    }

    /// Each refusal of the preparation in a file's words; anything else
    /// reads as unreadable. A video's words are unchanged.
    func testFileFailures() async {
        let english = Locale(identifier: "en")
        let cases: [(any Error, PreparationFailure, String)] = [
            (FilePreparationError.tooLarge, .tooLarge(.file), "This file is over 200 MB"),
            (FilePreparationError.noSpace, .noSpace(.file), "Not enough space for this file"),
            (FilePreparationError.unreadable, .unreadable(.file), "Couldn’t read this file"),
            (CocoaError(.fileReadNoPermission), .unreadable(.file), "Couldn’t read this file"),
        ]
        for (error, failure, message) in cases {
            let files = FakeFiles()
            files.error = error
            let sender = make(FakeDevice(), FakePreparations(), files: files)
            let id = UUID()
            sender.enqueue(.document(URL(fileURLWithPath: "/tmp/Rapport.pdf")), id: id, size: .zero)
            await sender.settle()
            XCTAssertEqual(sender.state(of: id), .failed(failure), "\(error)")
            XCTAssertEqual(failure.message(bundle: .strings(for: english), locale: english), message)
        }
        XCTAssertEqual(PreparationFailure.tooLarge(.video).message(bundle: .strings(for: english), locale: english),
                       "This video is over 200 MB, even compressed")
    }

    /// A copy the system cancelled (not a discard: an iCloud download
    /// stopped from Files) after Send is a failure, said on the row, never
    /// a silent drop (F4-1). Our own cancel stays silent
    /// (`testDiscardWhileCopyingRemovesOutput`).
    func testSystemCancelledFileFails() async {
        let d = FakeDevice()
        let files = FakeFiles()
        files.error = CancellationError()
        let sender = make(d, FakePreparations(), files: files)
        let id = UUID()
        sender.enqueue(.document(URL(fileURLWithPath: "/tmp/Rapport.pdf")), id: id, size: .zero)
        sender.send(album([id], kinds: [.file]))
        await sender.settle()
        XCTAssertEqual(sender.failure(for: "b"), .notPrepared(.unreadable(.file)))
        XCTAssertTrue(sender.pending(for: "b").isEmpty)
        XCTAssertTrue(d.attachmentSends.isEmpty)
    }

    /// The user's file is never removed (Review Focus 2): discarded before
    /// its preparation starts, while it copies, and once it is ready.
    func testDiscardNeverDeletesUsersFile() async throws {
        let picked = try usersFile()
        let original = try Data(contentsOf: picked)

        let before = make(FakeDevice(), FakePreparations(), files: FakeFiles(real: true))
        let first = UUID()
        before.enqueue(.document(picked), id: first, size: .zero)
        before.discard(first)
        await before.settle()
        XCTAssertNil(before.state(of: first))
        XCTAssertEqual(try Data(contentsOf: picked), original, "discarded before")

        // "During" for the sender: its copy task has started. The fake is
        // held before the real preparation, so the discard lands before
        // any byte is copied; a cancel in the middle of the copy itself is
        // `FilePreparerTests.testCancelStopsCopy` (Task 3).
        let held = FakeFiles(held: true, real: true)
        let during = make(FakeDevice(), FakePreparations(), files: held)
        let second = UUID()
        during.enqueue(.document(picked), id: second, size: .zero)
        await poll { held.calls == 1 }
        during.discard(second)
        held.release()
        await during.settle()
        XCTAssertNil(during.state(of: second))
        XCTAssertEqual(try Data(contentsOf: picked), original, "discarded during")

        let after = make(FakeDevice(), FakePreparations(), files: FakeFiles(real: true))
        let third = UUID()
        after.enqueue(.document(picked), id: third, size: .zero)
        await after.settle()
        guard case .ready(.file(let file))? = after.state(of: third) else { return XCTFail("not prepared") }
        XCTAssertNotEqual(file.url.standardizedFileURL, picked.standardizedFileURL)
        after.discard(third)
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.url.path), "its copy is removed")
        XCTAssertEqual(try Data(contentsOf: picked), original, "discarded once ready")
        AttachmentSender.removePickedCopy(.document(picked))
        XCTAssertTrue(FileManager.default.fileExists(atPath: picked.path), "never a picked copy")
    }

    /// Discarded while it copies: the copy finishing after it is removed,
    /// and the item is forgotten.
    func testDiscardWhileCopyingRemovesOutput() async {
        let files = FakeFiles(held: true)
        let sender = make(FakeDevice(), FakePreparations(), files: files)
        let id = UUID()
        sender.enqueue(.document(URL(fileURLWithPath: "/tmp/Rapport.pdf")), id: id, size: .zero)
        await poll { files.calls == 1 }
        sender.discard(id)
        files.release()
        await sender.settle()
        XCTAssertEqual(files.outputs.count, 1, "the copy finished")
        for output in files.outputs { XCTAssertFalse(FileManager.default.fileExists(atPath: output.path)) }
        XCTAssertNil(sender.state(of: id))
    }

    /// Each reason in its words: a photo keeps C's, whatever went wrong.
    func testFailureMessages() {
        let english = Locale(identifier: "en")
        let french = Locale(identifier: "fr")
        let cases: [(PreparationFailure, String, String)] = [
            (.unreadable(.photo), "Couldn’t prepare this photo", "Impossible de préparer cette photo"),
            (.unreadable(.video), "Couldn’t prepare this video", "Impossible de préparer cette vidéo"),
            (.tooLarge(.video), "This video is over 200 MB, even compressed", "Cette vidéo dépasse 200 Mo, même compressée"),
            (.noSpace(.video), "Not enough space to prepare this video", "Pas assez d’espace pour préparer cette vidéo"),
            (.unreadable(.voice), "Couldn’t record the voice message", "Impossible d’enregistrer le message vocal"),
            (.unreadable(.file), "Couldn’t read this file", "Impossible de lire ce fichier"),
            (.tooLarge(.file), "This file is over 200 MB", "Ce fichier dépasse 200 Mo"),
            (.noSpace(.file), "Not enough space for this file", "Pas assez d’espace pour ce fichier"),
        ]
        for (failure, en, fr) in cases {
            XCTAssertEqual(failure.message(bundle: .strings(for: english), locale: english), en)
            XCTAssertEqual(failure.message(bundle: .strings(for: french), locale: french), fr)
        }
    }
}
