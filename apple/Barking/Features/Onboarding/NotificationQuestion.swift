import BarkingKit
import Foundation
import UserNotifications

/// iOS's question about notifications. The onboarding asks it after its last
/// page; an identity owes it from the moment it exists, so an app killed
/// before that page asks it at the first launch that reaches the tabs.
/// An identity made before this was kept owes nothing: an update never brings
/// the prompt up by itself, and Settings › Notifications offers it.
@MainActor
final class NotificationQuestion {
    static let shared = NotificationQuestion()
    /// Goes with a wipe, as every `barking.` setting.
    nonisolated static let key = "barking.notificationQuestionOwed"

    private let defaults: UserDefaults
    private let push: PushToken
    private let prompt: @MainActor () async -> Void
    /// The prompt is up, or its answer is being applied.
    private var asking = false

    init(defaults: UserDefaults = .standard, push: PushToken = .shared,
         prompt: @escaping @MainActor () async -> Void = NotificationQuestion.system) {
        self.defaults = defaults
        self.push = push
        self.prompt = prompt
    }

    /// iOS's own prompt; it shows nothing once answered.
    static func system() async {
        _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])
    }

    /// A new identity: made, recovered or linked.
    nonisolated static func owe(in defaults: UserDefaults) { defaults.set(true, forKey: key) }

    var owed: Bool { defaults.bool(forKey: Self.key) }

    /// Asks, then applies the push guard to `core`: it was created while the
    /// status was still undetermined, so it holds push off, and no foreground
    /// transition follows the alert. Allowed, the subscriptions are placed at
    /// once (`subscribeNow`): a phone closed right after onboarding is then
    /// already woken. Owed until answered: an app killed under the prompt
    /// asks again.
    func ask(_ core: CoreService) async {
        guard !asking else { return }
        asking = true
        defer { asking = false }
        await prompt()
        defaults.removeObject(forKey: Self.key)
        await push.subscribeNow(core)
    }

    /// The tabs are there: asks what the onboarding could not. `mayShow` is
    /// read just before: not over the lock cover, nor over the add sheet.
    func askIfOwed(_ core: CoreService, mayShow: () -> Bool) async {
        guard owed, !asking else { return }
        guard await push.authorization() == .notDetermined else {
            defaults.removeObject(forKey: Self.key)
            return
        }
        guard owed, mayShow() else { return }
        await ask(core)
    }
}
