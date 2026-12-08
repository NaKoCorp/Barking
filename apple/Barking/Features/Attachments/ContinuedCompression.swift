import BackgroundTasks
import Foundation
import os

/// A continued-processing task as `ContinuedCompression` drives it: the
/// system's own progress UI reads `progress`; iOS taking the time back
/// calls `expirationHandler`. Main-actor only: `BGTask` is not `Sendable`
/// (pre-flight F31).
@MainActor
protocol ContinuedTask: AnyObject {
    var progress: Progress { get }
    var expirationHandler: (() -> Void)? { get set }
    func complete(success: Bool)
    /// The line under the title in the system's UI: the percent done.
    func show(subtitle: String)
}

/// On iOS 26, lets a sent album's video compression carry on once the app
/// is in the background (plan, Decisions "background"): pressing Send on an
/// album whose video still compresses submits a
/// `BGContinuedProcessingTaskRequest` (strategy `.fail`), whose progress
/// mirrors the album's compression. iOS refusing it changes nothing: the
/// in-app path still runs. Its expiry interrupts the compression (never
/// failed, F2). On a device, a compression in the background may never get
/// the GPU it needs without the GPU entitlement, not requested (F16).
@MainActor
final class ContinuedCompression {
    typealias Submit = @MainActor (_ identifier: String, _ title: String,
                                   _ handler: @escaping @MainActor (any ContinuedTask) -> Void) throws -> Void

    /// Each album's identifier: this prefix, then its id
    /// (`BGTaskSchedulerPermittedIdentifiers` permits the prefix's `*`).
    static let prefix = "com.nakocorp.barking.compress."
    /// How often the album's progress is copied into the task's.
    static let tick: Duration = .milliseconds(250)
    nonisolated private static let log = Logger(subsystem: "barking", category: "continued-compression")

    private let submit: Submit
    /// The albums asked for, until they end; `task` once iOS launched it.
    private var albums: [UUID: Album] = [:]

    private struct Album {
        let progress: @MainActor () -> Double
        let onExpiry: @MainActor () -> Void
        var task: (any ContinuedTask)?
        var mirror: Task<Void, Never>?
    }

    init(submit: @escaping Submit = ContinuedCompression.systemSubmit) {
        self.submit = submit
    }

    /// Asks iOS to let album `album`'s compression go on in the background:
    /// `progress` is its fraction done, `onExpiry` interrupts it.
    func begin(album: UUID, progress: @escaping @MainActor () -> Double,
               onExpiry: @escaping @MainActor () -> Void) {
        guard albums[album] == nil else { return }
        albums[album] = Album(progress: progress, onExpiry: onExpiry)
        do {
            try submit(Self.prefix + album.uuidString, String(localized: "Preparing a video")) { [weak self] started in
                self?.launched(album, started)
            }
        } catch {
            albums[album] = nil
            // The code alone: no identifier, no path (F32).
            Self.log.debug("continued compression refused: \((error as NSError).code, privacy: .public)")
        }
    }

    /// Whether iOS launched album `album`'s task and it still runs: the
    /// compression is then carried by it.
    func carries(album: UUID) -> Bool { albums[album]?.task != nil }

    /// Album `album` reached the core (`success`) or was dropped: its task
    /// ends, once.
    func end(album: UUID, success: Bool) {
        guard let entry = albums.removeValue(forKey: album) else { return }
        entry.mirror?.cancel()
        entry.task?.complete(success: success)
    }

    private func launched(_ album: UUID, _ started: any ContinuedTask) {
        // Ended before iOS launched it.
        guard var entry = albums[album] else { return started.complete(success: false) }
        started.progress.totalUnitCount = 100
        started.expirationHandler = { [weak self] in self?.expired(album) }
        entry.task = started
        entry.mirror = Task { [weak self] in
            while !Task.isCancelled {
                do { try await Task.sleep(for: Self.tick) } catch { return }
                guard let self else { return }
                self.mirror(album)
            }
        }
        albums[album] = entry
        mirror(album)
    }

    private func mirror(_ album: UUID) {
        guard let entry = albums[album], let shown = entry.task else { return }
        // Rounded down, as the bubble says it: never 100 before it is done.
        let done = Int64(DurationText.wholePercent(entry.progress()))
        // Never lowered: an interrupted video starts again at 0.
        guard done > shown.progress.completedUnitCount else { return }
        shown.progress.completedUnitCount = done
        shown.show(subtitle: Self.percent(Double(done) / 100))
    }

    /// iOS took the time back: the compression is interrupted, the task ends.
    private func expired(_ album: UUID) {
        guard let entry = albums.removeValue(forKey: album) else { return }
        entry.mirror?.cancel()
        entry.onExpiry()
        entry.task?.complete(success: false)
    }

    nonisolated static func percent(_ fraction: Double) -> String {
        DurationText.percent(fraction, locale: .current)
    }

    // MARK: System

    /// Registers `identifier`'s launch handler on the main queue (F31),
    /// then submits its request; throws when iOS refuses either.
    static func systemSubmit(_ identifier: String, _ title: String,
                             _ handler: @escaping @MainActor (any ContinuedTask) -> Void) throws {
        let registered = BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: .main) { task in
            // On the main queue: the task never leaves it (F31).
            nonisolated(unsafe) let given = task
            MainActor.assumeIsolated {
                guard let continued = given as? BGContinuedProcessingTask else {
                    return given.setTaskCompleted(success: false)
                }
                handler(SystemContinuedTask(continued))
            }
        }
        guard registered else { throw BGTaskScheduler.Error(.notPermitted) }
        let request = BGContinuedProcessingTaskRequest(identifier: identifier, title: title, subtitle: percent(0))
        request.strategy = .fail
        try BGTaskScheduler.shared.submit(request)
    }
}

/// A `BGContinuedProcessingTask`, main-actor only (F31).
@MainActor
private final class SystemContinuedTask: ContinuedTask {
    private let task: BGContinuedProcessingTask

    init(_ task: BGContinuedProcessingTask) {
        self.task = task
        // iOS may call it on any queue: `@Sendable`, so that no main-actor
        // check runs where it is called; it hops to the main actor.
        task.expirationHandler = { @Sendable [weak self] in
            Task { @MainActor in self?.expirationHandler?() }
        }
    }

    var progress: Progress { task.progress }
    var expirationHandler: (() -> Void)?

    func complete(success: Bool) { task.setTaskCompleted(success: success) }

    func show(subtitle: String) { task.updateTitle(task.title, subtitle: subtitle) }
}
