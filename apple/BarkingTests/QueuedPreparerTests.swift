import AVFoundation
import Foundation
import XCTest
@testable import Barking
@testable import BarkingKit

/// The app prepares what the share extension queued (plan partie G, ruling
/// "app-side preparation"): one batch at a time, oldest first; a permanent
/// failure gives `nil`, a transient one (or the deadline) leaves the batch
/// queued with nothing of it left on disk.
final class QueuedPreparerTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appending(path: "queued-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    // MARK: Fakes

    /// The core's two calls: `completeQueued` drops the batch, as the core
    /// does; a batch in `gone` throws `NotFound` instead, one in `refused`
    /// another error and stays.
    actor FakeCore: QueuedCore {
        var batches: [QueuedBatch]
        var completions: [(batch: Int64, items: [AttachmentInput?])] = []
        var gone: Set<Int64> = []
        var refused: Set<Int64> = []

        init(_ batches: [QueuedBatch]) { self.batches = batches }

        func setGone(_ ids: Set<Int64>) { gone = ids }
        func setRefused(_ ids: Set<Int64>) { refused = ids }

        func queuedBatches() async throws -> [QueuedBatch] { batches }

        func completeQueued(_ batch: Int64, items: [AttachmentInput?]) async throws -> [Int64] {
            if refused.contains(batch) { throw BarkingError.Locked }
            if gone.contains(batch) {
                batches.removeAll { $0.batch == batch }
                throw BarkingError.NotFound
            }
            completions.append((batch, items))
            batches.removeAll { $0.batch == batch }
            return items.contains { $0 != nil } ? [batch] : []
        }
    }

    /// What the fake preparers saw: each prepared source, and how many ran at once.
    final class Calls: @unchecked Sendable {
        private let lock = NSLock()
        private var _sources: [String] = []
        private var running = 0
        private var _peak = 0

        var sources: [String] { lock.withLock { _sources } }
        var peak: Int { lock.withLock { _peak } }

        func begin(_ source: String) {
            lock.withLock {
                _sources.append(source)
                running += 1
                _peak = max(_peak, running)
            }
        }

        func end() { lock.withLock { running -= 1 } }

        func count(_ source: String) -> Int { lock.withLock { _sources.filter { $0 == source }.count } }
    }

    private func item(_ index: UInt8, _ kind: AttachmentKind, batch: Int64) -> QueuedItem {
        QueuedItem(index: index, path: "/queued/\(batch)/\(index)", kind: kind, fileName: nil,
                   mime: kind == .video ? "video/quicktime" : "image/jpeg", bytes: 1000)
    }

    /// A preparer that writes one output file in `dir` for each item, after
    /// `delay`, unless `fail` throws first.
    private func preparer(_ kind: AttachmentKind, calls: Calls, delay: Duration = .zero,
                          fail: (@Sendable (QueuedItem) async throws -> Void)? = nil) -> QueuedPreparers.Prepare {
        let out = dir!
        return { source, _ in
            calls.begin(source.path)
            defer { calls.end() }
            if delay > .zero { try await Task.sleep(for: delay) }
            if let fail { try await fail(source) }
            let url = out.appending(path: UUID().uuidString)
            try Data([1, 2, 3]).write(to: url)
            return AttachmentInput(path: url.path, kind: kind, mime: "image/jpeg", width: 1, height: 1,
                                   durationMs: nil, waveform: nil, fileName: nil, blurhash: nil,
                                   originalBytes: source.bytes, stripped: 0)
        }
    }

    private func preparers(_ calls: Calls, delay: Duration = .zero,
                           video: QueuedPreparers.Prepare? = nil) -> QueuedPreparers {
        QueuedPreparers(photo: preparer(.photo, calls: calls, delay: delay),
                        video: video ?? preparer(.video, calls: calls, delay: delay),
                        file: preparer(.file, calls: calls, delay: delay))
    }

    private func outputs() throws -> [String] {
        try FileManager.default.contentsOfDirectory(atPath: dir.path)
    }

    /// A video that works until `isActive` turns false, which it records,
    /// ignoring cancellation: only `isActive` ends it.
    private func untilInactive(_ calls: Calls, stopped: Calls) -> QueuedPreparers.Prepare {
        { source, isActive in
            calls.begin(source.path)
            defer { calls.end() }
            while isActive() { try? await Task.sleep(for: .milliseconds(10)) }
            stopped.begin(source.path)
            throw ItemFailure.transient
        }
    }

    private func waitUntil(_ condition: () -> Bool) async {
        let end = ContinuousClock.now + .seconds(5)
        while !condition(), ContinuousClock.now < end { try? await Task.sleep(for: .milliseconds(10)) }
    }

    // MARK: Tests

    func testCompletesEachBatchInOrder() async throws {
        let core = FakeCore([
            QueuedBatch(batch: 1, items: [item(0, .photo, batch: 1), item(1, .video, batch: 1)]),
            QueuedBatch(batch: 2, items: [item(0, .photo, batch: 2)]),
        ])
        let calls = Calls()
        let result = await QueuedPreparer(core: core, preparers: preparers(calls)).run(until: nil)
        XCTAssertEqual(result, .done)
        let completions = await core.completions
        XCTAssertEqual(completions.map(\.batch), [1, 2])
        XCTAssertEqual(completions.first?.items.map { $0?.kind }, [.photo, .video])
        XCTAssertEqual(completions.last?.items.map { $0?.kind }, [.photo])
        // The prepared files are what the core got.
        let given = Set(completions.flatMap { $0.items.compactMap { $0?.path } })
        XCTAssertEqual(given, Set(try outputs().map { dir.appending(path: $0).path }))
        XCTAssertEqual(calls.sources, ["/queued/1/0", "/queued/1/1", "/queued/2/0"])
    }

    func testPermanentFailureGivesNone() async throws {
        let core = FakeCore([QueuedBatch(batch: 3, items: [item(0, .photo, batch: 3), item(1, .video, batch: 3)])])
        let calls = Calls()
        let video = preparer(.video, calls: calls) { _ in throw ItemFailure.permanent }
        let result = await QueuedPreparer(core: core, preparers: preparers(calls, video: video)).run(until: nil)
        XCTAssertEqual(result, .done)
        let completions = await core.completions
        XCTAssertEqual(completions.count, 1)
        XCTAssertEqual(completions.first?.batch, 3)
        XCTAssertEqual(completions.first?.items.count, 2)
        XCTAssertEqual(completions.first?.items.first??.kind, .photo)
        XCTAssertNil(completions.first?.items.last ?? nil)
    }

    func testInterruptedPreparationStaysQueued() async throws {
        // A transient failure: nothing completed, nothing left, `.left`.
        let core = FakeCore([QueuedBatch(batch: 4, items: [item(0, .photo, batch: 4), item(1, .video, batch: 4)])])
        let calls = Calls()
        let flaky = preparer(.video, calls: calls) { _ in throw ItemFailure.transient }
        let first = await QueuedPreparer(core: core, preparers: preparers(calls, video: flaky)).run(until: nil)
        XCTAssertEqual(first, .left)
        var completions = await core.completions
        XCTAssertTrue(completions.isEmpty)
        XCTAssertEqual(try outputs(), [], "the prepared photo is removed")

        // The deadline reached mid-video: the same.
        let slow = preparer(.video, calls: calls, delay: .seconds(30))
        let started = ContinuousClock.now
        let second = await QueuedPreparer(core: core, preparers: preparers(calls, video: slow))
            .run(until: .now + .milliseconds(300))
        XCTAssertEqual(second, .left)
        XCTAssertLessThan(ContinuousClock.now - started, .seconds(5), "the video stops at the deadline")
        completions = await core.completions
        XCTAssertTrue(completions.isEmpty)
        XCTAssertEqual(try outputs(), [])

        // A later run completes it.
        let third = await QueuedPreparer(core: core, preparers: preparers(calls)).run(until: nil)
        XCTAssertEqual(third, .done)
        completions = await core.completions
        XCTAssertEqual(completions.map(\.batch), [4])
        XCTAssertEqual(completions.first?.items.compactMap { $0 }.count, 2)
    }

    func testRunsOneBatchAtATime() async throws {
        let core = FakeCore([
            QueuedBatch(batch: 5, items: [item(0, .photo, batch: 5), item(1, .photo, batch: 5)]),
            QueuedBatch(batch: 6, items: [item(0, .photo, batch: 6)]),
        ])
        let calls = Calls()
        let queued = QueuedPreparer(core: core, preparers: preparers(calls, delay: .milliseconds(50)))
        async let a = queued.run(until: nil)
        async let b = queued.run(until: nil)
        let results = await [a, b]
        XCTAssertEqual(results, [.done, .done])
        for source in ["/queued/5/0", "/queued/5/1", "/queued/6/0"] {
            XCTAssertEqual(calls.count(source), 1, source)
        }
        XCTAssertEqual(calls.peak, 1, "one item at a time")
        let completions = await core.completions
        XCTAssertEqual(completions.map(\.batch), [5, 6])
    }

    func testSkipsBatchGoneWhilePreparing() async throws {
        let core = FakeCore([
            QueuedBatch(batch: 7, items: [item(0, .photo, batch: 7)]),
            QueuedBatch(batch: 8, items: [item(0, .photo, batch: 8)]),
        ])
        await core.setGone([7])
        let calls = Calls()
        let result = await QueuedPreparer(core: core, preparers: preparers(calls)).run(until: nil)
        XCTAssertEqual(result, .done)
        let completions = await core.completions
        XCTAssertEqual(completions.map(\.batch), [8])
        // Only batch 8's photo is left: the core took it (here, the fake left it).
        let kept = Set(completions.flatMap { $0.items.compactMap { $0?.path } })
        XCTAssertEqual(Set(try outputs().map { dir.appending(path: $0).path }), kept)
    }

    /// A batch the core keeps refusing stays queued, its outputs removed;
    /// the newer ones still go.
    func testRefusedBatchDoesNotHoldNewerOnes() async throws {
        let core = FakeCore([
            QueuedBatch(batch: 9, items: [item(0, .photo, batch: 9)]),
            QueuedBatch(batch: 10, items: [item(0, .photo, batch: 10)]),
        ])
        await core.setRefused([9])
        let calls = Calls()
        let result = await QueuedPreparer(core: core, preparers: preparers(calls)).run(until: nil)
        XCTAssertEqual(result, .left)
        let completions = await core.completions
        XCTAssertEqual(completions.map(\.batch), [10])
        let kept = Set(completions.flatMap { $0.items.compactMap { $0?.path } })
        XCTAssertEqual(Set(try outputs().map { dir.appending(path: $0).path }), kept, "batch 9's photo is removed")
        let still = await core.batches.map(\.batch)
        XCTAssertEqual(still, [9])
    }

    /// The caller cancelled (a background task's expiry): `isActive` turns
    /// false for the item under way, and the batch stays queued.
    func testCancellingTheCallerStopsTheWork() async throws {
        let core = FakeCore([QueuedBatch(batch: 11, items: [item(0, .photo, batch: 11), item(1, .video, batch: 11)])])
        let calls = Calls(), stopped = Calls()
        let queued = QueuedPreparer(core: core, preparers: preparers(calls, video: untilInactive(calls, stopped: stopped)))
        let caller = Task { await queued.run(until: nil) }
        await waitUntil { calls.count("/queued/11/1") == 1 }
        caller.cancel()
        let result = await caller.value
        XCTAssertEqual(result, .left)
        XCTAssertEqual(stopped.sources, ["/queued/11/1"], "isActive went false")
        let completions = await core.completions
        XCTAssertTrue(completions.isEmpty)
        XCTAssertEqual(try outputs(), [])
    }

    /// A caller waiting for another run (the boot's, say) is cancelled: it
    /// stops that run too, rather than leaving it going past its time.
    func testCancelledWaiterStopsTheRunGoing() async throws {
        let core = FakeCore([QueuedBatch(batch: 12, items: [item(0, .video, batch: 12)])])
        let calls = Calls(), stopped = Calls()
        let queued = QueuedPreparer(core: core, preparers: preparers(calls, video: untilInactive(calls, stopped: stopped)))
        let first = Task { await queued.run(until: nil) }
        await waitUntil { calls.count("/queued/12/0") == 1 }
        let waiter = Task { await queued.run(until: nil) }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertTrue(stopped.sources.isEmpty)
        waiter.cancel()
        let waited = await waiter.value
        let ran = await first.value
        XCTAssertEqual(waited, .left)
        XCTAssertEqual(ran, .left)
        XCTAssertEqual(stopped.sources, ["/queued/12/0"])
    }

    /// A caller with a deadline (the refresh) does not outlive it while
    /// another run is going: that run stops at the deadline.
    func testWaiterWithADeadlineStopsTheRunGoingAtIt() async throws {
        let core = FakeCore([QueuedBatch(batch: 13, items: [item(0, .video, batch: 13)])])
        let calls = Calls(), stopped = Calls()
        let queued = QueuedPreparer(core: core, preparers: preparers(calls, video: untilInactive(calls, stopped: stopped)))
        let first = Task { await queued.run(until: nil) }
        await waitUntil { calls.count("/queued/13/0") == 1 }
        let started = ContinuousClock.now
        let waited = await queued.run(until: .now + .milliseconds(300))
        XCTAssertEqual(waited, .left)
        XCTAssertLessThan(ContinuousClock.now - started, .seconds(3))
        let ran = await first.value
        XCTAssertEqual(ran, .left)
        XCTAssertEqual(stopped.sources, ["/queued/13/0"])
        let completions = await core.completions
        XCTAssertTrue(completions.isEmpty)
    }

    func testFileUsesSourceAsIs() async throws {
        let source = dir.appending(path: "source")
        try Data(repeating: 7, count: 1234).write(to: source)
        let queued = QueuedItem(index: 0, path: source.path, kind: .file,
                                fileName: " report\u{202E}  final.pdf ", mime: "application/pdf", bytes: 1234)
        let input = try await QueuedPreparers.live.file(queued) { true }
        XCTAssertEqual(input.path, source.path)
        XCTAssertEqual(input.kind, .file)
        XCTAssertEqual(input.originalBytes, 1234)
        XCTAssertEqual(input.stripped, 0)
        XCTAssertEqual(input.fileName, "report final.pdf")
        XCTAssertEqual(input.mime, "application/pdf")
        XCTAssertTrue(FileManager.default.fileExists(atPath: source.path), "never copied, never moved")
        XCTAssertEqual(try outputs(), ["source"])
    }

    /// A file over 200 MB, or gone, cannot be sent: permanent, not retried.
    func testFileOverTheLimitIsPermanent() async throws {
        let source = dir.appending(path: "big")
        XCTAssertTrue(FileManager.default.createFile(atPath: source.path, contents: nil))
        let handle = try FileHandle(forWritingTo: source)
        try handle.truncate(atOffset: FilePreparer.maxBytes + 1)
        try handle.close()
        for path in [source.path, dir.appending(path: "missing").path] {
            let queued = QueuedItem(index: 0, path: path, kind: .file, fileName: "a.bin",
                                    mime: "application/octet-stream", bytes: FilePreparer.maxBytes + 1)
            do {
                _ = try await QueuedPreparers.live.file(queued) { true }
                XCTFail("refused")
            } catch {
                XCTAssertEqual(error as? ItemFailure, .permanent)
            }
        }
    }

    /// The queued source has no extension (`<attachments>/<id>/source`):
    /// the video is read as the MIME the extension gave (allowlisted), a
    /// QuickTime movie from Photos included, and prepared end to end.
    func testVideoWithoutExtensionIsPrepared() async throws {
        let cases: [(AVFileType, String)] = [(.mov, "video/quicktime"), (.mp4, "video/mp4")]
        for (type, mime) in cases {
            var options = VideoFixture.Options()
            options.size = CGSize(width: 320, height: 240)
            options.seconds = 1
            options.fileType = type
            // QuickTime metadata is the .mov's business.
            options.metadata = type == .mov
            options.timedLocation = type == .mov
            let written = try await VideoFixture.write(options, to: dir)
            let source = dir.appending(path: "source-\(mime.split(separator: "/").last ?? "")")
            try FileManager.default.moveItem(at: written, to: source)
            let bytes = try XCTUnwrap(try FileManager.default.attributesOfItem(atPath: source.path)[.size] as? NSNumber)
            let queued = QueuedItem(index: 0, path: source.path, kind: .video, fileName: nil, mime: mime,
                                    bytes: bytes.uint64Value)

            let input = try await QueuedPreparers.live.video(queued) { true }

            XCTAssertEqual(input.kind, .video, mime)
            XCTAssertEqual(input.mime, "video/mp4", mime)
            XCTAssertEqual(input.durationMs, 1000, mime)
            XCTAssertGreaterThan(input.width, 0, mime)
            XCTAssertNotEqual(input.path, source.path, mime)
            XCTAssertTrue(FileManager.default.fileExists(atPath: input.path), mime)
            try? FileManager.default.removeItem(atPath: input.path)
        }
    }

    /// An image ImageIO cannot read is permanent.
    func testUnreadablePhotoIsPermanent() async throws {
        let source = dir.appending(path: "photo")
        try Data("not an image".utf8).write(to: source)
        let queued = QueuedItem(index: 0, path: source.path, kind: .photo, fileName: nil,
                                mime: "image/jpeg", bytes: 12)
        do {
            _ = try await QueuedPreparers.live.photo(queued) { true }
            XCTFail("refused")
        } catch {
            XCTAssertEqual(error as? ItemFailure, .permanent)
        }
    }
}
