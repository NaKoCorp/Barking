import BackgroundTasks
import BarkingKit
import os

/// The processing task that prepares what a share queued (plan partie G,
/// ruling "app-side preparation") while the app is away: asked for when
/// the app goes to the background with batches left, and by the refresh
/// when it leaves one undone. No network needed: preparing is local, and
/// the transfer run `completeQueued` starts uses what it finds.
enum BackgroundPrepare {
    static let identifier = "com.nakocorp.barking.prepare"

    nonisolated private static let log = Logger(subsystem: "barking", category: "background-prepare")

    /// Before the end of `didFinishLaunching` (a `BGTaskScheduler` rule).
    static func register() {
        BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: nil) { task in
            guard let task = task as? BGProcessingTask else { return }
            handle(task)
        }
    }

    static func request() -> BGProcessingTaskRequest {
        let request = BGProcessingTaskRequest(identifier: identifier)
        request.requiresNetworkConnectivity = false
        request.requiresExternalPower = false
        return request
    }

    /// Asks for the task when batches are `pending`; nothing otherwise.
    static func submitIfNeeded(pending: Bool) {
        guard pending else { return }
        do {
            try BGTaskScheduler.shared.submit(request())
        } catch {
            // Refused in the simulator, or with background work off.
            log.debug("prepare task refused: \((error as NSError).code, privacy: .public)")
        }
    }

    /// Runs until everything is prepared or iOS takes the time back (the
    /// work is cancelled: `isActive` turns false). Success is everything
    /// done; a batch left asks for the task again.
    private static func handle(_ task: BGProcessingTask) {
        // `BGProcessingTask` is not `Sendable`; `setTaskCompleted` may be called from any thread.
        nonisolated(unsafe) let bg = task
        let completion = BackgroundRefresh.OnceCompletion { bg.setTaskCompleted(success: $0) }
        let work = Task { @MainActor in
            // No open core (before the first unlock, no identity): the next
            // launch or trip to the background asks again.
            guard let preparer = AppRouter.current?.queuedPreparer() else {
                completion.finish(success: false)
                return
            }
            let result = await preparer.run(until: nil)
            if result == .left { submitIfNeeded(pending: true) }
            completion.finish(success: result == .done)
        }
        task.expirationHandler = {
            work.cancel()
            completion.finish(success: false)
        }
    }
}
