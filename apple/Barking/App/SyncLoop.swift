import BarkingKit
import SwiftUI

/// Foreground syncs (spec iOS messaging §4.2): a sync when the app comes to
/// the front (`.launch` the first time, `.foreground` after), then every
/// 15 s with a conversation open, 60 s otherwise; stopped in the background,
/// after one last sync (`.background`) so that what was just seen or
/// deleted reaches my other devices before the app is suspended.
/// One per ready core, owned by `MainTabView`. The notification extension
/// has its own quick sync and never runs this.
@MainActor
final class SyncLoop {
    private let sync: @Sendable (SyncReason) async -> Void
    private let sleep: @Sendable (Duration) async throws -> Void
    /// Runs before each sync that opens a run (the launch one and each
    /// resume): the notification permission may have changed while the app
    /// was away, and the core still holds the config of the last run.
    private let beforeForeground: (@Sendable () async -> Void)?
    /// Runs when the scene goes to the background. The SwiftUI scene
    /// lifecycle never calls `applicationDidEnterBackground`, so the next
    /// background refresh is asked for here.
    private let onBackground: (@MainActor () -> Void)?
    private var task: Task<Void, Never>?
    /// The first time it starts is the launch.
    private var started = false
    private var scheduler = SyncScheduler(conversationOpen: false)

    /// A conversation is on screen: the shorter cadence. A change restarts
    /// the wait at the new cadence, without a sync of its own.
    var conversationOpen: Bool {
        get { scheduler.conversationOpen }
        set {
            guard newValue != scheduler.conversationOpen else { return }
            scheduler.conversationOpen = newValue
            if isRunning { run(first: nil) }
        }
    }

    var isRunning: Bool { task != nil }

    /// `sync` runs one sync; `sleep` waits (throws when cancelled);
    /// `beforeForeground` runs ahead of a `.launch` or `.foreground` sync;
    /// `onBackground` when the scene goes to the background.
    init(sync: @escaping @Sendable (SyncReason) async -> Void,
         sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) },
         beforeForeground: (@Sendable () async -> Void)? = nil,
         onBackground: (@MainActor () -> Void)? = nil) {
        self.sync = sync
        self.sleep = sleep
        self.beforeForeground = beforeForeground
        self.onBackground = onBackground
    }

    /// The push guard, then the key maintenance (spec PQ §5.2: only the app
    /// in the foreground rotates its keys), run before the launch sync and
    /// each resume sync (the only path that applies them); the background
    /// asks for the next refresh. `push` is the shared token (tests give
    /// their own).
    convenience init(core: CoreService, push: PushToken = .shared) {
        self.init(sync: { _ = await core.sync(reason: $0) },
                  beforeForeground: {
                      await push.apply(to: core)
                      await core.maintainPrekeys()
                      // Beside the syncs, never ahead of them: a minute on
                      // first launch, nothing once found.
                      Task { await core.prepareStamp(while: { await SyncLoop.inForeground() }) }
                  },
                  onBackground: { BackgroundRefresh.schedule() })
    }

    /// Active: syncs now and runs (not again if it already runs: an
    /// inactive spell, such as the app switcher, did not stop it).
    /// Background: stops, runs one last sync if it was running (outside the
    /// loop: `stop` does not cancel it; each device call holds its own
    /// background task, `DeviceCall`), and asks for the next background
    /// refresh. Inactive: leaves it as it is.
    func scenePhaseChanged(to phase: ScenePhase) {
        switch phase {
        case .active:
            guard !isRunning else { return }
            run(first: started ? .foreground : .launch)
            started = true
        case .background:
            let wasRunning = isRunning
            stop()
            if wasRunning {
                let sync = self.sync
                Task { await sync(.background) }
            }
            onBackground?()
        default:
            break
        }
    }

    /// The app is not in the background: the stamp's search goes on.
    static func inForeground() async -> Bool {
        await MainActor.run { UIApplication.shared.applicationState != .background }
    }

    func stop() {
        task?.cancel()
        task = nil
    }

    /// Syncs for `first` (if any), then on the timer until cancelled.
    private func run(first: SyncReason?) {
        task?.cancel()
        let sync = self.sync, sleep = self.sleep, delay = scheduler.nextDelay()
        let before = beforeForeground
        task = Task {
            if let first {
                await before?()
                await sync(first)
            }
            while !Task.isCancelled {
                do { try await sleep(delay) } catch { return }
                if Task.isCancelled { return }
                await sync(.timer)
            }
        }
    }
}

extension EnvironmentValues {
    /// The ready core's sync loop (nil in previews and before the tabs).
    @Entry var syncLoop: SyncLoop?
}
