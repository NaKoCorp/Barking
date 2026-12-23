import BarkingKit
import Foundation
import os

/// The core's two calls for the share queue (partie G): a protocol, so the
/// tests give a fake.
protocol QueuedCore: Sendable {
    func queuedBatches() async throws -> [QueuedBatch]
    func completeQueued(_ batch: Int64, items: [AttachmentInput?]) async throws -> [Int64]
}

extension CoreService: QueuedCore {}

/// Why an item was not prepared.
enum ItemFailure: Error, Equatable {
    /// It never can be (unreadable, over 200 MB, a video the probe
    /// refuses): sent as `nil`, shown "Plus disponible".
    case permanent
    /// Not now (no space, interrupted, the deadline): the batch stays
    /// queued for the next run.
    case transient
}

/// How each kind of queued item is prepared. Each closure returns what
/// `completeQueued` takes, or throws `ItemFailure` (anything else counts as
/// transient). `isActive` turns false once the time given is over.
struct QueuedPreparers: Sendable {
    typealias Prepare = @Sendable (QueuedItem, _ isActive: @Sendable () -> Bool) async throws -> AttachmentInput

    var photo: Prepare
    var video: Prepare
    var file: Prepare

    /// The kit's preparers, writing into `SharedPaths.preparing`, as the
    /// in-app send does: shared photos and videos lose their metadata the
    /// same way (partie C/D rules).
    static let live = QueuedPreparers(
        photo: { item, _ in
            let into = try preparingDirectory()
            do {
                return try PhotoPreparer.prepare(fileAt: URL(filePath: item.path), into: into).input
            } catch PhotoPreparationError.writeFailed {
                throw ItemFailure.transient
            } catch {
                throw ItemFailure.permanent
            }
        },
        video: { item, isActive in
            // `<attachments>/<id>/source` has no extension: read as the
            // MIME the extension gave (allowlisted).
            let source = URL(filePath: item.path)
            let probe: VideoProbe
            do {
                probe = try await VideoPreparer.probe(source, mime: item.mime)
            } catch is CancellationError {
                throw ItemFailure.transient
            } catch {
                throw ItemFailure.permanent
            }
            guard !probe.tooLarge else { throw ItemFailure.permanent }
            let into = try preparingDirectory()
            do {
                return try await VideoPreparer.prepare(source, mime: item.mime, probe: probe, into: into,
                                                       isActive: isActive, progress: { _ in }).input
            } catch VideoPreparationError.unreadable, VideoPreparationError.tooLarge {
                throw ItemFailure.permanent
            } catch {
                // No space, interrupted, cancelled, not written: next time.
                throw ItemFailure.transient
            }
        },
        file: { item, _ in
            // Sent as is: the source is already in the core's directory, and
            // `completeQueued` moves it in. Never copied.
            let values = try? URL(filePath: item.path).resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
            guard values?.isRegularFile == true, let size = values?.fileSize, size >= 0,
                  UInt64(size) <= FilePreparer.maxBytes
            else { throw ItemFailure.permanent }
            let name = item.fileName.flatMap { FileName.clean($0) }
            return AttachmentInput(path: item.path, kind: .file, mime: fileMime(name: name, given: item.mime),
                                   width: 0, height: 0, durationMs: nil, waveform: nil, fileName: name,
                                   blurhash: nil, originalBytes: UInt64(size), stripped: 0)
        })

    /// The preparation directory; one that cannot be made is a full disk
    /// or a locked container: next time.
    private static func preparingDirectory() throws -> URL {
        do { return try SharedPaths.preparing } catch { throw ItemFailure.transient }
    }

    /// `FilePreparer`'s MIME for `name`; without one it knows, the type the
    /// extension gave, when it keeps the core's rule (1 to 64 printable
    /// ASCII bytes).
    static func fileMime(name: String?, given: String) -> String {
        let named = FilePreparer.mime(forName: name)
        guard named == "application/octet-stream", !given.isEmpty, given.utf8.count <= 64,
              given.utf8.allSatisfy({ (0x20...0x7E).contains($0) })
        else { return named }
        return given
    }

    func prepare(for kind: AttachmentKind) -> Prepare? {
        switch kind {
        case .photo: photo
        case .video: video
        case .file: file
        // A share never queues a voice message.
        case .voice: nil
        }
    }
}

/// How a run ended.
enum QueuedRun: Equatable {
    /// Nothing is left queued.
    case done
    /// A batch is left for a later run (the time ran out, or a transient
    /// failure).
    case left
}

