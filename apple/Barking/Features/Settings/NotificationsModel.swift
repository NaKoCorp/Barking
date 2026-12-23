import BarkingKit
import Foundation
import Observation
import UserNotifications

/// What Settings › Notifications can offer, in priority order: no relay in
/// this build, permission not asked, permission denied, else the switch.
enum NotificationsState: Equatable {
    case on, off, notAsked, denied, noRelay

    /// The one place the priority lives: relay, then permission, then the switch.
    static func resolve(info: [String: Any], status: UNAuthorizationStatus?, instant: Bool) -> NotificationsState {
        let host = (info["BarkingRelayHost"] as? String) ?? ""
        if host.isEmpty { return .noRelay }
        switch status {
        case nil, .notDetermined?: return .notAsked
        case .denied?: return .denied
        default: return instant ? .on : .off
        }
    }
}

/// Settings › Notifications: instant wake-ups and the preview mode.
@MainActor @Observable
final class NotificationsModel {
    private let core: CoreService
    private let push: PushToken
    private let lock: AppLock
    private let question: NotificationQuestion

    private(set) var instant = true
    private(set) var preview: PushPreview = .nameAndText
    /// Notify an invitation from an unknown person (on by default). Off, it
    /// still arrives in the list.
    private(set) var invites = true
    private(set) var appLocked = false
    /// The last change of the switch or the preview was not stored: the
    /// screen shows the value the core holds and says so.
    private(set) var saveFailed = false
    /// The full sync a change of the switch started (tests await it).
    @ObservationIgnored private(set) var lastSync: Task<SyncOutcome, Never>?

    /// `question`: the iOS permission prompt (tests give their own).
    init(core: CoreService, push: PushToken = .shared, lock: AppLock = .live,
         question: NotificationQuestion = .shared) {
        self.core = core
        self.push = push
        self.lock = lock
        self.question = question
    }

    var state: NotificationsState {
        .resolve(info: push.info, status: push.status, instant: instant)
    }

    /// Whether the screen shows how the iPhone is woken: not without a relay,
    /// nor beside the note that notifications are refused. Nil until the
    /// permission is read.
    var drawsScene: Bool? {
        switch state {
        case .noRelay, .denied: false
        case .on, .off, .notAsked: push.status == nil ? nil : true
        }
    }

    func load() async {
        // Reads the permission (it may have changed in the iPhone's Settings).
        await push.apply(to: core)
        appLocked = lock.enabled
        await readPrefs()
    }

    func setInstant(_ on: Bool) async {
        let previous = instant
        instant = on
        do {
            try await core.setInstant(on)
            saveFailed = false
        } catch {
            // Never shows a value the core does not hold, and no sync follows.
            saveFailed = true
            instant = previous
            await readPrefs()
            return
        }
        await readPrefs()
        // The sync follows at once, without making the screen wait.
        lastSync = Task { [core] in await core.sync(reason: .foreground) }
    }

    func setPreview(_ p: PushPreview) async {
        let previous = preview
        preview = p
        do {
            try await core.setPreview(p)
            saveFailed = false
        } catch {
            saveFailed = true
            preview = previous
        }
        await readPrefs()
    }

    /// No sync follows: the core reads the setting when an invitation arrives.
    func setInvites(_ on: Bool) async {
        let previous = invites
        invites = on
        do {
            try await core.setInviteNotifications(on)
            saveFailed = false
        } catch {
            saveFailed = true
            invites = previous
        }
        await readPrefs()
    }

    /// Shows the iOS prompt, applies the push guard, then reads the state.
    func requestPermission() async {
        await question.ask(core)
        await load()
    }

    private func readPrefs() async {
        guard let prefs = try? await core.notificationPrefs() else { return }
        instant = prefs.instant
        preview = prefs.preview
        invites = prefs.invites
    }
}
