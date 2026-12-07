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
                      background: FakeBackground? = nil) -> AttachmentSender {
        let core = CoreService(device: device, runner: DirectRunner())
        guard let background else { return AttachmentSender(core: core, prepare: preparations.prepare, background: { {} }) }
        return AttachmentSender(core: core, prepare: preparations.prepare, background: background.begin)
    }

    private func album(_ ids: [UUID], caption: String = "", replyTo: Int64? = nil,
                       ttlSecs: UInt32? = nil) -> PendingAlbum {
        PendingAlbum(id: UUID(), contact: "b",
                     photos: ids.map { PreviewItem(id: $0, size: CGSize(width: 40, height: 30), state: .preparing) },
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
        await poll { sender.state(of: ids[0]) != .preparing && sender.state(of: ids[2]) != .preparing }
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
        preview.add([FileManager.default.temporaryDirectory.appending(path: "left.jpg")])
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
        XCTAssertEqual(sender.failure(for: "b"), .notPrepared)
        XCTAssertTrue(sender.pending(for: "b").isEmpty)
        XCTAssertEqual(background.begun, 1)
        XCTAssertEqual(background.ended, 1, "the dropped album ends its background task")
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
        XCTAssertEqual(preparations.started, ["camera", "a.jpg"])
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
        XCTAssertEqual(sender.state(of: id), .failed)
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
        let sender = AttachmentSender(core: core, prepare: preparations.prepare, background: background.begin)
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
}