/// Prepares the batches the share extension queued (plan partie G, ruling
/// "app-side preparation") and completes them: single-flight, one batch at
/// a time, oldest first, one item at a time. `CoreService.completeQueued`
/// then starts the transfer run. A batch interrupted leaves nothing of its
/// prepared files behind.
actor QueuedPreparer {
    private let core: any QueuedCore
    private let preparers: QueuedPreparers
    /// The run going now: another waits for it to end, and stops it when
    /// its own time runs out first.
    private var running: (work: Task<QueuedRun, Never>, stop: Stop)?

    nonisolated private static let log = Logger(subsystem: "barking", category: "queued-preparer")

    /// Set once a run must end now: its item under way sees `isActive` false.
    private final class Stop: Sendable {
        private let flag = OSAllocatedUnfairLock(initialState: false)
        var isSet: Bool { flag.withLock { $0 } }
        func set() { flag.withLock { $0 = true } }
    }

    init(core: any QueuedCore, preparers: QueuedPreparers = .live) {
        self.core = core
        self.preparers = preparers
    }

    /// Prepares and completes every queued batch, until `deadline` (nil:
    /// until done or cancelled). Cancelling the caller, or its deadline,
    /// stops the item under way (`isActive` turns false) and leaves its
    /// batch queued, whichever run is doing the work: one already going is
    /// waited for only that long, then stopped.
    func run(until deadline: ContinuousClock.Instant?) async -> QueuedRun {
        while let current = running {
            guard await Self.wait(for: current.work, stop: current.stop, until: deadline) else { return .left }
            if running?.work == current.work { running = nil }
        }
        let stop = Stop()
        let work = Task { await drain(until: deadline, stop: stop) }
        running = (work, stop)
        let result = await withTaskCancellationHandler {
            await work.value
        } onCancel: {
            stop.set()
            work.cancel()
        }
        if running?.work == work { running = nil }
        return result
    }

    /// Stops the run going now, if any (the app leaves the front: the
    /// processing task takes over).
    func stop() {
        running?.stop.set()
        running?.work.cancel()
    }

    /// The same, once what it was writing is over (an erase).
    func stopAndWait() async {
        stop()
        _ = await running?.work.value
    }

    /// True once `work` ended; false when the caller was cancelled or its
    /// `deadline` came first, `work` then stopped and ended.
    private static func wait(for work: Task<QueuedRun, Never>, stop: Stop,
                             until deadline: ContinuousClock.Instant?) async -> Bool {
        await withTaskGroup(of: Bool.self) { group in
            group.addTask {
                _ = await work.value
                return true
            }
            group.addTask {
                // Without a deadline, only the caller's cancellation ends this.
                try? await Task.sleep(until: deadline ?? .now + .seconds(365 * 86_400), clock: .continuous)
                return false
            }
            let ended = await group.next() ?? false
            if !ended {
                stop.set()
                work.cancel()
            }
            group.cancelAll()
            return ended
        }
    }

    private enum BatchEnd {
        case completed, gone
        /// Left queued (a transient failure, the core refused it): the
        /// next batches are still tried.
        case failed
        /// The time is over or the run was stopped: nothing more now.
        case stopped
    }

    private func drain(until deadline: ContinuousClock.Instant?, stop: Stop) async -> QueuedRun {
        let active: @Sendable () -> Bool = {
            !stop.isSet && (deadline.map { ContinuousClock.now < $0 } ?? true)
        }
        // Batches queued while this run works are taken too; each once.
        var seen: Set<Int64> = []
        var left = false
        while true {
            let batches: [QueuedBatch]
            do {
                batches = try await core.queuedBatches()
            } catch {
                Self.log.error("queued batches failed: \((error as NSError).code, privacy: .public)")
                return .left
            }
            let fresh = batches.filter { !seen.contains($0.batch) }
            if fresh.isEmpty { return left ? .left : .done }
            for batch in fresh {
                guard active(), !Task.isCancelled else { return .left }
                seen.insert(batch.batch)
                switch await prepare(batch, until: deadline, active: active) {
                case .completed, .gone: break
                case .failed: left = true
                case .stopped: return .left
                }
            }
        }
    }

    private func prepare(_ batch: QueuedBatch, until deadline: ContinuousClock.Instant?,
                         active: @escaping @Sendable () -> Bool) async -> BatchEnd {
        var inputs: [AttachmentInput?] = []
        var made: [String] = []
        for item in batch.items {
            guard active(), !Task.isCancelled else {
                Self.remove(made)
                return .stopped
            }
            do {
                let input = try await prepare(item, until: deadline, active: active)
                if input.path != item.path { made.append(input.path) }
                inputs.append(input)
            } catch ItemFailure.permanent {
                inputs.append(nil)
            } catch {
                Self.remove(made)
                return active() && !Task.isCancelled ? .failed : .stopped
            }
        }
        do {
            _ = try await core.completeQueued(batch.batch, items: inputs)
            return .completed
        } catch BarkingError.NotFound {
            // Cancelled, deleted or its contact gone meanwhile.
            Self.remove(made)
            return .gone
        } catch {
            Self.log.error("complete queued failed: \((error as NSError).code, privacy: .public)")
            Self.remove(made)
            return .failed
        }
    }

    /// One item, stopped at `deadline`: a preparation that outlives it is
    /// cancelled and anything it still makes is removed.
    private func prepare(_ item: QueuedItem, until deadline: ContinuousClock.Instant?,
                         active: @escaping @Sendable () -> Bool) async throws -> AttachmentInput {
        guard let step = preparers.prepare(for: item.kind) else { throw ItemFailure.permanent }
        guard let deadline else { return try await step(item, active) }
        return try await withThrowingTaskGroup(of: AttachmentInput?.self) { group in
            group.addTask { try await step(item, active) }
            group.addTask {
                try await Task.sleep(until: deadline, clock: .continuous)
                return nil
            }
            let first = await group.nextResult()
            group.cancelAll()
            // A preparation that finished anyway: its file goes.
            while let rest = await group.nextResult() {
                if case .success(let late?) = rest, late.path != item.path { Self.remove([late.path]) }
            }
            switch first {
            case .success(let input?)?: return input
            case .failure(let error)?: throw error
            default: throw ItemFailure.transient
            }
        }
    }

    private static func remove(_ paths: [String]) {
        for path in paths { try? FileManager.default.removeItem(atPath: path) }
    }
}
